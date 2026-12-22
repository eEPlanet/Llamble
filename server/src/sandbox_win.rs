//! The Windows server's lock for game and app servers: an AppContainer.
//!
//! A process in an AppContainer with no capabilities can't open files unless their access list
//! names its container (or "all application packages", which Windows itself grants on its own
//! folders and Program Files), and it has no network at all, loopback included. Llamble's data
//! lives in %LOCALAPPDATA%, which grants neither, so the database, keys, uploads and other
//! packages are out of reach. Llamble grants the container its own package folder (read and
//! run) and its scratch / data folders (change), each time it starts one.
//!
//! tokio can't start a process in an AppContainer (that needs a process attribute std doesn't
//! offer), so Llamble starts itself as a small helper, `llamble-server sandbox-run SPEC`, with
//! the usual pipes; the helper puts the real program in the container on the same pipes, in a
//! job that ends it when the helper goes (Llamble stopping it, or Llamble going), and exits
//! with its exit code. If the container can't be made, the helper refuses to start the program
//! ("fails closed") and says why on stderr.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SET_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName};
use windows_sys::Win32::Security::{FreeSid, ACL, DACL_SECURITY_INFORMATION, PSID, SECURITY_CAPABILITIES, SUB_CONTAINERS_AND_OBJECTS_INHERIT};
use windows_sys::Win32::Storage::FileSystem::{FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

/// What the helper starts, and where it may go.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Spec {
    pub container: String,
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

/// The exit code when the lock couldn't be put on (the program never started).
pub const NOT_LOCKED: i32 = 86;

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// An AppContainer name for a package: letters, digits and dots, at most 64.
pub fn container_name(key: &str) -> String {
    use sha2::Digest;
    let h = hex::encode(&sha2::Sha256::digest(key.as_bytes())[..12]);
    format!("Llamble.Pkg.{h}")
}

/// Without these in its environment, starting a program in an app container fails with
/// ERROR_ENVVAR_NOT_FOUND (203): Windows rewrites them to the container's folders.
const PROFILE_VARS: [&str; 5] = ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP"];

/// `\\?\C:\dir` -> `C:\dir` (network paths, `\\?\UNC\...`, are left as they are).
fn plain_path(p: &std::path::Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// The helper's command line for `spec` (the caller adds the pipes).
pub fn helper_command(spec: &Spec) -> std::io::Result<tokio::process::Command> {
    let me = std::env::current_exe()?;
    let mut cmd = tokio::process::Command::new(me);
    cmd.arg("sandbox-run").arg(serde_json::to_string(spec).map_err(std::io::Error::other)?);
    cmd.env_clear();
    // the helper itself is an ordinary Windows program: it needs these to start. The profile
    // folders are passed on because Windows needs them to make an app container's environment
    // (it points them at the container's own folders); they're only paths, the lock still holds.
    for k in ["SYSTEMROOT", "SYSTEMDRIVE", "WINDIR"].into_iter().chain(PROFILE_VARS) {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    if let Some(d) = &spec.cwd {
        cmd.current_dir(d);
    }
    Ok(cmd)
}

/// `llamble-server sandbox-run SPEC`: start the program in its container, wait, pass on its
/// exit code. Never returns.
pub fn run_helper(spec_json: &str) -> ! {
    let code = match serde_json::from_str::<Spec>(spec_json) {
        Ok(spec) => match run(&spec) {
            Ok(c) => c as i32,
            Err(e) => {
                eprintln!("[llamble] couldn't lock the program in, so it wasn't started: {e}");
                NOT_LOCKED
            }
        },
        Err(e) => {
            eprintln!("[llamble] bad sandbox spec: {e}");
            NOT_LOCKED
        }
    };
    std::process::exit(code)
}

struct Sid(PSID);
impl Drop for Sid {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                FreeSid(self.0);
            }
        }
    }
}

fn last(what: &str) -> String {
    format!("{what} failed (error {})", unsafe { GetLastError() })
}

