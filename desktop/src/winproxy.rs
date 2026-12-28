//! Points the Windows user proxy at us and puts the old settings back afterwards.
//!
//! A proxy left pointing at a dead port means no internet, so there are three
//! nets under a normal restore: the next start of AVPN, a small guard process
//! that outlives a crash, and a RunOnce entry for a power cut.
use serde::{Deserialize, Serialize};
use std::{io, path::{Path, PathBuf}, process::Command, sync::Once};
use windows_sys::Win32::{Foundation::CloseHandle, Networking::WinInet::*, System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE}};
use winreg::{enums::*, RegKey};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const RUN_ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const BYPASS: &str = "localhost;127.*;10.*;192.168.*;172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;<local>";

/// `flags` are the WinINet connection flags; they hold "detect settings
/// automatically", which has no registry value of its own.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
struct Saved { enable: u32, server: Option<String>, bypass: Option<String>, pac: Option<String>, #[serde(default)] flags: Option<u32> }

impl Saved {
    fn flags(&self) -> u32 {
        self.flags.unwrap_or(PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT
            | if self.enable != 0 { PROXY_TYPE_PROXY } else { 0 } | if self.pac.is_some() { PROXY_TYPE_AUTO_PROXY_URL } else { 0 })
    }
}

fn current(k: &RegKey) -> Saved {
    Saved { enable: k.get_value("ProxyEnable").unwrap_or(0), server: k.get_value("ProxyServer").ok(),
        bypass: k.get_value("ProxyOverride").ok(), pac: k.get_value("AutoConfigURL").ok(), flags: query_flags() }
}

/// Is the proxy in force one we set? If the person changed it meanwhile, theirs wins.
fn is_ours(now: &Saved, saved: Option<&Saved>) -> bool {
    now.server.as_deref().is_some_and(|s| s.starts_with("127.0.0.1:"))
        && match saved { Some(s) => now.server != s.server, None => now.bypass.as_deref() == Some(BYPASS) }
}

fn load(backup: &Path) -> Option<Saved> { serde_json::from_slice(&std::fs::read(backup).ok()?).ok() }

/// Written beside, flushed, then renamed: a crash leaves the old file or the new one, never half.
fn store(backup: &Path, s: &Saved) -> io::Result<()> {
    let tmp = backup.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    io::Write::write_all(&mut f, &serde_json::to_vec(s)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, backup)
}

fn key() -> io::Result<RegKey> { RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(KEY, KEY_READ | KEY_WRITE) }
fn put(k: &RegKey, name: &str, v: &Option<String>) -> io::Result<()> {
    match v {
        Some(v) => k.set_value(name, v),
        None => match k.delete_value(name) { Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e), _ => Ok(()) },
    }
}

fn option_list(opts: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW { dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        pszConnection: std::ptr::null_mut(), dwOptionCount: opts.len() as u32, dwOptionError: 0, pOptions: opts.as_mut_ptr() }
}
fn query_flags() -> Option<u32> {
    [INTERNET_PER_CONN_FLAGS_UI, INTERNET_PER_CONN_FLAGS].into_iter().find_map(|what| {
        let mut opts = [INTERNET_PER_CONN_OPTIONW { dwOption: what, ..Default::default() }];
        let mut list = option_list(&mut opts);
        let mut len = list.dwSize;
        // SAFETY: list and opts outlive the call; a flags query writes only dwValue.
        let ok = unsafe { InternetQueryOptionW(std::ptr::null(), INTERNET_OPTION_PER_CONNECTION_OPTION, (&raw mut list).cast(), &mut len) };
        (ok != 0).then(|| unsafe { opts[0].Value.dwValue })
    })
}
/// Best effort: the registry values written next to this are what most programs read.
/// This one also switches off automatic detection, which would otherwise let the
/// local network (WPAD) route browsers around us.
fn set_connection(s: &Saved) {
    let mut text = [&s.server, &s.bypass, &s.pac].map(|v| v.as_deref().unwrap_or("").encode_utf16().chain([0]).collect::<Vec<u16>>());
    let [server, bypass, pac] = &mut text;
    let str_opt = |what, v: &mut Vec<u16>| INTERNET_PER_CONN_OPTIONW { dwOption: what, Value: INTERNET_PER_CONN_OPTIONW_0 { pszValue: v.as_mut_ptr() } };
    let mut opts = [INTERNET_PER_CONN_OPTIONW { dwOption: INTERNET_PER_CONN_FLAGS, Value: INTERNET_PER_CONN_OPTIONW_0 { dwValue: s.flags() } },
        str_opt(INTERNET_PER_CONN_PROXY_SERVER, server), str_opt(INTERNET_PER_CONN_PROXY_BYPASS, bypass), str_opt(INTERNET_PER_CONN_AUTOCONFIG_URL, pac)];
    let list = option_list(&mut opts);
    // SAFETY: every pointer in the list refers to a local that outlives the call.
    unsafe { InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_PER_CONNECTION_OPTION, (&raw const list).cast(), list.dwSize); }
}
fn notify() {
    // SAFETY: both options take no buffer.
    unsafe {
        InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_SETTINGS_CHANGED, std::ptr::null(), 0);
        InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_REFRESH, std::ptr::null(), 0);
    }
}

