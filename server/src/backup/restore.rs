//! Putting a backup in place. Everything is unpacked and checked next to the live data first.
//! Only then a marker is written and Llamble restarts, and the swap happens before anything
//! opens the database. What was there before is kept until the new start has worked.
use super::*;
use anyhow::{bail, Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::Row;

pub const INCOMING: &str = "restore-incoming";
pub const OLD: &str = "restore-old";
pub const MARK: &str = "restore.json";

/// Ask the server to close politely and start again (main.rs).
pub static RESTART: once_cell::sync::Lazy<tokio::sync::watch::Sender<bool>> = once_cell::sync::Lazy::new(|| tokio::sync::watch::channel(false).0);

pub fn restart() {
    RESTART.send_replace(true);
}

pub async fn wait_restart() {
    let mut r = RESTART.subscribe();
    let _ = r.wait_for(|x| *x).await;
}

pub fn fresh_incoming(data: &Path) -> Result<PathBuf> {
    let d = data.join(INCOMING);
    if d.exists() {
        std::fs::remove_dir_all(&d)?;
    }
    std::fs::create_dir_all(&d)?;
    private(&d);
    Ok(d)
}

/// What happens to people being signed in.
pub enum SignIns {
    /// a move: everyone stays signed in
    Keep,
    /// a new install from a backup: a device signed out since must not come back
    Drop,
    /// the same instance going back in time: exactly those signed in now
    Current(PathBuf),
}

fn number(v: &str) -> Vec<u64> {
    v.split(['.', '-', '+']).map(|x| x.parse().unwrap_or(0)).collect()
}

/// Can this Llamble open a backup made by that one? Newer ones may hold things it doesn't know.
pub fn fits(backup: &str, mine: &str) -> bool {
    backup == "0.0.0" || mine == "0.0.0" || backup.is_empty() || number(backup) <= number(mine)
}

/// Put the database copies where they belong and make sure it's all there and usable.
pub async fn check(dir: &Path, sign_ins: SignIns) -> Result<Value> {
    let d = dir.to_path_buf();
    let about: Value = tokio::task::spawn_blocking(move || -> Result<Value> {
        let snap = d.join(SNAP);
        let about: Value = serde_json::from_slice(&std::fs::read(snap.join("backup.json")).context("This isn't a complete Llamble backup.")?)?;
        if about["format"].as_i64() != Some(1) {
            bail!("This backup was made by a newer Llamble. Update this one first.");
        }
        for (i, rel) in about["dbs"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            let rel = rel.as_str().unwrap_or("");
            if !rel.starts_with("app-data/") || rel.split('/').any(|x| x == "..") {
                bail!("This backup is damaged.");
            }
            let to = d.join(rel);
            for x in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(d.join(format!("{rel}{x}")));
            }
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::rename(snap.join("dbs").join(i.to_string()), &to)?;
        }
        std::fs::rename(snap.join("llamble.db"), d.join("llamble.db")).context("This isn't a complete Llamble backup.")?;
        std::fs::remove_dir_all(&snap)?;
        if std::fs::metadata(d.join("secret.key")).map(|m| m.len()).unwrap_or(0) < 32 {
            bail!("This backup is missing the instance's key.");
        }
        Ok(about)
    })
    .await??;
    let (theirs, mine) = (about["version"].as_str().unwrap_or("").to_string(), crate::config::server_version());
    if !fits(&theirs, &mine) {
        bail!("This backup is from Llamble {theirs}, and this is {mine}. Update this one first, then try again.");
    }
    let o = SqliteConnectOptions::new().filename(dir.join("llamble.db")).foreign_keys(false);
    let db: SqlitePool = SqlitePoolOptions::new().max_connections(1).connect_with(o).await?;
    let r = fix(&db, sign_ins).await;
    db.close().await;
    r?;
    Ok(about)
}

