//! One locked file or stream that holds a data folder: a tar inside an age file (the open
//! format of https://age-encryption.org, so it can also be opened without Llamble, with the
//! backup password). Used for backups people download, and for everything a move sends.
use anyhow::{anyhow, bail, Context, Result};
use axum::body::{Body, Bytes};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use tokio::sync::mpsc;

type Chunk = std::io::Result<Bytes>;

/// Writes from a blocking thread into an HTTP body.
struct ToBody {
    tx: mpsc::Sender<Chunk>,
    buf: Vec<u8>,
}

const CHUNK: usize = 256 * 1024;

impl Write for ToBody {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        if self.buf.len() >= CHUNK {
            self.flush()?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let b = Bytes::from(std::mem::take(&mut self.buf));
        self.tx.blocking_send(Ok(b)).map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the other side stopped"))
    }
}

/// Reads an HTTP body from a blocking thread.
pub struct FromBody {
    rx: mpsc::Receiver<Chunk>,
    cur: Bytes,
}

impl Read for FromBody {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.cur.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(b)) => self.cur = b,
                Some(Err(e)) => return Err(e),
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.cur.len());
        out[..n].copy_from_slice(&self.cur.split_to(n));
        Ok(n)
    }
}

/// Turn a stream of chunks into something a blocking thread can read.
pub fn reader<E: std::fmt::Display + Send + 'static>(s: impl futures::Stream<Item = std::result::Result<Bytes, E>> + Send + 'static) -> FromBody {
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        use futures::StreamExt;
        let mut s = Box::pin(s);
        while let Some(x) = s.next().await {
            let x = x.map_err(|e| std::io::Error::other(e.to_string()));
            let bad = x.is_err();
            if tx.send(x).await.is_err() || bad {
                return;
            }
        }
    });
    FromBody { rx, cur: Bytes::new() }
}

/// A body made by `f` on a blocking thread. If `f` fails, the connection breaks off, so the
/// other side never takes half a file for a whole one. `done` hears how it ended.
pub fn body(f: impl FnOnce(&mut dyn Write) -> Result<()> + Send + 'static, done: impl FnOnce(bool) + Send + 'static) -> Body {
    let (tx, rx) = mpsc::channel::<Chunk>(8);
    tokio::task::spawn_blocking(move || {
        let mut w = ToBody { tx: tx.clone(), buf: vec![] };
        let r = f(&mut w).and_then(|_| w.flush().map_err(Into::into));
        if let Err(e) = &r {
            tracing::warn!("backup stream stopped: {e:#}");
            let _ = tx.blocking_send(Err(std::io::Error::other("stopped")));
        }
        drop((w, tx));
        done(r.is_ok());
    });
    Body::from_stream(futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|x| (x, rx)) }))
}

/// How hard a password is to guess from a file. A backup password is stretched by the usual
/// amount; a move code is random and only lives for half an hour.
#[derive(Clone, Copy, PartialEq)]
pub enum Lock {
    Password,
    MoveCode,
}

pub fn lock<W: Write>(w: W, pass: &str, how: Lock) -> Result<age::stream::StreamWriter<W>> {
    let mut r = age::scrypt::Recipient::new(age::secrecy::SecretString::from(pass.to_string()));
    r.set_work_factor(if how == Lock::Password { 16 } else { 10 });
    let e = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))?;
    Ok(e.wrap_output(w)?)
}

pub const WRONG_PASSWORD: &str = "That password doesn't open this backup.";

pub fn unlock<R: Read>(r: R, pass: &str) -> Result<age::stream::StreamReader<R>> {
    let d = age::Decryptor::new(r).map_err(|_| anyhow!("That isn't a Llamble backup file."))?;
    let mut id = age::scrypt::Identity::new(age::secrecy::SecretString::from(pass.to_string()));
    id.set_max_work_factor(20);
    d.decrypt(std::iter::once(&id as &dyn age::Identity)).map_err(|_| anyhow!(WRONG_PASSWORD))
}

/// Lock a small message.
pub fn seal(b: &[u8], pass: &str) -> Result<Vec<u8>> {
    let mut out = vec![];
    let mut w = lock(&mut out, pass, Lock::MoveCode)?;
    w.write_all(b)?;
    w.finish()?;
    Ok(out)
}

pub fn open(b: &[u8], pass: &str) -> Result<Vec<u8>> {
    let mut out = vec![];
    unlock(b, pass)?.read_to_end(&mut out)?;
    Ok(out)
}

