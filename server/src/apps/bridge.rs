//! The app's screens <-> Llamble (APP_PROTOCOL section 4). The screens run in Llamble's
//! sandboxed frame; the client's bridge answers their messages with these endpoints. Every call
//! goes through Llamble: it adds who is asking (verified) and where, checks the person may use
//! the app and is in the place, attaches uploads, and forwards it to the app's server. Pushes
//! from the app go to the people's open screens (`APP_EVENT` on the gateway connection) and to
//! their phone apps (gateway.rs).

use super::{access, app_or_404, has_perm, places, runtime, storage};
use crate::error::{new_id, now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::Json;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

/// An upload waiting for the app to take it (deleted after an hour, or once a call used it).
#[derive(Clone)]
pub struct Upload {
    pub id: String,
    pub app: String,
    pub owner: String,
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub size: usize,
    pub at: i64,
}

static UPLOADS: Lazy<DashMap<String, Upload>> = Lazy::new(Default::default);

/// Where an app's uploads wait to be claimed. The app's server may read it (sandbox.rs), so the
/// folder itself stays: only what's in it is removed.
pub fn uploads_dir(state: &Shared, app: &str) -> PathBuf {
    super::abs(&state.cfg.data_dir).join("app-uploads").join(app)
}

fn upload_ttl_ms() -> i64 {
    std::env::var("LLAMBLE_APP_UPLOAD_TTL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(3_600_000)
}

/// Unclaimed uploads go after an hour.
pub fn start_sweeper(state: Shared) {
    tokio::spawn(async move {
        // anything left from before a restart
        if let Ok(mut apps) = tokio::fs::read_dir(super::abs(&state.cfg.data_dir).join("app-uploads")).await {
            while let Ok(Some(a)) = apps.next_entry().await {
                empty_dir(&a.path()).await;
            }
        }
        loop {
            tokio::time::sleep(Duration::from_millis((upload_ttl_ms() as u64 / 4).clamp(200, 300_000))).await;
            let now = now_ms();
            let old: Vec<Upload> = UPLOADS.iter().filter(|u| now - u.at > upload_ttl_ms()).map(|u| u.clone()).collect();
            for u in old {
                UPLOADS.remove(&u.id);
                let _ = tokio::fs::remove_file(&u.path).await;
            }
        }
    });
}

pub async fn drop_uploads(state: &Shared, app: &str) {
    UPLOADS.retain(|_, u| u.app != app);
    empty_dir(&uploads_dir(state, app)).await;
}

/// Remove everything in a folder but the folder itself (a running app's lock names it).
async fn empty_dir(dir: &std::path::Path) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else { return };
    while let Ok(Some(e)) = rd.next_entry().await {
        let p = e.path();
        if e.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            let _ = tokio::fs::remove_dir_all(&p).await;
        } else {
            let _ = tokio::fs::remove_file(&p).await;
        }
    }
}

/// The upload ids that appear anywhere in a call's params (theirs, for this app).
fn find_uploads(v: &Value, app: &str, owner: &str, out: &mut Vec<Upload>) {
    match v {
        Value::String(s) if s.starts_with("u_") => {
            if let Some(u) = UPLOADS.get(s.as_str()) {
                if u.app == app && u.owner == owner && !out.iter().any(|x| x.id == u.id) {
                    out.push(u.clone());
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| find_uploads(x, app, owner, out)),
        Value::Object(o) => o.values().for_each(|x| find_uploads(x, app, owner, out)),
        _ => {}
    }
}

fn err(code: &str, msg: &str) -> Value {
    json!({ "ok": false, "error": { "code": code, "message": msg } })
}

/// A call from the screens (frame or phone app) to the app's server, as `uid`, through `door`.
pub async fn request(state: &Shared, app: &str, uid: &str, door: &str, place: Option<&str>, method: &str, params: Value) -> Value {
    let Some((_, m)) = super::active(state, app).await else { return err("not_found", "This app isn't installed here.") };
    if let Err((code, msg)) = access(state, app, &m, uid).await {
        return err(&code, &msg);
    }
    if method.is_empty() || method.len() > 100 {
        return err("bad_request", "bad method");
    }
    let s = storage::settings(state, app).await;
    if !super::rate_ok(app, uid, s.requests_per_min) {
        return err("limit", "Too many requests. Wait a moment and try again.");
    }
    let place_v = match place.filter(|p| !p.is_empty()) {
        Some(pid) => {
            if !places::in_place(state, app, pid, uid).await {
                return err("forbidden", "You're not in that place.");
            }
            let p = places::place(state, app, pid).await.unwrap_or(Value::Null);
            places::track(state, app, std::slice::from_ref(&p)).await;
            p
        }
        None => Value::Null,
    };
    let door = if super::DOORS.contains(&door) { door } else { "home" };
    let mut ups = vec![];
    find_uploads(&params, app, uid, &mut ups);
    let mut msg = json!({ "op": "request", "from": places::person(state, uid).await, "place": place_v, "door": door, "method": method, "params": params });
    if !ups.is_empty() {
        msg["uploads"] = json!(ups.iter().map(|u| json!({ "id": u.id, "path": u.path.to_string_lossy(), "name": u.name, "mime": u.mime, "size": u.size })).collect::<Vec<_>>());
    }
    super::note_person(state, app, uid).await;
    super::take_person_seat(state, app, &m, uid).await;
    runtime::touch(app, uid, place);
    let r = runtime::ask(state, app, msg, 30).await;
    if r["ok"].as_bool() == Some(true) {
        // the app copied them into its own storage
        for u in ups {
            UPLOADS.remove(&u.id);
            let p = u.path.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let _ = tokio::fs::remove_file(p).await;
            });
        }
        json!({ "ok": true, "result": r.get("result").cloned().unwrap_or(json!({})) })
    } else {
        let e = r.get("error").cloned().unwrap_or(json!({ "code": "internal", "message": "Something went wrong." }));
        json!({ "ok": false, "error": e })
    }
}