pub fn enable(port: u16, backup: &Path) -> io::Result<()> {
    let k = key()?;
    let now = current(&k);
    // A readable backup already holds the original; never overwrite it with our own values.
    if load(backup).is_none() { store(backup, &if is_ours(&now, None) { Saved::default() } else { now })?; }
    arm();
    let ours = Saved { enable: 1, server: Some(format!("127.0.0.1:{port}")), bypass: Some(BYPASS.into()), pac: None, flags: Some(PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY) };
    // Server first: from here on a crash is recognised as ours and undone.
    put(&k, "ProxyServer", &ours.server)?;
    apply(&k, &ours)
}

fn apply(k: &RegKey, s: &Saved) -> io::Result<()> {
    set_connection(s);
    put(k, "ProxyServer", &s.server)?;
    put(k, "ProxyOverride", &s.bypass)?;
    k.set_value("ProxyEnable", &s.enable)?;
    put(k, "AutoConfigURL", &s.pac)?;
    notify();
    Ok(())
}

/// Safe to call any time; does nothing unless we changed the proxy earlier
/// (including in a previous run that crashed).
pub fn restore(backup: &Path) -> io::Result<()> {
    if !backup.exists() { return Ok(()); }
    let (k, saved) = (key()?, load(backup));
    if is_ours(&current(&k), saved.as_ref()) { apply(&k, &saved.unwrap_or_default())?; }
    match std::fs::remove_file(backup) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} }
    if let Ok(r) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_ONCE, KEY_WRITE) { let _ = r.delete_value("AVPN"); }
    Ok(())
}

/// Starts the guard process (once) and registers the after-reboot restore.
fn arm() {
    let Ok(exe) = std::env::current_exe() else { return };
    if let Ok((r, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_ONCE) { let _ = r.set_value("AVPN", &format!("\"{}\" --restore", exe.display())); }
    static GUARD: Once = Once::new();
    GUARD.call_once(|| { let _ = Command::new(exe).args(["--guard", &std::process::id().to_string()]).spawn(); });
}

/// Body of the guard process: wait for AVPN to end, however it ends, then restore.
pub fn guard(pid: u32, backup: PathBuf) {
    // SAFETY: the handle is checked and closed; a null handle means AVPN is already gone.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() { WaitForSingleObject(h, INFINITE); CloseHandle(h); }
    }
    let _ = restore(&backup);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(server: &str, bypass: &str) -> Saved { Saved { enable: 1, server: Some(server.into()), bypass: Some(bypass.into()), ..Default::default() } }
    #[test]
    fn ownership() {
        let orig = s("proxy.corp:8080", "x");
        assert!(is_ours(&s("127.0.0.1:5000", BYPASS), Some(&orig)));
        assert!(is_ours(&s("127.0.0.1:5000", "edited"), Some(&orig)));
        assert!(!is_ours(&s("other:3128", "x"), Some(&orig)), "changed by the person: keep theirs");
        assert!(!is_ours(&s("127.0.0.1:8888", "x"), Some(&s("127.0.0.1:8888", "x"))), "we never got to change it");
        assert!(is_ours(&s("127.0.0.1:5000", BYPASS), None) && !is_ours(&s("127.0.0.1:8888", "x"), None), "damaged backup");
    }
    #[test]
    fn backup_file() {
        let f = std::env::temp_dir().join(format!("avpn-test-{}.json", std::process::id()));
        let v = Saved { pac: Some("http://p/x.pac".into()), flags: Some(13), ..s("a:1", "b") };
        store(&f, &v).unwrap();
        store(&f, &v).unwrap();
        assert_eq!(load(&f), Some(v));
        std::fs::write(&f, "{\"enable\":").unwrap();
        assert_eq!(load(&f), None);
        std::fs::write(&f, r#"{"enable":1,"server":"a:1","bypass":null,"pac":null}"#).unwrap();
        assert_eq!(load(&f).unwrap().flags(), PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT | PROXY_TYPE_PROXY);
        std::fs::remove_file(f).unwrap();
    }
}