fn container_sid(name: &str) -> Result<Sid, String> {
    let n = wide(OsStr::new(name));
    let mut sid: PSID = std::ptr::null_mut();
    let hr = unsafe { CreateAppContainerProfile(n.as_ptr(), n.as_ptr(), n.as_ptr(), std::ptr::null(), 0, &mut sid) };
    if hr >= 0 {
        return Ok(Sid(sid));
    }
    // already made (an earlier start): look it up
    let hr2 = unsafe { DeriveAppContainerSidFromAppContainerName(n.as_ptr(), &mut sid) };
    if hr2 >= 0 {
        return Ok(Sid(sid));
    }
    Err(format!("making the app container failed (0x{:08x}, 0x{:08x})", hr as u32, hr2 as u32))
}

/// Add (or set again) an entry for the container to a folder's access list, inherited by
/// everything in it.
fn grant(path: &std::path::Path, sid: PSID, access: u32) -> Result<(), String> {
    let _ = std::fs::create_dir_all(path);
    let p = wide(path.as_os_str());
    let mut old: *mut ACL = std::ptr::null_mut();
    let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
    let r = unsafe { GetNamedSecurityInfoW(p.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut old, std::ptr::null_mut(), &mut sd) };
    if r != 0 {
        return Err(format!("reading the access list of {} failed (error {r})", path.display()));
    }
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: SET_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: TRUSTEE_W { pMultipleTrustee: std::ptr::null_mut(), MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE, TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_UNKNOWN, ptstrName: sid as *mut u16 },
    };
    let mut new: *mut ACL = std::ptr::null_mut();
    let r = unsafe { SetEntriesInAclW(1, &ea, old, &mut new) };
    if r != 0 {
        unsafe { LocalFree(sd as _) };
        return Err(format!("making the access list of {} failed (error {r})", path.display()));
    }
    let r = unsafe { SetNamedSecurityInfoW(p.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), new, std::ptr::null()) };
    unsafe {
        LocalFree(new as _);
        LocalFree(sd as _);
    }
    if r != 0 {
        return Err(format!("setting the access list of {} failed (error {r})", path.display()));
    }
    Ok(())
}

/// One argument, quoted the way Windows programs split their command line.
fn quote(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{0b}', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat('\\').take(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat('\\').take(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat('\\').take(backslashes * 2));
    out.push('"');
}

