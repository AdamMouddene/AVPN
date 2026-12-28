//! Points the macOS web proxy of every network service at us and puts the old
//! settings back afterwards. Same three nets as on Windows: the next start of
//! AVPN, a guard process that outlives a crash, and a login item for a power cut.
use serde::{Deserialize, Serialize};
use std::{io, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Once, time::Duration};

const BYPASS: &[&str] = &["localhost", "127.0.0.1", "*.local", "169.254/16", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"];

#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
struct Server { on: bool, host: String, port: u16, #[serde(default)] login: bool }
#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
struct Service { name: String, web: Server, secure: Server, pac: String, pac_on: bool, detect: bool, bypass: Vec<String> }

fn fail(m: impl Into<String>) -> io::Error { io::Error::other(m.into()) }

/// networksetup reports most failures as text, not as an exit code.
fn setup(args: &[&str]) -> io::Result<String> {
    let o = Command::new("/usr/sbin/networksetup").args(args).stdin(Stdio::null()).output()?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    if !o.status.success() || t.contains("** Error") || t.contains("requires admin") { return Err(fail(format!("{} {}", t.trim(), String::from_utf8_lossy(&o.stderr).trim()).trim().to_string())); }
    Ok(t)
}
fn field<'a>(t: &'a str, name: &str) -> &'a str { t.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')).map_or("", str::trim) }
fn server(t: &str) -> Server {
    Server { on: field(t, "Enabled") == "Yes", host: field(t, "Server").into(), port: field(t, "Port").parse().unwrap_or(0), login: field(t, "Authenticated Proxy Enabled") == "1" }
}
/// The first line is an explanation; a star marks a service that is switched off.
fn names(t: &str) -> Vec<String> { t.lines().skip(1).filter(|l| !l.is_empty() && !l.starts_with('*')).map(String::from).collect() }
fn domains(t: &str) -> Vec<String> { if t.contains("There aren't any") { vec![] } else { t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect() } }

fn read(name: &str) -> io::Result<Service> {
    let pac = setup(&["-getautoproxyurl", name])?;
    let url = field(&pac, "URL");
    Ok(Service { name: name.into(), web: server(&setup(&["-getwebproxy", name])?), secure: server(&setup(&["-getsecurewebproxy", name])?),
        pac: if url == "(null)" { String::new() } else { url.into() }, pac_on: field(&pac, "Enabled") == "Yes",
        detect: setup(&["-getproxyautodiscovery", name])?.trim_end().ends_with("On"), bypass: domains(&setup(&["-getproxybypassdomains", name])?) })
}
fn on(b: bool) -> &'static str { if b { "on" } else { "off" } }
fn write(s: &Service) -> io::Result<()> {
    let n = s.name.as_str();
    for (set, state, v) in [("-setwebproxy", "-setwebproxystate", &s.web), ("-setsecurewebproxy", "-setsecurewebproxystate", &s.secure)] {
        // An empty server cannot be set; switching it off is what counts.
        if !v.host.is_empty() { setup(&[set, n, &v.host, &v.port.to_string()])?; }
        setup(&[state, n, on(v.on)])?;
    }
    if !s.pac.is_empty() { setup(&["-setautoproxyurl", n, &s.pac])?; }
    setup(&["-setautoproxystate", n, on(s.pac_on)])?;
    setup(&["-setproxyautodiscovery", n, on(s.detect)])?;
    let mut a = vec!["-setproxybypassdomains", n];
    if s.bypass.is_empty() { a.push("Empty") } else { a.extend(s.bypass.iter().map(String::as_str)) }
    setup(&a).map(drop)
}
fn is_ours(s: &Service) -> bool { s.secure.on && s.secure.host == "127.0.0.1" && s.bypass == BYPASS }

fn load(backup: &Path) -> Option<Vec<Service>> { serde_json::from_slice(&std::fs::read(backup).ok()?).ok() }
/// Written beside, flushed, then renamed: a crash leaves the old file or the new one, never half.
fn store(backup: &Path, s: &[Service]) -> io::Result<()> {
    let tmp = backup.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    io::Write::write_all(&mut f, &serde_json::to_vec(s)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, backup)
}