/// Take an upload for an app: the `uploads` permission, pictures only (unless the manifest's
/// `upload_types` says more; kids always pictures only), the admin's size limit.
pub async fn save_upload(state: &Shared, app: &str, uid: &str, name: &str, mime: &str, data: &[u8]) -> Result<Value, (String, String)> {
    let (_, m) = super::active(state, app).await.ok_or(("not_found".to_string(), "This app isn't installed here.".to_string()))?;
    access(state, app, &m, uid).await?;
    if !has_perm(&m, "uploads") {
        return Err(("forbidden".into(), "This app can't take uploads.".into()));
    }
    let kid = crate::kids::is_kid(state, uid).await;
    let mime = mime.trim().to_ascii_lowercase();
    let types: Vec<String> = m["upload_types"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_ascii_lowercase())).collect()).unwrap_or_default();
    let image = mime.starts_with("image/");
    let allowed = image || (!kid && types.iter().any(|t| *t == mime || (t.ends_with("/*") && mime.starts_with(&t[..t.len() - 1]))));
    if !allowed {
        return Err(("bad_request".into(), "Only pictures can be uploaded.".into()));
    }
    // a picture must really be one
    if image && mime != "image/svg+xml" && image::guess_format(data).is_err() {
        return Err(("bad_request".into(), "That isn't a picture.".into()));
    }
    if mime == "image/svg+xml" {
        return Err(("bad_request".into(), "Only pictures can be uploaded.".into()));
    }
    let s = storage::settings(state, app).await;
    if data.is_empty() || data.len() as u64 > s.upload_mb * 1024 * 1024 {
        return Err(("limit".into(), format!("That picture is too big. The limit is {} MB.", s.upload_mb)));
    }
    if !crate::restrict::save_ok(&state.db, uid, data.len() as i64).await {
        return Err(("limit".into(), "Uploading is turned off for your account, or its storage is full.".into()));
    }
    let id = format!("u_{}", new_id());
    let ext = match mime.as_str() {
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        _ => "",
    };
    let dir = uploads_dir(state, app);
    tokio::fs::create_dir_all(&dir).await.map_err(|_| ("internal".to_string(), "Couldn't save it.".to_string()))?;
    let path = dir.join(format!("{id}{ext}"));
    tokio::fs::write(&path, data).await.map_err(|_| ("internal".to_string(), "Couldn't save it.".to_string()))?;
    let name: String = name.chars().filter(|c| !c.is_control() && *c != '/' && *c != '\\').take(120).collect();
    let name = if name.is_empty() { "upload".to_string() } else { name };
    UPLOADS.insert(id.clone(), Upload { id: id.clone(), app: app.to_string(), owner: uid.to_string(), path, name: name.clone(), mime: mime.clone(), size: data.len(), at: now_ms() });
    Ok(json!({ "upload": id, "name": name, "mime": mime, "size": data.len() }))
}

