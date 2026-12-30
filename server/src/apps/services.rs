//! Services apps ask Llamble for (APP_PROTOCOL section 3.3): the app's server sends `call`,
//! Llamble answers with `reply`. Services that need a permission the manifest doesn't list are
//! refused (`forbidden`).

use super::{has_perm, lobbies, places, runtime, storage};
use crate::error::{new_id, now_ms};
use crate::state::Shared;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};

fn ok(id: &Value, result: Value) -> Value {
    json!({ "op": "reply", "id": id, "ok": true, "result": result })
}

fn fail(id: &Value, code: &str, message: impl Into<String>) -> Value {
    json!({ "op": "reply", "id": id, "ok": false, "error": { "code": code, "message": message.into() } })
}

/// The permission a service needs.
pub fn needs(service: &str) -> Option<&'static str> {
    match service {
        "notify.send" => Some("notifications"),
        "share.card" => Some("share_cards"),
        "web.lookup" => Some("web_lookups"),
        _ => None,
    }
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).take(500).collect()).unwrap_or_default()
}

fn text(v: &Value, n: usize) -> String {
    v.as_str().unwrap_or("").chars().take(n).collect()
}

/// `open`: {screen, params}, kept small.
fn open_of(v: &Value) -> Value {
    let screen: String = v["screen"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(60).collect();
    let params = if v["params"].is_object() && v["params"].to_string().len() <= 2000 { v["params"].clone() } else { json!({}) };
    json!({ "screen": screen, "params": params })
}

pub async fn handle(state: &Shared, app: &str, msg: &Value) -> Value {
    let id = &msg["id"];
    let service = msg["service"].as_str().unwrap_or("");
    let p = &msg["params"];
    let Some((_, m)) = super::active(state, app).await else { return fail(id, "not_found", "The app isn't installed") };
    if let Some(perm) = needs(service) {
        if !has_perm(&m, perm) {
            runtime::log(app, format!("refused {service}: the manifest doesn't list the {perm} permission"));
            return fail(id, "forbidden", format!("{service} needs the {perm} permission"));
        }
    }
    match service {
        "people.get" => ok(id, json!({ "people": places::people(state, &ids(&p["ids"])).await })),
        "places.get" => {
            let mut out = vec![];
            for pid in ids(&p["ids"]) {
                if let Some(pl) = places::place_with_members(state, app, &pid).await {
                    out.push(pl);
                }
            }
            places::track(state, app, &out).await;
            ok(id, json!({ "places": out }))
        }
        "places.for" => {
            let who = p["person"].as_str().unwrap_or("");
            let out = places::places_for(state, app, who).await;
            places::track(state, app, &out).await;
            ok(id, json!({ "places": out }))
        }
        "notify.send" => notify(state, app, &m, id, p).await,
        "share.card" => share_card(state, app, &m, id, p).await,
        "web.lookup" => web_lookup(state, app, id, p).await,
        s if s.starts_with("lobby.") => match lobbies::service(state, app, &m, s, p).await {
            Ok(v) => ok(id, v),
            Err((code, msg)) => fail(id, code, msg),
        },
        "" => fail(id, "bad_request", "no service"),
        other => fail(id, "bad_request", format!("unknown service {other}")),
    }
}

/// A notice for each person (Notifications, and their phone), opening the app when tapped.
async fn notify(state: &Shared, app: &str, m: &Value, id: &Value, p: &Value) -> Value {
    let title = text(&p["title"], 120);
    let body = text(&p["body"], 300);
    if title.is_empty() && body.is_empty() {
        return fail(id, "bad_request", "a notice needs a title or a body");
    }
    let open = open_of(&p["open"]);
    let name = m["name"].as_str().unwrap_or(app).to_string();
    let mut sent = 0;
    for who in ids(&p["to"]).into_iter().take(200) {
        if super::access(state, app, m, &who).await.is_err() {
            continue;
        }
        crate::api::notifications::notify(state, &who, "app", Some(app), json!({ "app": app, "app_name": name, "title": title, "body": body, "open": open })).await;
        crate::pushes::app_notice(state, &who, app, &name, &title, &body, &open).await;
        sent += 1;
    }
    ok(id, json!({ "sent": sent }))
}

/// A card in a place's chat (a DM, a party, or the app space's chat) that opens the app.
async fn share_card(state: &Shared, app: &str, m: &Value, id: &Value, p: &Value) -> Value {
    let pid = p["place"].as_str().unwrap_or("");
    let Some(place) = places::place(state, app, pid).await else { return fail(id, "not_found", "no such place") };
    places::track(state, app, std::slice::from_ref(&place)).await;
    let title = text(&p["title"], 120);
    let body = text(&p["body"], 300);
    let image = p["image"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(|u| u.chars().take(1000).collect::<String>());
    let Ok(ch) = crate::models::load_channel(&state.db, pid).await else { return fail(id, "not_found", "no such place") };
    let mid = new_id();
    let embed = json!({
        "type": "app_card", "app": app, "app_name": m["name"], "title": title, "body": body, "image": image,
        "open": open_of(&p["open"]), "place": pid, "icon": m["icon"].as_str().map(|_| format!("/api/apps/{app}/icon")),
    });
    let content = if title.is_empty() { m["name"].as_str().unwrap_or(app).to_string() } else { title.clone() };
    let r = sqlx::query("INSERT INTO messages (id, channel_id, author_id, content, embeds, created_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(&mid)
        .bind(pid)
        .bind(&state.bot_id)
        .bind(&content)
        .bind(json!([embed]).to_string())
        .bind(now_ms())
        .execute(&state.db)
        .await;
    if r.is_err() {
        return fail(id, "internal", "couldn't post the card");
    }
    if let Ok(msg) = crate::models::load_message(&state.db, &mid).await {
        let mut v = serde_json::to_value(&msg).unwrap_or(Value::Null);
        v["guild_id"] = json!(ch.guild_id);
        state.emit_channel(&ch, "MESSAGE_CREATE", &v).await;
        crate::pushes::message_created(state, &ch, &v, &state.bot_id).await;
    }
    ok(id, json!({ "message": mid }))
}

/// Llamble looks a web address up for the app (the app's server has no network): the page's
/// title, picture, price and site. The admin's switch and a per-app hourly limit apply.
async fn web_lookup(state: &Shared, app: &str, id: &Value, p: &Value) -> Value {
    let s = storage::settings(state, app).await;
    if !s.web_lookups {
        return fail(id, "forbidden", "Web lookups are turned off for this app here.");
    }
    static COUNT: Lazy<DashMap<String, (i64, u32)>> = Lazy::new(Default::default);
    {
        let now = now_ms();
        let mut e = COUNT.entry(app.to_string()).or_insert((now, 0));
        if now - e.0 >= 3_600_000 {
            *e = (now, 0);
        }
        if e.1 >= s.lookups_per_hour {
            return fail(id, "limit", "Too many web lookups this hour.");
        }
        e.1 += 1;
    }
    let url = p["url"].as_str().unwrap_or("").trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() > 2000 {
        return fail(id, "bad_request", "Not a web address");
    }
    match crate::api::embeds::safe_fetch(&url, 800_000, "text/html,application/xhtml+xml").await {
        Ok(f) => {
            let html = String::from_utf8_lossy(&f.body).to_string();
            let (meta, title_tag) = crate::api::embeds::meta_map(&html);
            ok(id, lookup_result(&meta, title_tag, &f.url))
        }
        Err(e) => fail(id, "not_found", format!("Couldn't look that up ({e})")),
    }
}

pub fn lookup_result(meta: &std::collections::HashMap<String, String>, title_tag: Option<String>, url: &url::Url) -> Value {
    let get = |keys: &[&str]| keys.iter().find_map(|k| meta.get(*k).filter(|v| !v.is_empty()).cloned());
    let title: String = get(&["og:title", "twitter:title"]).or(title_tag).unwrap_or_default().chars().take(200).collect();
    let image = get(&["og:image:secure_url", "og:image", "twitter:image"]).and_then(|i| url.join(&i).ok()).map(|u| u.to_string());
    let price = get(&["product:price:amount", "og:price:amount", "price"]);
    let currency = get(&["product:price:currency", "og:price:currency", "pricecurrency"]);
    let site = get(&["og:site_name"]).or_else(|| url.host_str().map(|h| h.trim_start_matches("www.").to_string()));
    json!({ "title": title, "image": image, "price": price, "currency": currency, "site": site })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_per_service() {
        assert_eq!(needs("notify.send"), Some("notifications"));
        assert_eq!(needs("share.card"), Some("share_cards"));
        assert_eq!(needs("web.lookup"), Some("web_lookups"));
        assert_eq!(needs("people.get"), None);
        assert_eq!(needs("places.for"), None);
    }

    #[test]
    fn lookups_read_page_details() {
        let mut meta = std::collections::HashMap::new();
        meta.insert("og:title".to_string(), "Castle set".to_string());
        meta.insert("og:image".to_string(), "/img/castle.jpg".to_string());
        meta.insert("product:price:amount".to_string(), "59.99".to_string());
        meta.insert("product:price:currency".to_string(), "USD".to_string());
        let u = url::Url::parse("https://www.toybarn.example/p/1").unwrap();
        let r = lookup_result(&meta, Some("ignored".into()), &u);
        assert_eq!(r["title"], "Castle set");
        assert_eq!(r["image"], "https://www.toybarn.example/img/castle.jpg");
        assert_eq!(r["price"], "59.99");
        assert_eq!(r["currency"], "USD");
        assert_eq!(r["site"], "toybarn.example");
        let r = lookup_result(&std::collections::HashMap::new(), Some("Plain page".into()), &u);
        assert_eq!(r["title"], "Plain page");
        assert!(r["price"].is_null());
    }

    #[test]
    fn open_links_are_kept_small() {
        let o = open_of(&json!({ "screen": "person<script>", "params": { "id": "r1" } }));
        assert_eq!(o["screen"], "personscript");
        assert_eq!(o["params"]["id"], "r1");
        let big = "x".repeat(3000);
        assert_eq!(open_of(&json!({ "screen": "a", "params": { "b": big } }))["params"], json!({}));
    }
}
