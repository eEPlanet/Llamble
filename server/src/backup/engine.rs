//! Running restic and rclone. Secrets go through the environment, never the command line.
use super::*;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// What went wrong: in words for the page, and as the tool said it for the server's log.
#[derive(Debug, Clone, Default)]
pub struct Fail {
    pub say: String,
    pub raw: String,
    pub away: bool,
    pub damaged: bool,
    pub packs: Vec<String>,
}

pub type Res<T> = Result<T, Fail>;

fn fail(say: &str) -> Fail {
    Fail { say: say.into(), ..Default::default() }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        let missing = e.kind() == std::io::ErrorKind::NotFound;
        Fail { say: if missing { "The backup tools are missing from this install.".into() } else { format!("Couldn't run the backup tools: {e}") }, raw: e.to_string(), ..Default::default() }
    }
}

/// LLAMBLE_RESTIC / LLAMBLE_RCLONE, or next to this program, or on the PATH.
fn tool(name: &str) -> PathBuf {
    if let Some(p) = std::env::var_os(format!("LLAMBLE_{}", name.to_uppercase())).filter(|p| !p.is_empty()) {
        return p.into();
    }
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(&file))).filter(|p| p.exists()).unwrap_or_else(|| file.into())
}

/// Both tools are here (an install built without them can't make backups).
pub fn installed() -> bool {
    ["restic", "rclone"].iter().all(|n| {
        let t = tool(n);
        t.is_file() || std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&t).is_file()))
    })
}

pub fn clean(s: &str) -> bool {
    !s.chars().any(|c| c.is_control())
}

/// Where a place's backups are, as restic says it.
fn repo(data: &Path, p: &Place) -> String {
    if p.kind != "local" {
        return format!("rclone:place:{}", p.path);
    }
    let own = data.join("backups");
    let d = if p.path.is_empty() { own } else { PathBuf::from(&p.path) };
    std::path::absolute(&d).unwrap_or(d).to_string_lossy().into_owned()
}

/// A place as rclone settings.
fn place_env(p: &Place) -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = vec![];
    match p.kind.as_str() {
        "smb" => {
            v.push(("TYPE", "smb".into()));
            v.push(("HOST", p.host.clone()));
            v.push(("PORT", if p.port == 0 { 445 } else { p.port }.to_string()));
            v.push(("USER", p.user.clone()));
            v.push(("PASS", p.secret.clone()));
        }
        "sftp" => {
            v.push(("TYPE", "sftp".into()));
            v.push(("HOST", p.host.clone()));
            v.push(("PORT", if p.port == 0 { 22 } else { p.port }.to_string()));
            v.push(("USER", p.user.clone()));
            if p.key.is_empty() {
                v.push(("PASS", p.secret.clone()));
            } else {
                v.push(("KEY_PEM", p.key.trim().replace("\r\n", "\n").replace('\n', "\\n")));
            }
            if !p.host_keys.is_empty() {
                v.push(("HOST_KEYS", p.host_keys.clone()));
            }
        }
        "s3" => {
            let e = p.endpoint.to_lowercase();
            let who = [("backblazeb2", "Other"), ("cloudflarestorage", "Cloudflare"), ("wasabisys", "Wasabi"), ("amazonaws", "AWS"), ("digitaloceanspaces", "DigitalOcean"), ("minio", "Minio")];
            let provider = if e.is_empty() { "AWS" } else { who.iter().find(|(k, _)| e.contains(k)).map(|x| x.1).unwrap_or("Other") };
            v.push(("TYPE", "s3".into()));
            v.push(("PROVIDER", provider.into()));
            v.push(("ACCESS_KEY_ID", p.user.clone()));
            v.push(("SECRET_ACCESS_KEY", p.secret.clone()));
            v.push(("ENDPOINT", p.endpoint.clone()));
            v.push(("REGION", p.region.clone()));
            v.push(("NO_CHECK_BUCKET", "true".into()));
        }
        _ => {}
    }
    v
}