fn run(spec: &Spec) -> Result<u32, String> {
    let sid = container_sid(&spec.container)?;
    for p in &spec.read {
        grant(p, sid.0, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)?;
    }
    for p in &spec.write {
        grant(p, sid.0, FILE_ALL_ACCESS)?;
    }
    // the program gets the helper's own pipes, and only those
    let std_handles: [HANDLE; 3] = unsafe { [GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE), GetStdHandle(STD_ERROR_HANDLE)] };
    let mut inherit: Vec<HANDLE> = vec![];
    for h in std_handles {
        if !h.is_null() && h as isize != -1 && !inherit.contains(&h) {
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
            inherit.push(h);
        }
    }
    let mut caps = SECURITY_CAPABILITIES { AppContainerSid: sid.0, Capabilities: std::ptr::null_mut(), CapabilityCount: 0, Reserved: 0 };
    let mut size = 0usize;
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut size) };
    let mut buf = vec![0u8; size.max(64)];
    let list = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    if unsafe { InitializeProcThreadAttributeList(list, 2, 0, &mut size) } == 0 {
        return Err(last("InitializeProcThreadAttributeList"));
    }
    struct List(LPPROC_THREAD_ATTRIBUTE_LIST);
    impl Drop for List {
        fn drop(&mut self) {
            unsafe { DeleteProcThreadAttributeList(self.0) };
        }
    }
    let _list = List(list);
    if unsafe { UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize, &mut caps as *mut _ as *const _, std::mem::size_of::<SECURITY_CAPABILITIES>(), std::ptr::null_mut(), std::ptr::null()) } == 0 {
        return Err(last("setting the app container"));
    }
    if !inherit.is_empty() && unsafe { UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherit.as_ptr() as *const _, inherit.len() * std::mem::size_of::<HANDLE>(), std::ptr::null_mut(), std::ptr::null()) } == 0 {
        return Err(last("setting the handles"));
    }
    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = std_handles[0];
    si.StartupInfo.hStdOutput = std_handles[1];
    si.StartupInfo.hStdError = std_handles[2];
    si.lpAttributeList = list;

    let mut line = String::new();
    quote(&spec.exe.to_string_lossy(), &mut line);
    for a in &spec.args {
        line.push(' ');
        quote(a, &mut line);
    }
    let mut line: Vec<u16> = wide(OsStr::new(&line));
    let exe = wide(spec.exe.as_os_str());
    // the environment block: KEY=VALUE\0 ... \0 (never empty: two zeros at least)
    let mut env: Vec<u16> = vec![];
    let mut pairs: Vec<(String, String)> = spec.env.clone();
    for k in ["SYSTEMROOT", "SYSTEMDRIVE", "WINDIR"].into_iter().chain(PROFILE_VARS) {
        if !pairs.iter().any(|(x, _)| x.eq_ignore_ascii_case(k)) {
            if let Ok(v) = std::env::var(k) {
                pairs.push((k.to_string(), v));
            }
        }
    }
    // Windows wants the block sorted by name (case-insensitive)
    pairs.sort_by_key(|(k, _)| k.to_uppercase());
    for (k, v) in &pairs {
        env.extend(OsStr::new(&format!("{k}={v}")).encode_wide());
        env.push(0);
    }
    if env.is_empty() {
        env.push(0);
    }
    env.push(0);
    // a canonical path (\\?\C:\...) as the working folder breaks programs such as cmd.exe
    // ("UNC paths are not supported"), so it's given as a plain C:\... path
    let cwd = spec.cwd.as_ref().map(|d| wide(plain_path(d).as_os_str()));

    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(last("CreateJobObject"));
    }
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe { SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) } == 0 {
        return Err(last("SetInformationJobObject"));
    }

    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            env.as_ptr() as *const _,
            cwd.as_ref().map(|c| c.as_ptr()).unwrap_or(std::ptr::null()),
            &si.StartupInfo,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(last("starting the program in its app container"));
    }
    if unsafe { AssignProcessToJobObject(job, pi.hProcess) } == 0 {
        let e = last("AssignProcessToJobObject");
        unsafe {
            TerminateProcess(pi.hProcess, NOT_LOCKED as u32);
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        return Err(e);
    }
    unsafe {
        ResumeThread(pi.hThread);
        CloseHandle(pi.hThread);
    }
    let mut code = 1u32;
    unsafe {
        if WaitForSingleObject(pi.hProcess, INFINITE) == WAIT_OBJECT_0 {
            GetExitCodeProcess(pi.hProcess, &mut code);
        }
        CloseHandle(pi.hProcess);
    }
    // closing the job (when the helper exits) ends anything the program left running
    drop(sid);
    Ok(code)
}

#[cfg(test)]
mod tests {
    #[test]
    fn quoting() {
        let q = |a: &str| {
            let mut s = String::new();
            super::quote(a, &mut s);
            s
        };
        assert_eq!(q("plain"), "plain");
        assert_eq!(q("two words"), "\"two words\"");
        assert_eq!(q(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(q(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(q(""), "\"\"");
    }

    #[test]
    fn plain_paths() {
        use std::path::Path;
        assert_eq!(super::plain_path(Path::new(r"\\?\C:\Users\x")), Path::new(r"C:\Users\x"));
        assert_eq!(super::plain_path(Path::new(r"C:\a")), Path::new(r"C:\a"));
        assert_eq!(super::plain_path(Path::new(r"\\?\UNC\srv\s")), Path::new(r"\\?\UNC\srv\s"));
    }
}