pub fn enable(port: u16, backup: &Path) -> io::Result<()> {
    let now = names(&setup(&["-listallnetworkservices"])?).iter().map(|n| read(n)).collect::<io::Result<Vec<_>>>()?;
    if now.iter().any(|s| s.web.login || s.secure.login) { return Err(fail("your proxy needs a password, which AVPN could not put back. Turn that proxy off first")); }
    // Keep the originals from an earlier enable; never save our own values as someone's.
    let mut saved = load(backup).unwrap_or_default();
    for s in &now {
        if saved.iter().any(|o| o.name == s.name) { continue; }
        saved.push(if is_ours(s) { Service { name: s.name.clone(), ..Default::default() } } else { s.clone() });
    }
    store(backup, &saved)?;
    arm();
    let us = Server { on: true, host: "127.0.0.1".into(), port, login: false };
    for s in now {
        // Bypass list first: with it, a half-finished change is recognised as ours and undone.
        setup(&[&["-setproxybypassdomains", s.name.as_str()], BYPASS].concat())?;
        write(&Service { web: us.clone(), secure: us.clone(), pac_on: false, detect: false, bypass: BYPASS.iter().map(|b| b.to_string()).collect(), ..s })?;
    }
    // Without administrator rights macOS can ignore the change without saying so.
    let live = Command::new("/usr/sbin/scutil").arg("--proxy").output()?;
    let live = String::from_utf8_lossy(&live.stdout).into_owned();
    if !live.lines().any(|l| l.trim() == format!("HTTPSPort : {port}")) { return Err(fail("the change did not take effect. Your Mac account needs administrator rights")); }
    Ok(())
}

/// Safe to call any time; does nothing unless we changed the proxy earlier
/// (including in a previous run that crashed).
pub fn restore(backup: &Path) -> io::Result<()> {
    if !backup.exists() { return Ok(()); }
    let saved = load(backup).unwrap_or_default();
    let mut first = Ok(());
    for name in names(&setup(&["-listallnetworkservices"])?) {
        let r = read(&name).and_then(|now| {
            if !is_ours(&now) { return Ok(()); } // changed by the person meanwhile: theirs wins
            write(&saved.iter().find(|s| s.name == name).cloned().unwrap_or(Service { name: name.clone(), ..Default::default() }))
        });
        if first.is_ok() { first = r; }
    }
    first?;
    match std::fs::remove_file(backup) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} }
    if let Some(p) = login_item() { let _ = std::fs::remove_file(p); }
    Ok(())
}

fn login_item() -> Option<PathBuf> { Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/LaunchAgents/app.avpn.restore.plist")) }
fn xml(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

/// Starts the guard process (once) and registers the after-restart restore.
fn arm() {
    let Ok(exe) = std::env::current_exe() else { return };
    if let Some(p) = login_item() {
        let _ = p.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(p, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>app.avpn.restore</string><key>RunAtLoad</key><true/><key>ProgramArguments</key><array><string>{}</string><string>--restore</string></array></dict></plist>\n", xml(&exe.to_string_lossy())));
    }
    static GUARD: Once = Once::new();
    GUARD.call_once(|| {
        use std::os::unix::process::CommandExt;
        let _ = Command::new(exe).args(["--guard", &std::process::id().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
    });
}

/// Body of the guard process: when AVPN ends, however it ends, macOS gives us another parent.
pub fn guard(pid: u32, backup: PathBuf) {
    while std::os::unix::process::parent_id() == pid { std::thread::sleep(Duration::from_millis(400)); }
    let _ = restore(&backup);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_networksetup() {
        assert_eq!(server("Enabled: Yes\nServer: proxy.corp\nPort: 8080\nAuthenticated Proxy Enabled: 0\n"), Server { on: true, host: "proxy.corp".into(), port: 8080, login: false });
        assert_eq!(server("Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0\n"), Server::default());
        assert_eq!(names("An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Old VPN\nUSB 10/100 LAN\n"), ["Wi-Fi", "USB 10/100 LAN"]);
        assert!(domains("There aren't any bypass domains set on Wi-Fi.\n").is_empty());
        assert_eq!(domains("*.local\n169.254/16\n"), ["*.local", "169.254/16"]);
    }
    #[test]
    fn ownership() {
        let ours = Service { secure: Server { on: true, host: "127.0.0.1".into(), port: 5000, login: false }, bypass: BYPASS.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        assert!(is_ours(&ours));
        assert!(!is_ours(&Service { bypass: vec!["*.local".into()], ..ours.clone() }), "someone else's local proxy");
        assert!(!is_ours(&Service { secure: Server { host: "proxy.corp".into(), ..ours.secure.clone() }, ..ours }));
    }
}