/// One file or link in a data folder: its path inside the folder (always with /), size, and
/// when it changed (seconds).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Item(pub String, pub u64, pub u64);

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// Every file and link under these top-level entries. Links are never followed.
pub fn list(root: &Path, tops: &[String]) -> Vec<Item> {
    fn walk(root: &Path, rel: String, out: &mut Vec<Item>) {
        let p = root.join(&rel);
        let Ok(m) = std::fs::symlink_metadata(&p) else { return };
        if m.is_dir() {
            let Ok(d) = std::fs::read_dir(&p) else { return };
            for e in d.flatten() {
                match e.file_name().to_str() {
                    Some(n) => walk(root, format!("{rel}/{n}"), out),
                    None => tracing::warn!("backup: skipped a file whose name can't be read in {}", p.display()),
                }
            }
        } else if m.is_file() {
            out.push(Item(rel, m.len(), mtime(&m)));
        } else if m.file_type().is_symlink() {
            out.push(Item(rel, 0, 0));
        }
    }
    let mut out = vec![];
    for t in tops {
        walk(root, t.clone(), &mut out);
    }
    out
}

pub struct Packer<W: Write> {
    tar: tar::Builder<W>,
}

impl<W: Write> Packer<W> {
    pub fn new(w: W) -> Self {
        let mut tar = tar::Builder::new(w);
        tar.follow_symlinks(false);
        Packer { tar }
    }
    pub fn text(&mut self, name: &str, b: &[u8]) -> Result<()> {
        let mut h = tar::Header::new_gnu();
        h.set_size(b.len() as u64);
        h.set_mode(0o600);
        self.tar.append_data(&mut h, name, b)?;
        Ok(())
    }
    /// Add a file from the data folder. One that's gone by now is left out (it was deleted
    /// while we worked); one that shrank is filled up, so the archive stays readable.
    pub fn file(&mut self, root: &Path, it: &Item) -> Result<()> {
        let p = root.join(&it.0);
        let Ok(m) = std::fs::symlink_metadata(&p) else { return Ok(()) };
        let mut h = tar::Header::new_gnu();
        h.set_metadata(&m);
        if m.file_type().is_symlink() {
            h.set_size(0);
            self.tar.append_link(&mut h, &it.0, std::fs::read_link(&p)?)?;
            return Ok(());
        }
        let f = match std::fs::File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(|| it.0.clone()),
        };
        h.set_size(m.len());
        self.tar.append_data(&mut h, &it.0, f.take(m.len()).chain(std::io::repeat(0)).take(m.len()))?;
        Ok(())
    }
    pub fn finish(self) -> Result<W> {
        Ok(self.tar.into_inner()?)
    }
}

/// Unpack a tar into a folder. Nothing can land outside it. Entries named in `keep` are
/// handed back instead of written.
pub fn unpack(r: impl Read, into: &Path, keep: &[&str], mut progress: impl FnMut(u64)) -> Result<std::collections::HashMap<String, Vec<u8>>> {
    unpack_with(r, into, keep, |_, _| {}, &mut progress)
}

/// The same, and `note` hears each entry in `keep` as it comes by.
pub fn unpack_with(r: impl Read, into: &Path, keep: &[&str], mut note: impl FnMut(&str, &[u8]), progress: &mut dyn FnMut(u64)) -> Result<std::collections::HashMap<String, Vec<u8>>> {
    let mut a = tar::Archive::new(r);
    a.set_preserve_permissions(true);
    a.set_overwrite(true);
    let mut got = std::collections::HashMap::new();
    let mut done = 0u64;
    let mut links: Vec<(PathBuf, PathBuf)> = vec![];
    for e in a.entries()? {
        let mut e = e.context("this backup is damaged or cut short")?;
        let path = e.path()?.into_owned();
        let rel: PathBuf = path.components().filter(|c| !matches!(c, Component::CurDir | Component::RootDir)).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            bail!("this backup has a file in a place it shouldn't");
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        let size = e.size();
        if keep.contains(&name.as_str()) {
            let mut b = vec![];
            e.by_ref().take(256 * 1024 * 1024).read_to_end(&mut b)?;
            note(&name, &b);
            got.insert(name, b);
            continue;
        }
        let to = into.join(&rel);
        match e.header().entry_type() {
            // made last, so nothing is ever written through one
            tar::EntryType::Symlink => {
                if let Some(t) = e.link_name()? {
                    links.push((to, t.into_owned()));
                }
                continue;
            }
            tar::EntryType::Directory => {
                std::fs::create_dir_all(&to)?;
                continue;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::GNUSparse => {}
            _ => continue,
        }
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        let _ = std::fs::remove_file(&to);
        e.unpack(&to).with_context(|| format!("couldn't write {name}"))?;
        done += size;
        progress(done);
    }
    // read to the very end: a locked file only proves it's whole at its last block
    let mut r = a.into_inner();
    std::io::copy(&mut r, &mut std::io::sink()).context("this backup is damaged or cut short")?;
    for (to, t) in links {
        #[cfg(unix)]
        {
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d)?;
            }
            let _ = std::fs::remove_file(&to);
            std::os::unix::fs::symlink(t, &to)?;
        }
        #[cfg(not(unix))]
        let _ = (to, t);
    }
    Ok(got)
}

