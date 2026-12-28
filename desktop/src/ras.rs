//! Full-device tunnel through the SSTP client built into Windows.
//! Per-user phonebook entry, so no administrator rights are needed.
use std::{process::Stdio, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
use tokio::{process::Command, time::timeout};
use windows_sys::Win32::NetworkManagement::Rras::{RasEnumConnectionsW, RasGetConnectStatusW, RasHangUpW, RASCS_Connected, ERROR_BUFFER_TOO_SMALL, HRASCONN, RASCONNSTATUSW, RASCONNW};

pub const ENTRY: &str = "AVPN";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn system32(rel: &str) -> std::path::PathBuf {
    // Absolute path: never resolve system tools through PATH or the current folder.
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::Path::new(&root).join("System32").join(rel)
}

async fn run(cmd: &mut Command, secs: u64) -> Result<(i32, String), String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).creation_flags(CREATE_NO_WINDOW);
    let out = timeout(Duration::from_secs(secs), cmd.output()).await
        .map_err(|_| "timed out".to_string())?.map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    Ok((out.status.code().unwrap_or(-1), text))
}

async fn write_entry(host: &str, split: bool) -> Result<(), String> {
    if !crate::gate::valid_host(host) { return Err("invalid server name".into()); }
    // Values travel through the environment, so nothing is ever parsed as script.
    const SCRIPT: &str = "$ErrorActionPreference='Stop';\
        if(Get-VpnConnection -Name $env:AVPN_NAME -EA SilentlyContinue){Remove-VpnConnection -Name $env:AVPN_NAME -Force};\
        Add-VpnConnection -Name $env:AVPN_NAME -ServerAddress $env:AVPN_HOST -TunnelType Sstp \
        -AuthenticationMethod MSChapv2 -EncryptionLevel Required -SplitTunneling:($env:AVPN_SPLIT -eq '1') -Force";
    let (code, text) = run(Command::new(system32("WindowsPowerShell\\v1.0\\powershell.exe"))
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("AVPN_NAME", ENTRY).env("AVPN_HOST", host).env("AVPN_SPLIT", if split { "1" } else { "0" }), 30).await?;
    if code == 0 { Ok(()) } else { Err(format!("Windows refused the VPN profile: {}", text.trim())) }
}

/// Set while rasdial runs. If it is still set at hang-up time the dial was
/// abandoned, and Windows may list the connection a moment later.
static DIALLING: AtomicBool = AtomicBool::new(false);

pub async fn connect(host: &str, split: bool) -> Result<(), String> {
    write_entry(host, split).await?;
    DIALLING.store(true, Ordering::SeqCst);
    // vpn/vpn is the public VPN Gate login, not a secret.
    let r = run(Command::new(system32("rasdial.exe")).args([ENTRY, "vpn", "vpn"]), 30).await;
    if r.is_ok() { DIALLING.store(false, Ordering::SeqCst); }
    match r {
        Ok((0, _)) if up().await => Ok(()),
        Ok((code, _)) => { disconnect().await; Err(format!("server refused the connection (error {code})")) }
        Err(e) => { disconnect().await; Err(e) }
    }
}

pub async fn disconnect() {
    let _ = tokio::task::spawn_blocking(hang_up).await;
}

/// Is our entry connected? Off the async threads: this is a call into a Windows service.
pub async fn up() -> bool { tokio::task::spawn_blocking(is_up).await.unwrap_or(false) }

/// Drops our entry in whatever state it is, and waits until Windows is done with it.
pub fn hang_up() {
    let abandoned = DIALLING.swap(false, Ordering::SeqCst);
    for round in 0..6 {
        let all = connections();
        // A normal hang-up ends when nothing is left; an abandoned dial is watched a little longer.
        if all.is_empty() && !(abandoned && round < 4) { return; }
        for h in all {
            // SAFETY: h came from RasEnumConnectionsW; a stale handle is an error code, not a fault.
            unsafe { RasHangUpW(h); }
            let t = Instant::now();
            while state(h).is_some() && t.elapsed() < Duration::from_secs(4) { std::thread::sleep(Duration::from_millis(50)); }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Hangs up and deletes our entry from the Windows VPN list.
pub fn remove() {
    use std::os::windows::process::CommandExt;
    hang_up();
    let _ = std::process::Command::new(system32("WindowsPowerShell\\v1.0\\powershell.exe"))
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "Remove-VpnConnection -Name $env:AVPN_NAME -Force -EA SilentlyContinue"])
        .env("AVPN_NAME", ENTRY).stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW).status();
}

pub fn is_up() -> bool { connections().into_iter().any(|h| state(h) == Some(RASCS_Connected)) }

/// None once Windows has released the connection.
fn state(h: HRASCONN) -> Option<i32> {
    let mut s = RASCONNSTATUSW { dwSize: std::mem::size_of::<RASCONNSTATUSW>() as u32, ..Default::default() };
    // SAFETY: dwSize matches the structure passed.
    (unsafe { RasGetConnectStatusW(h, &mut s) } == 0).then_some(s.rasconnstate)
}

/// Handles of our entry, including a dial still in progress.
fn connections() -> Vec<HRASCONN> {
    let size = std::mem::size_of::<RASCONNW>() as u32;
    let mut room = 16;
    loop {
        let mut list = vec![RASCONNW { dwSize: size, ..Default::default() }; room];
        let (mut bytes, mut n) = (size * room as u32, 0u32);
        // SAFETY: buffer length and dwSize match the allocation above.
        let rc = unsafe { RasEnumConnectionsW(list.as_mut_ptr(), &mut bytes, &mut n) };
        if rc == ERROR_BUFFER_TOO_SMALL && room < 1024 { room *= 4; continue; }
        if rc != 0 { return vec![]; }
        return list.iter().take(n as usize).filter(|c| {
            let name = c.szEntryName;
            let len = name.iter().position(|&x| x == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..len]) == ENTRY
        }).map(|c| c.hrasconn).collect();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_layout() { // sizes from ras.h on 64-bit; a wrong dwSize makes every call fail
        assert_eq!(std::mem::size_of::<super::RASCONNW>(), 1388);
    }
}
