//! Updates from this project's GitHub releases. Only a file called MacDock.exe from this repository
//! is accepted, over HTTPS, and only if it matches the SHA-256 GitHub publishes for it.
use crate::prefs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::*;
use windows::Data::Json::JsonObject;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

pub const REPO: &str = "AJITHKS099/Mac-OS-style-taskbar-for-windows";
pub const VERSION: &str = match option_env!("MACDOCK_VERSION") { Some(v) => v, None => env!("CARGO_PKG_VERSION") };
const FILE: &str = "MacDock.exe";
const LIMIT: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum State { Idle, Checking, Current, Found(String), Loading(String), Ready(String), Failed(String) }
#[derive(Clone, Copy, PartialEq)]
pub enum Ask { Check, Install, Auto }

pub struct Updater { pub state: Arc<Mutex<State>>, ask: Sender<Ask> }

#[derive(Debug, PartialEq)]
pub struct Release { pub version: String, url: String, sha: String }

pub fn number(v: &str) -> Option<(u32, u32, u32)> {
    let mut p = v.trim().trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let r = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(r)
}

/// Read GitHub's description of the latest release, refusing anything unexpected.
pub fn read_release(json: &str) -> std::result::Result<Release, String> {
    let bad = |_| "GitHub sent an answer I couldn't read".to_string();
    let o = JsonObject::Parse(&HSTRING::from(json)).map_err(bad)?;
    let version = o.GetNamedString(h!("tag_name")).map_err(bad)?.to_string().trim_start_matches('v').to_string();
    if number(&version).is_none() { return Err("The release has no usable version number".into()); }
    let assets = o.GetNamedArray(h!("assets")).map_err(bad)?;
    for i in 0..assets.Size().unwrap_or(0) {
        let Ok(a) = assets.GetObjectAt(i) else { continue };
        let get = |k: &HSTRING| a.GetNamedString(k).map(|s| s.to_string()).unwrap_or_default();
        if get(h!("name")) != FILE { continue; }
        let (url, sha) = (get(h!("browser_download_url")), get(h!("digest")));
        if !url.starts_with(&format!("https://github.com/{REPO}/releases/download/")) { return Err("The download is not from this project".into()); }
        let sha = sha.strip_prefix("sha256:").filter(|s| s.len() == 64).ok_or("The release has no checksum")?.to_lowercase();
        return Ok(Release { version, url, sha });
    }
    Err(format!("The release has no {FILE}"))
}

pub fn sha256(d: &[u8]) -> String {
    let mut h = [0u8; 32];
    let ok = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, d, &mut h) }.is_ok();
    if ok { h.iter().map(|b| format!("{b:02x}")).collect() } else { String::new() }
}

struct Net(*mut std::ffi::c_void);
impl Drop for Net { fn drop(&mut self) { if !self.0.is_null() { unsafe { let _ = WinHttpCloseHandle(self.0); } } } }

fn get(url: &str) -> std::result::Result<Vec<u8>, String> {
    let off = |_| "Couldn't reach GitHub".to_string();
    let rest = url.strip_prefix("https://").ok_or("Only secure downloads are allowed")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    unsafe {
        let s = Net(WinHttpOpen(w!("MacDock"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0));
        if s.0.is_null() { return Err(off(())); }
        let _ = WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 30_000);
        let c = Net(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0));
        if c.0.is_null() { return Err(off(())); }
        // The secure flag also makes Windows refuse a redirect to an insecure address.
        let r = Net(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(path), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() { return Err(off(())); }
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).map_err(|_| off(()))?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| off(()))?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut()).map_err(|_| off(()))?;
        match code { 200 => {} 404 => return Err("No release has been published yet".into()), 403 | 429 => return Err("GitHub is busy, try again later".into()), c => return Err(format!("GitHub answered with error {c}")) }
        let (mut out, mut buf) = (Vec::new(), vec![0u8; 64 << 10]);
        loop {
            let mut got = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut got).map_err(|_| "The download was interrupted".to_string())?;
            if got == 0 { return Ok(out); }
            out.extend_from_slice(&buf[..got as usize]);
            if out.len() > LIMIT { return Err("The download is too large".into()); }
        }
    }
}

fn latest() -> std::result::Result<Release, String> {
    let b = get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))?;
    read_release(&String::from_utf8_lossy(&b))
}

fn beside(exe: &Path, ext: &str) -> PathBuf { exe.with_extension(ext) }

