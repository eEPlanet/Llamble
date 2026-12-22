//! Locking in the programs that come with packages: game referees, real-time game servers and
//! app servers. They come from the store and run on this machine as the same user as Llamble,
//! so without a lock they could read everything in the data folder (the database, keys,
//! uploads, other games' and apps' data).
//!
//! On Linux, two locks are put on such a process just before it starts, and both work without
//! root, inside Docker too:
//! - Landlock (Linux 5.13+): it may read only its own package's folder and the system's
//!   libraries, and write only its own folders (an app's data folder, a scratch folder). On
//!   Linux 6.7+ it also can't open TCP connections or listen, and on 6.12+ it can't signal
//!   other processes or reach their abstract sockets.
//! - seccomp: it can't make network sockets (only local AF_UNIX ones) or use io_uring, so it has
//!   no network even where a network namespace isn't allowed (Docker's default profile refuses
//!   `unshare`).
//!
//! Everything that needs memory is prepared before the fork ([`Jail::new`]); the child only
//! makes plain system calls ([`Jail::apply`]), which is what `pre_exec` requires.
//!
//! On Windows (the Windows server) the process runs in an AppContainer with no capabilities
//! (sandbox_win.rs): it reaches only its own folders, which Llamble grants it, and has no
//! network. On other systems nothing is locked: [`Jail::files_locked`] and
//! [`Jail::network_locked`] say so, and admins see it in Settings → Games / Apps.

use std::path::{Path, PathBuf};

/// The folders a locked-in process may use.
#[derive(Default, Clone, Debug)]
pub struct Places {
    /// read (and run) only
    pub read: Vec<PathBuf>,
    /// read, write, make and remove files
    pub write: Vec<PathBuf>,
}

impl Places {
    /// A package's own files (read only) and its scratch folder (TMPDIR).
    pub fn package(files: &Path, scratch: &Path) -> Places {
        Places { read: vec![files.to_path_buf()], write: vec![scratch.to_path_buf()] }
    }
}

/// System folders any program needs to start (libraries, the loader, time zones,
/// certificates). Not /home, /root, /run (where the Docker socket can be), /srv, /mnt, /media,
/// /var, nor the rest of /etc.
#[cfg(target_os = "linux")]
const SYSTEM_READ: &[&str] = &[
    "/usr", "/lib", "/lib64", "/lib32", "/libx32", "/bin", "/sbin", "/nix/store",
    "/etc/ld.so.cache", "/etc/ld.so.conf", "/etc/ld.so.conf.d", "/etc/localtime", "/etc/timezone",
    "/etc/ssl", "/etc/ca-certificates", "/etc/pki", "/etc/alternatives", "/etc/fonts",
    "/etc/nsswitch.conf", "/etc/passwd", "/etc/group", "/etc/hosts", "/etc/os-release",
    "/etc/mime.types", "/etc/gai.conf", "/etc/host.conf",
    // the process's own view of itself and of the machine (CPU count, memory). Other
    // processes' /proc files need ptrace access, which Landlock refuses for processes outside
    // the lock (Llamble itself included)
    "/proc", "/sys",
];
/// Devices any program may read and write.
#[cfg(target_os = "linux")]
const SYSTEM_DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom", "/dev/tty"];
/// Shared memory some runtimes need (read, write, make files).
#[cfg(target_os = "linux")]
const SYSTEM_WRITE: &[&str] = &["/dev/shm"];