async fn fix(db: &SqlitePool, sign_ins: SignIns) -> Result<()> {
    let ok: String = sqlx::query("PRAGMA quick_check(1)").fetch_one(db).await?.get(0);
    if ok != "ok" {
        bail!("The database in this backup is damaged ({ok}).");
    }
    let masters: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE instance_role = 'master'").fetch_one(db).await.context("This isn't a complete Llamble backup.")?;
    if masters == 0 {
        bail!("There are no accounts in this backup.");
    }
    // the address on the home network belongs to the machine; it's learned again
    let no_ip = "UPDATE settings SET value = json_set(value, '$.lan_ip', NULL) WHERE key = 'server'";
    match sign_ins {
        SignIns::Keep => {
            sqlx::query(no_ip).execute(db).await?;
        }
        SignIns::Drop => {
            sqlx::query(no_ip).execute(db).await?;
            sqlx::query("DELETE FROM sessions").execute(db).await?;
        }
        SignIns::Current(cur) => {
            sqlx::query("ATTACH DATABASE ? AS cur").bind(cur.to_string_lossy().into_owned()).execute(db).await?;
            for q in [
                "DELETE FROM sessions",
                "INSERT INTO sessions (token_hash, user_id, device_name, created_at, last_seen)
                 SELECT token_hash, user_id, device_name, created_at, last_seen FROM cur.sessions WHERE user_id IN (SELECT id FROM users)",
                "DELETE FROM settings WHERE key IN ('backup.config', 'backup.state')",
                "INSERT INTO settings (key, value) SELECT key, value FROM cur.settings WHERE key IN ('backup.config', 'backup.state')",
                "UPDATE settings SET value = json_set(value, '$.lan_ip', (SELECT json_extract(value, '$.lan_ip') FROM cur.settings WHERE key = 'server')) WHERE key = 'server'",
            ] {
                sqlx::query(q).execute(db).await?;
            }
            sqlx::query("DETACH DATABASE cur").execute(db).await?;
        }
    }
    Ok(())
}

/// Everything's ready: swap at the next start.
pub fn commit(data: &Path) -> Result<()> {
    write(data, &json!({ "phase": "out" }))
}

fn write(data: &Path, v: &Value) -> Result<()> {
    let t = data.join("restore.json.tmp");
    let mut f = std::fs::File::create(&t)?;
    std::io::Write::write_all(&mut f, v.to_string().as_bytes())?;
    f.sync_all()?;
    std::fs::rename(t, data.join(MARK))?;
    Ok(())
}

/// Move a file or folder. A folder that is its own disk (a mounted dataset) can't be moved
/// itself, so what's inside it is.
fn mv(a: &Path, b: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(b).is_err() && std::fs::rename(a, b).is_ok() {
        return Ok(());
    }
    let m = std::fs::symlink_metadata(a)?;
    if m.is_dir() {
        std::fs::create_dir_all(b)?;
        for e in std::fs::read_dir(a)? {
            let e = e?;
            mv(&e.path(), &b.join(e.file_name()))?;
        }
        let _ = std::fs::remove_dir(a);
        return Ok(());
    }
    if std::fs::rename(a, b).is_ok() {
        return Ok(());
    }
    #[cfg(unix)]
    if m.file_type().is_symlink() {
        let _ = std::fs::remove_file(b);
        std::os::unix::fs::symlink(std::fs::read_link(a)?, b)?;
        return std::fs::remove_file(a);
    }
    std::fs::copy(a, b)?;
    if let Ok(t) = m.modified() {
        let _ = std::fs::File::options().write(true).open(b).and_then(|f| f.set_modified(t));
    }
    std::fs::remove_file(a)
}

/// Everything a restore replaces.
fn live(data: &Path) -> Vec<String> {
    let mut v = tops(data);
    v.retain(|n| n != "restore.json.tmp");
    v.extend(["llamble.db", "llamble.db-wal", "llamble.db-shm"].iter().filter(|n| data.join(n).exists()).map(|n| n.to_string()));
    v
}