/// Our own settings only: nothing meant for another restic or rclone on this machine.
fn base(mut c: Command, p: Option<&Place>) -> Command {
    for (k, _) in std::env::vars_os() {
        let n = k.to_string_lossy();
        if n.starts_with("RESTIC_") || n.starts_with("RCLONE_") || n.starts_with("AWS_") {
            c.env_remove(&k);
        }
    }
    c.env("RCLONE_CONFIG", "").env("RCLONE_CONTIMEOUT", "15s").env("RCLONE_TIMEOUT", "2m").env("RCLONE_LOW_LEVEL_RETRIES", "3").env("RCLONE_RETRIES", "2");
    for (k, v) in p.map(place_env).unwrap_or_default() {
        c.env(format!("RCLONE_CONFIG_PLACE_{k}"), v);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // no console window
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c
}

pub fn restic(data: &Path, password: &str, p: &Place) -> Command {
    let mut c = base(Command::new(tool("restic")), Some(p));
    // restic starts rclone by name, so its folder goes first on the PATH
    if let Some(dir) = tool("rclone").parent().filter(|d| !d.as_os_str().is_empty()) {
        let old = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) = std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&old))) {
            c.env("PATH", path);
        }
    }
    c.env("RESTIC_PASSWORD", password).env("RESTIC_REPOSITORY", repo(data, p)).env("RESTIC_CACHE_DIR", data.join(CACHE)).env("RESTIC_PROGRESS_FPS", "1");
    c
}

/// Turn what a tool said into something a person can act on.
pub fn explain(raw: &str, code: Option<i32>, p: &Place) -> Fail {
    let l = raw.to_lowercase();
    let has = |x: &[&str]| x.iter().any(|x| l.contains(x));
    let (say, away) = if code == Some(12) || has(&["wrong password or no key found"]) {
        ("The backups in this place are locked with a different backup password.", false)
    } else if has(&["host key mismatch", "knownhosts"]) {
        ("This server isn't the one that was added: its identity key changed. If you replaced it, remove this place and add it again.", false)
    } else if has(&["unable to authenticate", "logon is invalid", "signaturedoesnotmatch", "invalidaccesskeyid", "access denied", "accessdenied", "403 forbidden", "logon failure", "status code: 403", "permission denied"]) {
        ("The sign-in was refused, or it isn't allowed to write there.", false)
    } else if has(&["no space left", "disk full", "quota", "not enough space"]) {
        ("There's no room left there.", false)
    } else if has(&["nosuchbucket", "bad network name", "network name cannot be found", "network name not found", "share name cannot be found", "object name not found", "directory not found"]) {
        ("That folder or bucket isn't there.", false)
    } else if has(&["connection refused", "no route to host", "i/o timeout", "no such host", "network is unreachable", "timed out", "host is down", "connection reset", "context deadline"]) {
        ("It couldn't be reached. If it's a PC, it may be off.", true)
    } else if code == Some(11) || has(&["already locked"]) {
        ("Another backup is still using this place.", true)
    } else if p.kind == "local" && has(&["read-only file system"]) {
        ("That folder can't be written to.", false)
    } else {
        ("The backup tool stopped with an error. The server's log has the details.", false)
    };
    Fail { say: say.into(), raw: raw.trim().chars().take(600).collect(), away, ..Default::default() }
}

/// Run to the end; `line` hears each line of output.
async fn run_lines(mut c: Command, p: &Place, ok: &[i32], limit: std::time::Duration, mut line: impl FnMut(&str)) -> Res<i32> {
    let mut k = c.spawn()?;
    let (out, mut err) = (k.stdout.take().unwrap(), k.stderr.take().unwrap());
    let errs = tokio::spawn(async move {
        let mut b = vec![];
        let _ = err.read_to_end(&mut b).await;
        String::from_utf8_lossy(&b).into_owned()
    });
    let work = async {
        let mut r = BufReader::new(out).lines();
        while let Ok(Some(l)) = r.next_line().await {
            line(&l);
        }
        k.wait().await
    };
    let st = match tokio::time::timeout(limit, work).await {
        Ok(st) => st?,
        Err(_) => return Err(Fail { say: "It took too long and was stopped.".into(), raw: "timeout".into(), away: true, ..Default::default() }),
    };
    let e = errs.await.unwrap_or_default();
    let code = st.code().unwrap_or(-1);
    if ok.contains(&code) {
        if code != 0 {
            tracing::warn!("backup: {}", e.trim());
        }
        Ok(code)
    } else {
        Err(explain(&e, Some(code), p))
    }
}