/// Put the new file in place of the running one. Windows allows renaming a program while it runs.
pub fn swap(exe: &Path, new: &[u8]) -> std::io::Result<()> {
    let (fresh, old) = (beside(exe, "new"), beside(exe, "old"));
    std::fs::write(&fresh, new)?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    if let Err(e) = std::fs::rename(&fresh, exe) { let _ = std::fs::rename(&old, exe); return Err(e); }
    Ok(())
}
/// Undo `swap`. The bad file may still be running or being scanned, so it is moved aside rather than
/// deleted, and a busy moment is waited out.
pub fn roll_back(exe: &Path) -> bool {
    let (old, bad) = (beside(exe, "old"), beside(exe, "bad"));
    if !old.exists() { return false; }
    for _ in 0..40 {
        let _ = std::fs::remove_file(&bad);
        if !exe.exists() || std::fs::rename(exe, &bad).is_ok() {
            if std::fs::rename(&old, exe).is_ok() { let _ = std::fs::remove_file(&bad); return true; }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

fn install(r: &Release, exe: &Path) -> std::result::Result<(), String> {
    let b = get(&r.url)?;
    if sha256(&b) != r.sha || !b.starts_with(b"MZ") { return Err("The download was damaged, so it was not installed".into()); }
    swap(exe, &b).map_err(|_| "Couldn't write to the app's folder".to_string())
}

impl Updater {
    pub fn start(exe: PathBuf) -> Updater {
        let state = Arc::new(Mutex::new(State::Idle));
        let (ask, asked) = channel();
        let st = state.clone();
        std::thread::spawn(move || {
            let set = |s: State| { *st.lock().unwrap() = s; crate::wake(); };
            let mut wait = Duration::from_secs(25); // let sign-in settle and the network come up
            let mut found: Option<Release> = None;
            loop {
                let ask = match asked.recv_timeout(wait) { Ok(a) => a, Err(RecvTimeoutError::Timeout) => Ask::Auto, Err(_) => return };
                wait = Duration::from_secs(6 * 3600);
                if ask == Ask::Auto { for e in ["old", "bad"] { let _ = std::fs::remove_file(beside(&exe, e)); } }
                // One version is already in place and only needs a restart.
                if matches!(*st.lock().unwrap(), State::Ready(_)) { continue; }
                let p = prefs::load().unwrap_or_default();
                if ask == Ask::Auto && !p.auto_update { continue; }
                if ask != Ask::Install || found.is_none() {
                    set(State::Checking);
                    found = match latest() {
                        Ok(r) if number(&r.version) > number(VERSION) => Some(r),
                        Ok(_) => { set(State::Current); continue; }
                        Err(e) => { set(State::Failed(e)); if ask == Ask::Auto { wait = Duration::from_secs(1800); } continue; }
                    };
                }
                let Some(r) = &found else { continue };
                if ask == Ask::Check || ask == Ask::Auto && r.version == p.skip { set(State::Found(r.version.clone())); continue; }
                set(State::Loading(r.version.clone()));
                match install(r, &exe) { Ok(()) => set(State::Ready(r.version.clone())), Err(e) => { found = None; set(State::Failed(e)) } }
            }
        });
        Updater { state, ask }
    }
    pub fn now(&self) -> State { self.state.lock().unwrap().clone() }
    pub fn ask(&self, a: Ask) { let _ = self.ask.send(a); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn json(tag: &str, name: &str, url: &str, digest: &str) -> String { format!(r#"{{"tag_name":"{tag}","assets":[{{"name":"other.txt"}},{{"name":"{name}","browser_download_url":"{url}","digest":"{digest}"}}]}}"#) }
    #[test] fn versions_compare_as_numbers() {
        assert!(number("v1.10.0") > number("1.9.9")); assert_eq!(number("1.0"), None); assert_eq!(number("1.0.0-beta"), None); assert_eq!(number("1.0.0.1"), None);
    }
    #[test] fn only_our_checked_file_is_accepted() {
        let (url, d) = (format!("https://github.com/{REPO}/releases/download/v1.2.0/MacDock.exe"), format!("sha256:{}", "A".repeat(64)));
        let r = read_release(&json("v1.2.0", "MacDock.exe", &url, &d)).unwrap();
        assert_eq!((r.version.as_str(), r.sha.as_str()), ("1.2.0", "a".repeat(64).as_str()));
        assert!(read_release(&json("v1.2.0", "MacDock.exe", "https://github.com/someone/else/releases/download/v1/MacDock.exe", &d)).is_err());
        assert!(read_release(&json("v1.2.0", "MacDock.exe", &url, "")).is_err());
        assert!(read_release(&json("v1.2.0", "Evil.exe", &url, &d)).is_err());
        assert!(read_release(&json("latest", "MacDock.exe", &url, &d)).is_err());
        assert!(read_release("<html>").is_err());
    }
    #[test] fn checksum_is_sha256() { assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"); }
    #[test] fn roll_back_works_while_the_bad_version_is_running() {
        let d = std::env::temp_dir().join(format!("macdock-busy-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let e = d.join("MacDock.exe");
        std::fs::write(&e, "good").unwrap();
        swap(&e, &std::fs::read(r"C:\Windows\System32\ping.exe").unwrap()).unwrap();
        let mut c = std::process::Command::new(&e).args(["-n", "5", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(std::fs::remove_file(&e).is_err() || !e.exists());
        assert!(roll_back(&e));
        assert_eq!(std::fs::read(&e).unwrap(), b"good");
        let _ = c.kill(); let _ = c.wait();
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test] fn swap_and_roll_back() {
        let d = std::env::temp_dir().join(format!("macdock-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let e = d.join("MacDock.exe");
        std::fs::write(&e, "one").unwrap();
        swap(&e, b"two").unwrap(); assert_eq!(std::fs::read(&e).unwrap(), b"two");
        assert!(roll_back(&e)); assert_eq!(std::fs::read(&e).unwrap(), b"one");
        assert!(!roll_back(&e)); assert!(e.exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