#[cfg(windows)]
#[path = "sandbox_win.rs"]
pub mod win;

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

    pub const SYS_CREATE_RULESET: libc::c_long = 444;
    pub const SYS_ADD_RULE: libc::c_long = 445;
    pub const SYS_RESTRICT_SELF: libc::c_long = 446;
    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: u32 = 1;

    // filesystem rights (ABI 1 unless noted)
    pub const EXECUTE: u64 = 1 << 0;
    pub const WRITE_FILE: u64 = 1 << 1;
    pub const READ_FILE: u64 = 1 << 2;
    pub const READ_DIR: u64 = 1 << 3;
    const REMOVE_DIR: u64 = 1 << 4;
    const REMOVE_FILE: u64 = 1 << 5;
    const MAKE_CHAR: u64 = 1 << 6;
    const MAKE_DIR: u64 = 1 << 7;
    const MAKE_REG: u64 = 1 << 8;
    const MAKE_SOCK: u64 = 1 << 9;
    const MAKE_FIFO: u64 = 1 << 10;
    const MAKE_BLOCK: u64 = 1 << 11;
    const MAKE_SYM: u64 = 1 << 12;
    const REFER: u64 = 1 << 13; // ABI 2
    const TRUNCATE: u64 = 1 << 14; // ABI 3
    const IOCTL_DEV: u64 = 1 << 15; // ABI 5
    // network rights (ABI 4): none granted, so no TCP bind or connect at all
    const NET_BIND_TCP: u64 = 1 << 0;
    const NET_CONNECT_TCP: u64 = 1 << 1;
    // scopes (ABI 6): no signals to, and no abstract sockets of, processes outside the lock
    const SCOPE_ABSTRACT_UNIX: u64 = 1 << 0;
    const SCOPE_SIGNAL: u64 = 1 << 1;

    pub const FILE_ONLY: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
    pub const READ: u64 = EXECUTE | READ_FILE | READ_DIR;
    pub const DEVICE: u64 = READ_FILE | WRITE_FILE | TRUNCATE | IOCTL_DEV;
    pub const WRITE: u64 = READ | WRITE_FILE | REMOVE_DIR | REMOVE_FILE | MAKE_DIR | MAKE_REG | MAKE_SOCK | MAKE_FIFO | MAKE_SYM | REFER | TRUNCATE;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }

    /// The Landlock version this kernel has (0: none, or turned off).
    pub fn abi() -> i64 {
        let v = unsafe { libc::syscall(SYS_CREATE_RULESET, std::ptr::null::<RulesetAttr>(), 0usize, CREATE_RULESET_VERSION) };
        if v < 0 { 0 } else { v }
    }

    fn handled_fs(abi: i64) -> u64 {
        let mut fs = EXECUTE | WRITE_FILE | READ_FILE | READ_DIR | REMOVE_DIR | REMOVE_FILE | MAKE_CHAR | MAKE_DIR | MAKE_REG | MAKE_SOCK | MAKE_FIFO | MAKE_BLOCK | MAKE_SYM;
        if abi >= 2 { fs |= REFER; }
        if abi >= 3 { fs |= TRUNCATE; }
        if abi >= 5 { fs |= IOCTL_DEV; }
        fs
    }

    /// A ruleset: what's not added to it is refused once the process restricts itself.
    pub struct Ruleset {
        pub fd: OwnedFd,
        handled: u64,
    }

    impl Ruleset {
        pub fn new(abi: i64) -> std::io::Result<Ruleset> {
            let handled = handled_fs(abi);
            let attr = RulesetAttr {
                handled_access_fs: handled,
                handled_access_net: if abi >= 4 { NET_BIND_TCP | NET_CONNECT_TCP } else { 0 },
                scoped: if abi >= 6 { SCOPE_ABSTRACT_UNIX | SCOPE_SIGNAL } else { 0 },
            };
            // the struct grew with the ABI: older kernels refuse fields they don't know
            let size = if abi >= 6 { 24 } else if abi >= 4 { 16 } else { 8 };
            let fd = unsafe { libc::syscall(SYS_CREATE_RULESET, &attr as *const RulesetAttr, size as usize, 0u32) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // the kernel gives it O_CLOEXEC, so the started program never holds it
            Ok(Ruleset { fd: unsafe { OwnedFd::from_raw_fd(fd as i32) }, handled })
        }

        /// Allow `access` in `path` and under it. A path that isn't there is skipped.
        pub fn allow(&self, path: &Path, access: u64) -> std::io::Result<()> {
            let Ok(c) = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str())) else { return Ok(()) };
            let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if fd < 0 {
                return Ok(());
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let is_dir = std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
            let mut access = access & self.handled;
            if !is_dir {
                access &= FILE_ONLY;
            }
            if access == 0 {
                return Ok(());
            }
            let rule = PathBeneath { allowed_access: access, parent_fd: fd.as_raw_fd() };
            let r = unsafe { libc::syscall(SYS_ADD_RULE, self.fd.as_raw_fd(), RULE_PATH_BENEATH, &rule as *const PathBeneath, 0u32) };
            if r < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    // ------------------------------------------------------------ seccomp

    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E; // AUDIT_ARCH_X86_64
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7; // AUDIT_ARCH_AARCH64

    const RET_KILL_PROCESS: u32 = 0x8000_0000;
    const RET_ERRNO: u32 = 0x0005_0000;
    const RET_ALLOW: u32 = 0x7fff_0000;
    const LD_W_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const JEQ_K: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
    const JGE_K: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
    const RET_K: u16 = 0x06; // BPF_RET | BPF_K

    fn st(code: u16, k: u32) -> libc::sock_filter {
        libc::sock_filter { code, jt: 0, jf: 0, k }
    }
    fn jmp(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
        libc::sock_filter { code, jt, jf, k }
    }

    /// The filter: another architecture's system calls (a 32-bit program calling `socketcall`)
    /// end the process; x32 calls, io_uring and any socket but AF_UNIX are refused.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub fn no_network_filter() -> Vec<libc::sock_filter> {
        vec![
            st(LD_W_ABS, 4),                                        // 0: arch
            jmp(JEQ_K, ARCH, 1, 0),                                 // 1
            st(RET_K, RET_KILL_PROCESS),                            // 2
            st(LD_W_ABS, 0),                                        // 3: nr
            jmp(JGE_K, 0x4000_0000, 6, 0),                          // 4: x32 -> 11
            jmp(JEQ_K, libc::SYS_io_uring_setup as u32, 6, 0),      // 5 -> 12
            jmp(JEQ_K, libc::SYS_socket as u32, 0, 3),              // 6 -> 7, else 10
            st(LD_W_ABS, 16),                                       // 7: args[0], low half
            jmp(JEQ_K, libc::AF_UNIX as u32, 1, 0),                 // 8 -> 10
            st(RET_K, RET_ERRNO | libc::EACCES as u32),             // 9
            st(RET_K, RET_ALLOW),                                   // 10
            st(RET_K, RET_ERRNO | libc::EPERM as u32),              // 11
            st(RET_K, RET_ERRNO | libc::ENOSYS as u32),             // 12
        ]
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub fn no_network_filter() -> Vec<libc::sock_filter> {
        vec![]
    }
}

/// What a process gets locked into, prepared before it starts.
pub struct Jail {
    #[cfg(target_os = "linux")]
    ruleset: Option<linux::Ruleset>,
    #[cfg(target_os = "linux")]
    filter: Vec<libc::sock_filter>,
    /// Windows: the folders to grant its app container (None: not locked)
    #[cfg(windows)]
    places: Option<Places>,
    /// TMPDIR for the process
    pub scratch: Option<PathBuf>,
    /// its stderr goes nowhere (referees)
    pub stderr_null: bool,
}

// the filter is plain data and the ruleset an fd: both fine to hand to the pre_exec closure
unsafe impl Send for Jail {}
unsafe impl Sync for Jail {}

impl Jail {
    /// Prepare the lock for a process that may use `places`. Locks this system can't give are
    /// left out (see [`Jail::files_locked`], [`Jail::network_locked`]).
    pub fn new(places: &Places) -> Jail {
        for w in &places.write {
            let _ = std::fs::create_dir_all(w);
        }
        let scratch = places.write.first().cloned();
        if off() {
            return Jail::none(scratch);
        }
        #[cfg(target_os = "linux")]
        {
            let abi = linux::abi();
            let ruleset = if abi > 0 {
                match build(abi, places) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        tracing::warn!("couldn't prepare the file lock for a game or app server: {e}");
                        None
                    }
                }
            } else {
                None
            };
            Jail { ruleset, filter: linux::no_network_filter(), scratch, stderr_null: false }
        }
        #[cfg(windows)]
        {
            let mut j = Jail::none(scratch);
            j.places = Some(places.clone());
            j
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = places;
            Jail::none(scratch)
        }
    }

    fn none(scratch: Option<PathBuf>) -> Jail {
        Jail {
            #[cfg(target_os = "linux")]
            ruleset: None,
            #[cfg(target_os = "linux")]
            filter: vec![],
            #[cfg(windows)]
            places: None,
            scratch,
            stderr_null: false,
        }
    }

    /// It can only reach its own folders.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn files_locked(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.ruleset.is_some();
        #[cfg(windows)]
        return self.places.is_some();
        #[cfg(not(any(target_os = "linux", windows)))]
        false
    }

    /// It can't make network sockets, whether or not it gets its own network namespace.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn network_locked(&self) -> bool {
        #[cfg(target_os = "linux")]
        return !self.filter.is_empty();
        #[cfg(windows)]
        return self.places.is_some();
        #[cfg(not(any(target_os = "linux", windows)))]
        false
    }

    /// Windows: the command that starts `cmd`'s program in its app container, through the
    /// helper (sandbox_win.rs), with the same folder, environment and pipes. None: not locked.
    #[cfg(windows)]
    pub fn wrap(&self, cmd: &tokio::process::Command) -> Option<std::io::Result<tokio::process::Command>> {
        let places = self.places.as_ref()?;
        let std = cmd.as_std();
        let mut env: Vec<(String, String)> = std.get_envs().filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned()))).collect();
        if let Some(t) = &self.scratch {
            let t = abs(t).to_string_lossy().into_owned();
            for k in ["TEMP", "TMP"] {
                if !env.iter().any(|(e, _)| e.eq_ignore_ascii_case(k)) {
                    env.push((k.to_string(), t.clone()));
                }
            }
        }
        if !env.iter().any(|(e, _)| e.eq_ignore_ascii_case("SYSTEMROOT")) {
            if let Ok(r) = std::env::var("SYSTEMROOT") {
                env.push(("SYSTEMROOT".into(), r));
            }
        }
        let key = places.read.first().map(|p| abs(p).parent().map(|q| q.to_path_buf()).unwrap_or_else(|| abs(p))).unwrap_or_default();
        let spec = win::Spec {
            container: win::container_name(&key.to_string_lossy()),
            exe: abs(Path::new(std.get_program())),
            args: std.get_args().map(|a| a.to_string_lossy().into_owned()).collect(),
            cwd: std.get_current_dir().map(abs),
            env,
            read: places.read.iter().map(|p| abs(p)).collect(),
            write: places.write.iter().map(|p| abs(p)).collect(),
        };
        Some(win::helper_command(&spec).map(|mut c| {
            c.stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(if self.stderr_null { std::process::Stdio::null() } else { std::process::Stdio::piped() })
                .kill_on_drop(true);
            c
        }))
    }

    /// Lock the calling process in. Runs in the child between fork and exec: plain system
    /// calls only, no allocation.
    #[cfg(target_os = "linux")]
    pub fn apply(&self) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        if self.ruleset.is_none() && self.filter.is_empty() {
            return Ok(());
        }
        // both locks need this, and it also means nothing it runs can gain rights (setuid)
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // when Llamble runs as root (not the Docker image, which runs as 568): give up every
        // capability, so it can't read other processes' memory or environment with
        // CAP_SYS_PTRACE, or get around file permissions. Dropping always works.
        if unsafe { libc::geteuid() } == 0 {
            #[repr(C)]
            struct CapHeader { version: u32, pid: i32 }
            #[repr(C)]
            struct CapData { effective: u32, permitted: u32, inheritable: u32 }
            let hdr = CapHeader { version: 0x2008_0522, pid: 0 };
            let data = [CapData { effective: 0, permitted: 0, inheritable: 0 }, CapData { effective: 0, permitted: 0, inheritable: 0 }];
            if unsafe { libc::syscall(libc::SYS_capset, &hdr as *const CapHeader, data.as_ptr()) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        if let Some(r) = &self.ruleset {
            if unsafe { libc::syscall(linux::SYS_RESTRICT_SELF, r.fd.as_raw_fd(), 0u32) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        if !self.filter.is_empty() {
            let prog = libc::sock_fprog { len: self.filter.len() as u16, filter: self.filter.as_ptr() as *mut libc::sock_filter };
            if unsafe { libc::prctl(libc::PR_SET_SECCOMP, 2 /* SECCOMP_MODE_FILTER */, &prog as *const libc::sock_fprog, 0, 0) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn build(abi: i64, places: &Places) -> std::io::Result<linux::Ruleset> {
    let r = linux::Ruleset::new(abi)?;
    for p in SYSTEM_READ {
        r.allow(Path::new(p), linux::READ)?;
    }
    for p in SYSTEM_DEVICES {
        r.allow(Path::new(p), linux::DEVICE)?;
    }
    for p in SYSTEM_WRITE {
        r.allow(Path::new(p), linux::WRITE)?;
    }
    for p in &places.read {
        r.allow(&abs(p), linux::READ)?;
    }
    for p in &places.write {
        r.allow(&abs(p), linux::WRITE)?;
    }
    Ok(r)
}

fn abs(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// LLAMBLE_SANDBOX_OFF=1 turns the locks off (for finding out whether a game breaks because of
/// them; admins are told it's off).
fn off() -> bool {
    std::env::var("LLAMBLE_SANDBOX_OFF").as_deref() == Ok("1")
}

/// Whether this system can lock files in (Linux with Landlock on). For the admin pages.
pub fn files_lock_available() -> bool {
    if off() {
        return false;
    }
    #[cfg(target_os = "linux")]
    return linux::abi() > 0;
    #[cfg(windows)]
    return true;
    #[cfg(not(any(target_os = "linux", windows)))]
    false
}

/// A package's scratch folder (its TMPDIR): `<data>/sandbox-tmp/<kind>/<name>`, shared by
/// that package's processes and emptied when Llamble starts ([`clear_scratch`]).
pub fn scratch_dir(data: &Path, kind: &str, name: &str) -> PathBuf {
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.@".contains(c) { c } else { '_' }).collect();
    data.join("sandbox-tmp").join(kind).join(safe)
}

/// Empty every scratch folder (at start, before any package runs).
pub fn clear_scratch(data: &Path) {
    let _ = std::fs::remove_dir_all(data.join("sandbox-tmp"));
}

/// `llamble-server sandbox-selftest` (Windows; the build runs it): starts programs the way game
/// servers start and checks the lock holds: a file in Llamble's data can't be read, the
/// package's own file can, the scratch folder can be written, and the network can't be reached.
/// Exit code 0 when all of that holds.
#[cfg(windows)]
pub async fn selftest() -> i32 {
    let root = std::env::temp_dir().join(format!("llamble-selftest-{}", std::process::id()));
    let data = root.join("data");
    let pkg = data.join("games").join("t").join("1");
    let other = data.join("games").join("other").join("1");
    let scratch = data.join("sandbox-tmp").join("t");
    let _ = std::fs::create_dir_all(&pkg);
    let _ = std::fs::create_dir_all(&other);
    let db = data.join("llamble.db");
    let theirs = other.join("secret.txt");
    let own = pkg.join("own.txt");
    let written = scratch.join("w.txt");
    let _ = std::fs::write(&db, "SECRET");
    let _ = std::fs::write(&theirs, "THEIRS");
    let _ = std::fs::write(&own, "OWN");
    let sys = std::env::var("SYSTEMROOT").unwrap_or_else(|_| r"C:\Windows".into());
    let cmd_exe = PathBuf::from(&sys).join("System32").join("cmd.exe");
    let curl = PathBuf::from(&sys).join("System32").join("curl.exe");
    let mut fails = 0;
    let mut check = |what: &str, good: bool, detail: String| {
        println!("{} {what}: {detail}", if good { "ok  " } else { "FAIL" });
        if !good {
            fails += 1;
        }
    };
    // cmd.exe splits its own command line: plain absolute paths, no quotes, no spaces
    if root.to_string_lossy().contains([' ', '"']) {
        check("a test folder without spaces", false, root.display().to_string());
    }
    // the files really are there: Llamble itself (outside the lock) reads them
    for (f, want) in [(&db, "SECRET"), (&theirs, "THEIRS"), (&own, "OWN")] {
        let got = std::fs::read_to_string(f).unwrap_or_default();
        check(&format!("{} is there", f.display()), got == want, got);
    }
    let run = |exe: PathBuf, args: Vec<String>| {
        let (pkg, scratch) = (pkg.clone(), scratch.clone());
        async move {
            let jail = Jail::new(&Places::package(&pkg, &scratch));
            let mut c = tokio::process::Command::new(&exe);
            c.args(&args).env_clear().current_dir(&pkg);
            let w = jail.wrap(&c).expect("locked")?;
            let mut w = w;
            let out = w.spawn()?.wait_with_output().await?;
            Ok::<_, std::io::Error>((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string()))
        }
    };
    let c = |s: String| vec!["/d".to_string(), "/c".to_string(), s];
    // refused means "Access is denied": "cannot find" would mean the test missed the file
    let refused = |code: i32, out: &str, err: &str, secret: &str| {
        let all = format!("{out} {err}").to_lowercase();
        code != 0 && !out.contains(secret) && all.contains("denied") && !all.contains("cannot find")
    };
    for (what, path, secret) in [("Llamble's database can't be read", &db, "SECRET"), ("another game's files can't be read", &theirs, "THEIRS")] {
        match run(cmd_exe.clone(), c(format!("type {}", path.display()))).await {
            Ok((code, out, err)) => check(what, refused(code, &out, &err, secret), format!("exit {code} {out} {err}")),
            Err(e) => check(what, false, format!("couldn't start: {e}")),
        }
    }
    match run(cmd_exe.clone(), c(format!("dir /b {}", data.display()))).await {
        Ok((code, out, err)) => check("Llamble's data folder can't be listed", refused(code, &out, &err, "llamble.db"), format!("exit {code} {out} {err}")),
        Err(e) => check("Llamble's data folder can't be listed", false, format!("couldn't start: {e}")),
    }
    match run(cmd_exe.clone(), c(format!("type {}", own.display()))).await {
        Ok((code, out, err)) => check("its own package can be read", code == 0 && out.contains("OWN"), format!("exit {code} {out} {err}")),
        Err(e) => check("its own package can be read", false, format!("couldn't start: {e}")),
    }
    match run(cmd_exe.clone(), c(format!("echo hi>{}", written.display()))).await {
        Ok((code, out, err)) => {
            let there = std::fs::read_to_string(&written).unwrap_or_default();
            check("its scratch folder can be written", code == 0 && there.contains("hi"), format!("exit {code} {out} {err}, file: {}", there.trim()))
        }
        Err(e) => check("its scratch folder can be written", false, format!("couldn't start: {e}")),
    }
    match run(cmd_exe.clone(), c(format!("echo x>{}", data.join("planted.txt").display()))).await {
        Ok((code, out, err)) => check("Llamble's data folder can't be written", code != 0 && !data.join("planted.txt").exists(), format!("exit {code} {out} {err}")),
        Err(e) => check("Llamble's data folder can't be written", false, format!("couldn't start: {e}")),
    }
    if curl.exists() {
        match run(curl, vec!["-s".into(), "-m".into(), "8".into(), "-o".into(), "NUL".into(), "-w".into(), "%{http_code}".into(), "https://github.com".into()]).await {
            Ok((code, out, err)) => check("the network can't be reached", code != 0, format!("exit {code} {out} {err}")),
            Err(e) => check("the network can't be reached", false, format!("couldn't start: {e}")),
        }
    } else {
        check("curl.exe for the network check", false, "missing".into());
    }
    let _ = std::fs::remove_dir_all(&root);
    if fails == 0 {
        println!("sandbox selftest: all good");
        0
    } else {
        println!("sandbox selftest: {fails} failed");
        1
    }
}