/// Copy a live SQLite database page by page (its own backup call), so the copy is whole even
/// while something is writing to it.
pub fn copy_db(from: &Path, to: &Path) -> Result<()> {
    use libsqlite3_sys as sq;
    use std::ffi::{CStr, CString};
    let c = |p: &Path| CString::new(p.to_string_lossy().as_bytes().to_vec());
    let (a, b, main) = (c(from)?, c(to)?, CString::new("main")?);
    let _ = std::fs::remove_file(to);
    // SAFETY: plain use of SQLite's C interface; every handle is closed on every way out.
    unsafe {
        let (mut src, mut dst) = (std::ptr::null_mut(), std::ptr::null_mut());
        let r1 = sq::sqlite3_open_v2(a.as_ptr(), &mut src, sq::SQLITE_OPEN_READWRITE, std::ptr::null());
        let r2 = sq::sqlite3_open_v2(b.as_ptr(), &mut dst, sq::SQLITE_OPEN_READWRITE | sq::SQLITE_OPEN_CREATE, std::ptr::null());
        let mut rc = if r1 != sq::SQLITE_OK { r1 } else { r2 };
        let mut why = String::new();
        if rc == sq::SQLITE_OK {
            sq::sqlite3_busy_timeout(src, 15_000);
            let h = sq::sqlite3_backup_init(dst, main.as_ptr(), src, main.as_ptr());
            if h.is_null() {
                rc = sq::sqlite3_errcode(dst);
            } else {
                let mut tries = 0;
                loop {
                    rc = sq::sqlite3_backup_step(h, -1);
                    if (rc == sq::SQLITE_BUSY || rc == sq::SQLITE_LOCKED) && tries < 60 {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        continue;
                    }
                    break;
                }
                let f = sq::sqlite3_backup_finish(h);
                rc = if rc == sq::SQLITE_DONE { f } else { rc };
            }
            if rc != sq::SQLITE_OK {
                why = CStr::from_ptr(sq::sqlite3_errstr(rc)).to_string_lossy().into_owned();
            }
        }
        sq::sqlite3_close(src);
        sq::sqlite3_close(dst);
        if rc != sq::SQLITE_OK {
            bail!("couldn't copy the database {}: {why} ({rc})", from.display());
        }
    }
    Ok(())
}

/// Is this file an SQLite database?
pub fn is_db(p: &Path) -> bool {
    let mut b = [0u8; 16];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && &b == b"SQLite format 3\0"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("llamble-pack-{n}-{}", crate::error::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn there_and_back() {
        let (a, b) = (dir("a"), dir("b"));
        std::fs::create_dir_all(a.join("files/x")).unwrap();
        std::fs::write(a.join("files/x/one"), vec![7u8; 700_000]).unwrap();
        std::fs::write(a.join("two"), b"2").unwrap();
        let mut out = vec![];
        let mut p = Packer::new(lock(&mut out, "pw", Lock::MoveCode).unwrap());
        p.text("note", b"hello").unwrap();
        for i in list(&a, &["files".into(), "two".into(), "gone".into()]) {
            p.file(&a, &i).unwrap();
        }
        p.finish().unwrap().finish().unwrap();
        let got = unpack(unlock(&out[..], "pw").unwrap(), &b, &["note"], |_| {}).unwrap();
        assert_eq!(got["note"], b"hello");
        assert_eq!(list(&a, &["files".into(), "two".into()]), list(&b, &["files".into(), "two".into()]));
        // the wrong password, a cut file and a changed file are all refused
        assert!(unlock(&out[..], "pW").is_err());
        assert!(unlock(&out[..out.len() - 20], "pw").map(|r| unpack(r, &dir("c"), &[], |_| {})).unwrap().is_err());
        let mut bad = out.clone();
        let n = bad.len() / 2;
        bad[n] ^= 1;
        assert!(unpack(unlock(&bad[..], "pw").unwrap(), &dir("d"), &[], |_| {}).is_err());
    }

    #[test]
    fn nothing_lands_outside() {
        let mut t = tar::Builder::new(vec![]);
        let mut h = tar::Header::new_gnu();
        h.set_size(1);
        h.as_gnu_mut().unwrap().name[..9].copy_from_slice(b"../escape");
        h.set_cksum();
        t.append(&h, &b"x"[..]).unwrap();
        let d = dir("e");
        assert!(unpack(&t.into_inner().unwrap()[..], &d, &[], |_| {}).is_err());
        assert!(!d.parent().unwrap().join("escape").exists());
    }
}