/// The context the screens get after `hello`: who they are, the door they came in by, the
/// places they can share to, and the app's permissions (the client adds its theme).
pub async fn context_for(state: &Shared, app: &str, m: &Value, uid: &str, door: &str, place: Option<&str>, screen: Option<&str>) -> Value {
    let places = places::places_for(state, app, uid).await;
    places::track(state, app, &places).await;
    let mut d = json!({ "kind": door });
    if let Some(pid) = place.filter(|p| !p.is_empty()) {
        d["place"] = places.iter().find(|p| p["id"].as_str() == Some(pid)).cloned().unwrap_or(Value::Null);
    }
    if let Some(s) = screen.filter(|s| !s.is_empty()) {
        d["screen"] = json!(s);
    }
    json!({ "op": "context", "me": places::person(state, uid).await, "door": d, "places": places, "theme": {}, "permissions": m["permissions"].clone() })
}

// ---------------------------------------------------------------- endpoints for the frame

#[derive(Deserialize, Default)]
pub struct DoorReq {
    #[serde(default)]
    pub door: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub screen: Option<String>,
}

fn door_of(r: &DoorReq) -> &str {
    match r.door.as_deref() {
        Some("space") => "space",
        Some("lobby") => "lobby",
        Some("shortcut") => "shortcut",
        _ => "home",
    }
}

/// Doors that lead to a place: a space in a server, or a lobby.
fn placed(door: &str) -> bool {
    door == "space" || door == "lobby"
}

/// Open an app: the signed address of its screens, for this person.
pub async fn open(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<DoorReq>) -> ApiResult<Json<Value>> {
    let (v, m) = app_or_404(&state, &id).await?;
    access(&state, &id, &m, &auth.id).await.map_err(|e| AppError::forbidden_msg(e.1))?;
    super::take_person_seat(&state, &id, &m, &auth.id).await;
    if placed(door_of(&r)) {
        let pid = r.place.as_deref().unwrap_or("");
        if !places::in_place(&state, &id, pid, &auth.id).await {
            return Err(AppError::not_found());
        }
        // going into a lobby opens it again (it shows on its people's rail while someone is on it)
        if door_of(&r) == "lobby" {
            if !super::lobbies::is_lobby_of(&state, &id, pid).await {
                return Err(AppError::not_found());
            }
            super::lobbies::touch(&state, pid, &auth.id).await;
        }
    }
    let place = if placed(door_of(&r)) { r.place.as_deref() } else { None };
    runtime::touch(&id, &auth.id, place);
    let status = runtime::status(&id);
    // starting it now saves the first call a wait
    {
        let (st, a) = (state.clone(), id.clone());
        tokio::spawn(async move {
            let _ = runtime::ensure(&st, &a).await;
        });
    }
    let base = super::files_base(&state, &auth.id, &id, &v);
    let entry = m["client"]["web"].as_str().unwrap_or("client/web/index.html");
    Ok(Json(json!({ "url": format!("{base}{entry}"), "base": base, "version": v, "name": m["name"], "status": status })))
}

/// The open screens' heartbeat (every 30 seconds, every second while it starts): someone is in
/// the app, so it keeps running. Answers whether it's Running, Starting… or Not running.
pub async fn here(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<DoorReq>) -> ApiResult<Json<Value>> {
    let (_, m) = app_or_404(&state, &id).await?;
    access(&state, &id, &m, &auth.id).await.map_err(|e| AppError::forbidden_msg(e.1))?;
    let place = if placed(door_of(&r)) { r.place.as_deref().filter(|p| !p.is_empty()) } else { None };
    if let Some(pid) = place {
        if !places::in_place(&state, &id, pid, &auth.id).await {
            return Err(AppError::not_found());
        }
    }
    runtime::touch(&id, &auth.id, place);
    let status = runtime::status(&id);
    // it stopped (or never started): someone is here, so it starts again
    if status["state"] == "stopped" {
        let (st, a) = (state.clone(), id.clone());
        tokio::spawn(async move {
            let _ = runtime::ensure(&st, &a).await;
        });
    }
    Ok(Json(json!({ "status": status })))
}

pub async fn context(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<DoorReq>) -> ApiResult<Json<Value>> {
    let (_, m) = app_or_404(&state, &id).await?;
    access(&state, &id, &m, &auth.id).await.map_err(|e| AppError::forbidden_msg(e.1))?;
    let door = door_of(&r);
    let place = if placed(door) { r.place.as_deref() } else { None };
    runtime::touch(&id, &auth.id, place);
    Ok(Json(context_for(&state, &id, &m, &auth.id, door, place, r.screen.as_deref()).await))
}