/// Runs before the database opens. Safe to run again if it was cut off half way: what's been
/// moved already isn't there to move twice.
pub fn at_start(data: &Path) -> Result<()> {
    let Ok(b) = std::fs::read(data.join(MARK)) else {
        // a restore or move that never got as far as switching over
        for d in [INCOMING, WORK] {
            let _ = std::fs::remove_dir_all(data.join(d));
        }
        return Ok(());
    };
    let v: Value = serde_json::from_slice(&b).unwrap_or_default();
    let (new, old) = (data.join(INCOMING), data.join(OLD));
    let mut phase = v["phase"].as_str().unwrap_or("").to_string();
    if phase == "out" {
        tracing::info!("restore: setting the current data aside");
        if !new.join("llamble.db").exists() {
            bail!("restore: the new data is gone; delete {} to start with the current data", data.join(MARK).display());
        }
        std::fs::create_dir_all(&old)?;
        private(&old);
        for n in live(data) {
            mv(&data.join(&n), &old.join(&n)).with_context(|| format!("moving {n}"))?;
        }
        let _ = std::fs::remove_file(data.join("ADMIN_INVITE.txt"));
        phase = "in".into();
        write(data, &json!({ "phase": phase }))?;
    }
    if phase == "in" {
        for e in std::fs::read_dir(&new).into_iter().flatten().flatten() {
            mv(&e.path(), &data.join(e.file_name())).with_context(|| format!("putting {:?} in place", e.file_name()))?;
        }
        let _ = std::fs::remove_dir_all(&new);
        tracing::info!("restore: the backup is in place");
        write(data, &json!({ "phase": "try", "tries": 1 }))?;
        return Ok(());
    }
    if phase == "try" {
        // it never got as far as answering: after three tries, go back
        let n = v["tries"].as_u64().unwrap_or(0) + 1;
        if n <= 3 || !old.join("llamble.db").exists() {
            return write(data, &json!({ "phase": "try", "tries": n }));
        }
        tracing::error!("restore: Llamble couldn't start with the restored data, going back to what was there before");
        write(data, &json!({ "phase": "back" }))?;
        phase = "back".into();
    }
    if phase == "back" {
        let bad = data.join("backups-restore-that-failed");
        for n in live(data).into_iter().filter(|_| old.join("llamble.db").exists()) {
            mv(&data.join(&n), &bad.join(&n)).or_else(|_| std::fs::create_dir_all(&bad).and_then(|_| mv(&data.join(&n), &bad.join(&n))))?;
        }
        // the database goes last: while it's still in the old folder, we aren't finished
        let mut names: Vec<_> = std::fs::read_dir(&old)?.flatten().map(|e| e.file_name()).collect();
        names.sort_by_key(|n| n == "llamble.db");
        for n in names {
            mv(&old.join(&n), &data.join(&n))?;
        }
        let _ = std::fs::remove_dir_all(&old);
        std::fs::remove_file(data.join(MARK))?;
    }
    Ok(())
}

/// The server answers: the restored data works, so what was there before can go.
pub fn healthy(data: &Path) {
    if data.join(MARK).exists() {
        let _ = std::fs::remove_file(data.join(MARK));
        let old = data.join(OLD);
        std::thread::spawn(move || std::fs::remove_dir_all(old));
        tracing::info!("restore: done");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &Path, n: &str, t: &str) {
        let p = d.join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    fn read(d: &Path, n: &str) -> String {
        std::fs::read_to_string(d.join(n)).unwrap_or_default()
    }
    fn setup() -> PathBuf {
        let d = std::env::temp_dir().join(format!("llamble-restore-{}", crate::error::new_id()));
        for n in ["llamble.db", "llamble.db-wal", "secret.key", "files/a", "files/only-old", "models/m", "backups/config"] {
            put(&d, n, "old");
        }
        for n in ["llamble.db", "secret.key", "files/a"] {
            put(&d.join(INCOMING), n, "new");
        }
        d
    }

    #[test]
    fn swaps_even_when_cut_off() {
        // cut off at every point of the way out and the way in
        for cut in 0..4 {
            let d = setup();
            commit(&d).unwrap();
            if cut > 0 {
                std::fs::create_dir_all(d.join(OLD)).unwrap();
                for n in ["llamble.db", "files", "secret.key"].iter().take(cut) {
                    mv(&d.join(n), &d.join(OLD).join(n)).unwrap();
                }
            }
            at_start(&d).unwrap();
            assert_eq!((read(&d, "llamble.db"), read(&d, "files/a"), read(&d, "files/only-old")), ("new".into(), "new".into(), "".into()));
            assert_eq!((read(&d, "models/m"), read(&d, "backups/config")), ("old".into(), "old".into()));
            assert!(!d.join("llamble.db-wal").exists() && !d.join(INCOMING).exists());
            assert_eq!(read(&d.join(OLD), "files/only-old"), "old");
        }
    }

    #[test]
    fn goes_back_when_it_never_starts() {
        let d = setup();
        commit(&d).unwrap();
        for _ in 0..4 {
            at_start(&d).unwrap();
        }
        assert_eq!((read(&d, "llamble.db"), read(&d, "files/only-old"), read(&d, "models/m")), ("old".into(), "old".into(), "old".into()));
        assert!(!d.join(MARK).exists() && !d.join(OLD).exists());
        at_start(&d).unwrap();
        assert_eq!(read(&d, "secret.key"), "old");
    }

    #[test]
    fn versions() {
        assert!(fits("0.2.112", "0.2.112") && fits("0.2.99", "0.2.112") && fits("0.0.0", "0.2.1") && fits("9.0", "0.0.0"));
        assert!(!fits("0.2.113", "0.2.112") && !fits("0.10.0", "0.9.9"));
    }
}