async fn run_text(c: Command, p: &Place) -> Res<String> {
    let mut o = String::new();
    run_lines(c, p, &[0], HOURS, |l| {
        o.push_str(l);
        o.push('\n');
    })
    .await?;
    Ok(o)
}

const HOURS: std::time::Duration = std::time::Duration::from_secs(48 * 3600);

/// A password the way rclone wants it in its settings.
pub async fn obscure(plain: &str) -> Res<String> {
    let mut c = base(Command::new(tool("rclone")), None);
    c.args(["obscure", "-"]).stdin(Stdio::piped());
    let mut k = c.spawn()?;
    k.stdin.take().unwrap().write_all(plain.as_bytes()).await?;
    let o = k.wait_with_output().await?;
    if !o.status.success() {
        return Err(fail("Couldn't use that password."));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn rclone(p: &Place, args: &[&str]) -> Command {
    let mut c = base(Command::new(tool("rclone")), Some(p));
    c.args(args).args(["--retries", "1", "--low-level-retries", "1", "--contimeout", "10s", "--timeout", "30s"]);
    c
}

const TEST: std::time::Duration = std::time::Duration::from_secs(60);

/// Try a place before it's added: write a small file, read it back, delete it. For a server,
/// its identity key is remembered now, so nobody can pose as it later. Returns free space.
pub async fn test(data: &Path, p: &mut Place, write: bool) -> Res<Option<u64>> {
    if p.kind == "local" {
        let d = PathBuf::from(repo(data, p));
        if write {
            std::fs::create_dir_all(&d)?;
            let f = d.join(".llamble-test");
            std::fs::write(&f, b"ok").map_err(|e| Fail { say: "That folder can't be written to.".into(), raw: e.to_string(), ..Default::default() })?;
            let _ = std::fs::remove_file(f);
        } else if !d.is_dir() {
            return Err(fail("That folder isn't there."));
        }
        return Ok(free_space(&d));
    }
    if p.kind == "sftp" && p.host_keys.is_empty() {
        let dir = data.join(WORK);
        std::fs::create_dir_all(&dir)?;
        private(&dir);
        let f = dir.join(format!("{}.conf", crate::error::new_id()));
        std::fs::write(&f, "[place]\ntype = sftp\n")?;
        let mut c = rclone(p, &["lsf", "place:", "--max-depth", "1", "--sftp-pin-host-key"]);
        c.env("RCLONE_CONFIG", &f);
        let r = run_lines(c, p, &[0, 3], TEST, |_| {}).await;
        let t = std::fs::read_to_string(&f).unwrap_or_default();
        let _ = std::fs::remove_file(&f);
        r?;
        p.host_keys = t.lines().find_map(|l| l.strip_prefix("host_keys = ")).unwrap_or("").trim().to_string();
        if p.host_keys.is_empty() {
            return Err(fail("The server didn't say who it is, so it can't be trusted with backups."));
        }
    }
    if write {
        let at = format!("place:{}/llamble-test-{}", p.path, crate::error::new_id());
        let mut c = rclone(p, &["rcat", &at]);
        c.stdin(Stdio::piped());
        let mut k = c.spawn()?;
        k.stdin.take().unwrap().write_all(b"llamble").await?;
        let o = tokio::time::timeout(TEST, k.wait_with_output()).await.map_err(|_| explain("i/o timeout", None, p))??;
        if !o.status.success() {
            return Err(explain(&String::from_utf8_lossy(&o.stderr), o.status.code(), p));
        }
        let back = run_text(rclone(p, &["cat", &at]), p).await?;
        run_lines(rclone(p, &["deletefile", &at]), p, &[0], TEST, |_| {}).await?;
        if back.trim() != "llamble" {
            return Err(fail("A test file didn't come back the way it was written."));
        }
    }
    if p.kind == "s3" {
        return Ok(None);
    }
    let about = run_text(rclone(p, &["about", "place:", "--json"]), p).await.ok();
    // smb needs the share in the path
    let about = match about {
        Some(a) => Some(a),
        None => run_text(rclone(p, &["about", &format!("place:{}", p.path), "--json"]), p).await.ok(),
    };
    Ok(about.and_then(|a| serde_json::from_str::<Value>(&a).ok()).and_then(|a| a["free"].as_u64()))
}

/// Every backup in a place, newest first.
pub async fn snapshots(data: &Path, password: &str, p: &Place) -> Res<Vec<Snap>> {
    let mut c = restic(data, password, p);
    c.args(["snapshots", "--json", "--no-lock"]);
    let t = match run_text(c, p).await {
        Ok(t) => t,
        Err(e) if e.raw.contains("unable to open config file") || e.raw.contains("does not exist") => return Err(fail("There are no Llamble backups there.")),
        Err(e) => return Err(e),
    };
    let v: Vec<Value> = t.lines().find_map(|l| serde_json::from_str(l).ok()).unwrap_or_default();
    let mut out: Vec<Snap> = v
        .iter()
        .filter_map(|s| {
            let tag = |k: &str| s["tags"].as_array().and_then(|t| t.iter().filter_map(|x| x.as_str()).find_map(|x| x.strip_prefix(k)));
            Some(Snap {
                id: tag("b:")?.to_string(),
                snap: s["id"].as_str()?.to_string(),
                at: chrono::DateTime::parse_from_rfc3339(s["time"].as_str()?).ok()?.timestamp_millis(),
                version: tag("v:").unwrap_or("").to_string(),
                bytes: s["summary"]["total_bytes_processed"].as_u64().unwrap_or(0),
                before: tag("before").is_some(),
            })
        })
        .collect();
    out.sort_by_key(|s| -s.at);
    Ok(out)
}

/// Make sure a place has a store for backups that our password opens.
async fn ready(data: &Path, c: &Config, p: &Place) -> Res<()> {
    let mut q = restic(data, &c.password, p);
    q.args(["cat", "config", "--no-lock"]);
    let mut k = q.spawn()?;
    let mut e = String::new();
    let mut err = k.stderr.take().unwrap();
    let mut out = k.stdout.take().unwrap();
    let mut o = String::new();
    let _ = tokio::join!(err.read_to_string(&mut e), out.read_to_string(&mut o));
    let code = k.wait().await?.code();
    if code == Some(0) {
        return Ok(());
    }
    if code == Some(12) && p.kind == "local" && p.path.is_empty() {
        // left from an instance that was here before this one was restored: keep it, out of the way
        let old = data.join(format!("backups-{}", now_ms() / 1000));
        tracing::warn!("backup: {} is locked with another password, moved to {}", data.join("backups").display(), old.display());
        std::fs::rename(data.join("backups"), old)?;
    } else if code != Some(10) {
        return Err(explain(&e, code, p));
    }
    if p.kind == "local" {
        std::fs::create_dir_all(repo(data, p))?;
    }
    let mut q = restic(data, &c.password, p);
    q.args(["init", "--json"]);
    run_text(q, p).await.map(|_| ())
}

/// One backup to one place: store, drop the ones past their time, check. Returns what the
/// place holds now and how much room that takes.
pub async fn backup_to(s: &Shared, c: &Config, p: &Place, id: &str, before: bool, was: &PlaceState) -> Res<(Vec<Snap>, u64)> {
    let data = std::path::absolute(&s.cfg.data_dir)?;
    let say = |x: &str| if c.places.len() > 1 { format!("{}: {x}", p.name) } else { x.to_string() };
    step("backup", say("Saving"), 0, 0);
    ready(&data, c, p).await?;
    // a lock left by a backup that was cut off (only stale ones are removed)
    let mut q = restic(&data, &c.password, p);
    q.arg("unlock");
    let _ = run_text(q, p).await;
    if was.damaged {
        // restic's own steps: forget what's gone, read every file again so what's missing is
        // stored anew, and (after the backup) drop what can't be saved from older ones
        tracing::warn!("backup: repairing {}", p.name);
        step("backup", say("Repairing"), 0, 0);
        if !was.packs.is_empty() {
            let mut q = restic(&data, &c.password, p);
            // it leaves copies of what it could still read where it runs
            let _ = std::fs::create_dir_all(data.join(WORK));
            q.current_dir(data.join(WORK)).args(["repair", "packs"]).args(&was.packs);
            let _ = run_lines(q, p, &[0], HOURS, |_| {}).await;
            let _ = std::fs::remove_dir_all(data.join(WORK));
        }
        let mut q = restic(&data, &c.password, p);
        q.args(["repair", "index"]);
        run_lines(q, p, &[0], HOURS, |_| {}).await?;
    }

    let mut q = restic(&data, &c.password, p);
    q.current_dir(&data);
    q.args(["backup", "--json", "--host", "llamble", "--group-by", "host", "--retry-lock", "5m", "--tag", &format!("b:{id}"), "--tag", &format!("v:{}", crate::config::server_version())]);
    if before {
        q.args(["--tag", "before"]);
    }
    if was.damaged {
        q.arg("--force");
    }
    q.arg("--").arg(SNAP).args(tops(&data));
    let mut snap = String::new();
    // 3 = something couldn't be read. A file deleted while we worked is fine; that's looked at below.
    let mut unread: Vec<String> = vec![];
    let mut k = q.spawn()?;
    let (out, err) = (k.stdout.take().unwrap(), k.stderr.take().unwrap());
    let mut o = BufReader::new(out).lines();
    let mut e = BufReader::new(err).lines();
    let mut errs = String::new();
    let (mut a, mut b) = (true, true);
    while a || b {
        tokio::select! {
            l = o.next_line(), if a => match l {
                Ok(Some(l)) => if let Ok(v) = serde_json::from_str::<Value>(&l) {
                    match v["message_type"].as_str() {
                        Some("status") => step("backup", say("Saving"), v["bytes_done"].as_u64().unwrap_or(0), v["total_bytes"].as_u64().unwrap_or(0)),
                        Some("summary") => snap = v["snapshot_id"].as_str().unwrap_or("").to_string(),
                        _ => {}
                    }
                },
                _ => a = false,
            },
            l = e.next_line(), if b => match l {
                Ok(Some(l)) => {
                    match serde_json::from_str::<Value>(&l) {
                        Ok(v) if v["message_type"] == "error" => unread.push(v["item"].as_str().unwrap_or("").to_string()),
                        _ => if errs.len() < 20_000 { errs.push_str(&l); errs.push('\n') },
                    }
                }
                _ => b = false,
            },
        }
    }
    let code = k.wait().await?.code();
    if code == Some(3) {
        let still: Vec<&String> = unread.iter().filter(|f| f.is_empty() || data.join(f).exists()).collect();
        if !still.is_empty() || snap.is_empty() {
            return Err(Fail { say: "Some files couldn't be read, so this backup isn't complete.".into(), raw: format!("{still:?} {errs}"), ..Default::default() });
        }
    } else if code != Some(0) || snap.is_empty() {
        return Err(explain(&errs, code, p));
    }

    if was.damaged {
        let mut q = restic(&data, &c.password, p);
        q.args(["repair", "snapshots", "--forget"]);
        run_lines(q, p, &[0], HOURS, |_| {}).await?;
    }

    step("backup", say("Tidying up older backups"), 0, 0);
    let undo: Vec<Snap> = snapshots(&data, &c.password, p).await?.into_iter().filter(|x| x.before && now_ms() - x.at < 14 * 86_400_000).collect();
    let mut q = restic(&data, &c.password, p);
    q.args(["forget", "--group-by", "", "--keep-within", "1d", "--keep-daily", &c.daily.max(1).to_string(), "--keep-weekly", &c.weekly.to_string(), "--retry-lock", "5m", "--prune"]);
    for x in &undo {
        q.args(["--keep-tag", &format!("b:{}", x.id)]);
    }
    run_lines(q, p, &[0], HOURS, |_| {}).await?;

    step("backup", say("Checking"), 0, 0);
    let mut q = restic(&data, &c.password, p);
    q.args(["check", "--retry-lock", "5m"]);
    if p.kind == "local" {
        // read a seventh of it each time as well, so a failing disk shows within a week
        q.arg(format!("--read-data-subset={}/7", now_ms() / 86_400_000 % 7 + 1));
    }
    check(q, p).await?;

    let snaps = snapshots(&data, &c.password, p).await?;
    if !snaps.iter().any(|x| x.id == id) {
        return Err(fail("The backup didn't show up there after it was saved."));
    }
    let mut q = restic(&data, &c.password, p);
    q.args(["stats", "--mode", "raw-data", "--json", "--no-lock"]);
    let stored = run_text(q, p).await.ok().and_then(|t| t.lines().find_map(|l| serde_json::from_str::<Value>(l).ok())).and_then(|v| v["total_size"].as_u64()).unwrap_or(0);
    Ok((snaps, stored))
}

/// restic's own check. A part that's gone would be asked for again and again for a quarter of an
/// hour each, so it's stopped as soon as it says one is missing.
async fn check(mut q: Command, p: &Place) -> Res<()> {
    let mut k = q.spawn()?;
    let mut out = k.stdout.take().unwrap();
    let drain = tokio::spawn(async move { tokio::io::copy(&mut out, &mut tokio::io::sink()).await });
    let mut e = BufReader::new(k.stderr.take().unwrap()).lines();
    let (mut all, mut gone) = (String::new(), false);
    while let Ok(Some(l)) = e.next_line().await {
        gone = l.starts_with("pack ") && l.ends_with("does not exist");
        if all.len() < 20_000 {
            all.push_str(&l);
            all.push('\n');
        }
        if gone {
            let _ = k.start_kill();
            break;
        }
    }
    let code = k.wait().await?.code();
    drain.abort();
    if code == Some(0) && !gone {
        return Ok(());
    }
    let mut f = explain(&all, code, p);
    if f.away && !gone {
        return Err(f);
    }
    f.packs = all.lines().find_map(|l| l.trim().strip_prefix("restic repair packs ")).map(|l| l.split(' ').filter(|x| x.len() == 64 && x.chars().all(|c| c.is_ascii_hexdigit())).map(String::from).collect()).unwrap_or_default();
    Err(Fail { say: "Some of the backups there are damaged. The next backup repairs what it can. If this keeps happening, the disk or the storage may be failing.".into(), away: false, damaged: true, ..f })
}

/// Take a backup out of a place, into an empty folder.
pub async fn take(data: &Path, password: &str, p: &Place, snap: &str, into: &Path, mut progress: impl FnMut(u64, u64)) -> Res<()> {
    let mut c = restic(data, password, p);
    c.args(["restore", "--json", "--no-lock", "--target"]).arg(into).args(["--", snap]);
    run_lines(c, p, &[0], HOURS, |l| {
        if let Ok(v) = serde_json::from_str::<Value>(l) {
            if v["message_type"] == "status" {
                progress(v["bytes_restored"].as_u64().unwrap_or(0), v["total_bytes"].as_u64().unwrap_or(0));
            }
        }
    })
    .await
    .map(|_| ())
}

/// A backup as one tar stream, for the file people download. Runs on a blocking thread.
pub fn dump(data: &Path, password: &str, p: &Place, snap: &str, w: &mut dyn std::io::Write) -> anyhow::Result<()> {
    let mut c = restic(data, password, p);
    c.args(["dump", "--no-lock", "--archive", "tar", "--", snap, "/"]);
    let mut c = c.into_std();
    c.stderr(Stdio::null());
    let mut k = c.spawn()?;
    let r = std::io::copy(k.stdout.as_mut().unwrap(), w);
    if r.is_err() {
        let _ = k.kill();
    }
    let st = k.wait()?;
    r?;
    anyhow::ensure!(st.success(), "restic stopped with {st}");
    Ok(())
}