#[derive(Deserialize)]
pub struct CallReq {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub door: Option<String>,
}

pub async fn call(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<CallReq>) -> ApiResult<Json<Value>> {
    let door = match r.door.as_deref() {
        Some("space") => "space",
        Some("lobby") => "lobby",
        Some("shortcut") => "shortcut",
        _ => "home",
    };
    let params = if r.params.is_null() { json!({}) } else { r.params };
    Ok(Json(request(&state, &id, &auth.id, door, r.place.as_deref(), &r.method, params).await))
}

#[derive(Deserialize)]
pub struct UploadQ {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
}

pub async fn upload(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Query(q): Query<UploadQ>, body: Bytes) -> ApiResult<Json<Value>> {
    Ok(Json(match save_upload(&state, &id, &auth.id, q.name.as_deref().unwrap_or("upload"), q.mime.as_deref().unwrap_or(""), &body).await {
        Ok(u) => json!({ "ok": true, "upload": u }),
        Err((code, message)) => json!({ "ok": false, "error": { "code": code, "message": message } }),
    }))
}

/// Places this person can share to from this app (Llamble's own picker).
pub async fn my_places(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let (_, m) = app_or_404(&state, &id).await?;
    access(&state, &id, &m, &auth.id).await.map_err(|e| AppError::forbidden_msg(e.1))?;
    let places = places::places_for(&state, &id, &auth.id).await;
    places::track(&state, &id, &places).await;
    Ok(Json(json!({ "places": places })))
}

// ---------------------------------------------------------------- pushes

/// May this person get the app's pushes (kids only in apps for kids, under their rating).
async fn reaches(state: &Shared, m: &Value, uid: &str) -> bool {
    let r: Option<(bool, String)> = sqlx::query_as("SELECT is_kid, username FROM users WHERE id = ? AND is_bot = 0").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    let Some((kid, name)) = r else { return false };
    !name.starts_with("deleted-") && (!kid || has_perm(m, "kids")) && crate::games::rating_allowed(state, uid, m).await
}

/// A message to one person's open screens of an app (in Llamble and in phone apps).
pub fn send_to(state: &Shared, app: &str, uid: &str, msg: &Value) {
    state.hub.send_user(uid, "APP_EVENT", &json!({ "app": app, "msg": msg }));
    super::gateway::emit(app, uid, msg);
}

/// The places someone can share to changed: their open screens get the new list.
pub async fn send_places(state: &Shared, app: &str, uid: &str) {
    let Some((_, m)) = super::active(state, app).await else { return };
    if !reaches(state, &m, uid).await {
        return;
    }
    let places = places::places_for(state, app, uid).await;
    send_to(state, app, uid, &json!({ "op": "places", "places": places }));
}

/// The app's `push`: to people, or to everyone in a place.
pub async fn deliver_push(state: &Shared, app: &str, msg: &Value) {
    let Some((_, m)) = super::active(state, app).await else { return };
    let to = &msg["to"];
    let people: Vec<String> = if let Some(a) = to["people"].as_array() {
        a.iter().filter_map(|x| x.as_str().map(str::to_string)).take(10_000).collect()
    } else if let Some(pid) = to["place"].as_str() {
        places::members(state, app, pid).await.unwrap_or_default()
    } else {
        vec![]
    };
    let out = json!({ "op": "event", "event": msg["event"], "data": msg["data"] });
    for p in people {
        if reaches(state, &m, &p).await {
            send_to(state, app, &p, &out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_are_found_anywhere_in_params() {
        let mk = |id: &str, owner: &str, app: &str| Upload { id: id.into(), app: app.into(), owner: owner.into(), path: PathBuf::from("/x"), name: "a.png".into(), mime: "image/png".into(), size: 1, at: now_ms() };
        UPLOADS.insert("u_t1".into(), mk("u_t1", "mom", "t.app"));
        UPLOADS.insert("u_t2".into(), mk("u_t2", "dad", "t.app"));
        UPLOADS.insert("u_t3".into(), mk("u_t3", "mom", "other.app"));
        let params = json!({ "photo": "u_t1", "more": [{"p": "u_t2"}, "u_t3", "u_t1", "u_missing"], "n": 5 });
        let mut got = vec![];
        find_uploads(&params, "t.app", "mom", &mut got);
        // only mom's, only this app's, once
        assert_eq!(got.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(), vec!["u_t1"]);
        for k in ["u_t1", "u_t2", "u_t3"] {
            UPLOADS.remove(k);
        }
    }
}
