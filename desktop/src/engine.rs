//! State machine. Rules it keeps:
//! - "on" is only reported after a request through the tunnel proved the exit;
//! - every connect or disconnect takes a new ticket, which abandons older work;
//! - a lost browser route stays closed (no internet) rather than going direct,
//!   until it is rebuilt, given up on, or turned off.
use crate::{exits, gate, proxy, ras, tor};
use serde::Serialize;
use std::{collections::BTreeMap, net::{IpAddr, Ipv4Addr, UdpSocket}, path::PathBuf, sync::{atomic::{AtomicUsize, Ordering}, Mutex as StdMutex, MutexGuard, PoisonError}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use tokio::{sync::{watch, Mutex}, time::sleep};

/// Countries reachable through Tor exits. Spain is left
/// out on purpose: its only two genuine exits are permanently full (Dec 2026).
const BROWSER: &[(&str, &str)] = &[("FR", "France"), ("DE", "Germany"), ("NL", "Netherlands"),
    ("GB", "United Kingdom"), ("CH", "Switzerland"), ("SE", "Sweden"), ("IT", "Italy"), ("PL", "Poland"), ("AT", "Austria")];

#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode { Device, Browser }

#[derive(Clone, Serialize)]
pub struct Location { pub id: String, pub cc: String, pub name: String, pub mode: Mode, pub servers: usize }

#[derive(Clone, Serialize)]
pub struct Session { pub id: String, pub cc: String, pub mode: Mode, pub since: u64, pub ip: Option<String>, pub exit_cc: Option<String>, pub warning: Option<String>, /** Some traffic is known to bypass the tunnel. */ pub partial: bool }

#[derive(Clone, Serialize)]
pub struct Status { pub state: &'static str, pub session: Option<Session>, pub message: Option<String> }

/// How this laptop reached the internet before the tunnel.
#[derive(Clone, Copy, Default)]
struct Direct { public: Option<IpAddr>, v4: Option<IpAddr>, v6: Option<IpAddr> }

impl Direct {
    /// Traffic must leave from another local address, and be seen as another public one.
    fn replaced_by(&self, v4: Option<IpAddr>, public: IpAddr) -> bool { v4.is_some() && v4 != self.v4 && Some(public) != self.public }
    /// Still on the same IPv6 network as before means IPv6 is not going through the tunnel.
    fn leaks_v6(&self, now: Option<IpAddr>) -> bool {
        let net = |a| match a { Some(IpAddr::V6(a)) if a.segments()[0] & 0xe000 == 0x2000 => Some(a.octets()[..8].to_vec()), _ => None };
        net(now).is_some() && net(now) == net(self.v6)
    }
}

pub struct Engine {
    dir: PathBuf,
    /// Serialises connect/disconnect so two clicks cannot interleave.
    op: Mutex<()>,
    /// Operations running or queued; the status is "busy" while there are any.
    busy: AtomicUsize,
    /// Current ticket. Work holding an older one stops.
    ticket: watch::Sender<u64>,
    list: Mutex<(Option<Instant>, Vec<gate::Server>)>,
    client: Mutex<Option<tor::Client>>,
    proxy: StdMutex<Option<tor::Proxy>>,
    session: StdMutex<Option<Session>>,
    /// Session being rebuilt after a drop.
    recovering: StdMutex<Option<Session>>,
    /// Why protection ended without being asked to.
    lost: StdMutex<Option<String>>,
    direct: StdMutex<Direct>,
    pub split_for_tests: bool,
}

struct Busy<'a>(&'a AtomicUsize);
impl<'a> Busy<'a> { fn new(n: &'a AtomicUsize) -> Self { n.fetch_add(1, Ordering::SeqCst); Self(n) } }
impl Drop for Busy<'_> { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); } }

const OS: &str = if cfg!(windows) { "Windows" } else { "macOS" };

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// Cleanup has to work even after a panic elsewhere, so poisoning is ignored.
fn lk<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(PoisonError::into_inner) }

/// Local address Windows would use to reach the internet. Connecting a UDP
/// socket only consults the routing table; nothing is sent.
fn route(v6: bool) -> Option<IpAddr> {
    let (bind, to) = if v6 { ("[::]:0", "[2606:4700:4700::1111]:443") } else { ("0.0.0.0:0", "1.1.1.1:443") };
    let s = UdpSocket::bind(bind).ok()?;
    s.connect(to).ok()?;
    Some(s.local_addr().ok()?.ip())
}
fn online() -> bool { route(false).is_some() || route(true).is_some() }

/// What a website sees: the address, and its country if that is known.
#[derive(Clone, Debug, PartialEq)]
struct Exit { ip: IpAddr, cc: Option<String> }

/// Reads Cloudflare's trace (`ip=` and `loc=` lines) or country.is (`{"ip":..,"country":..}`).
fn parse_exit(body: &str) -> Option<Exit> {
    let json: Option<BTreeMap<String, String>> = serde_json::from_str(body).ok();
    let get = |line: &str, field: &str| match &json { Some(j) => j.get(field).cloned(), None => body.lines().find_map(|l| l.strip_prefix(line)).map(|v| v.trim().to_string()) };
    // Cloudflare may answer XX (unknown) or T1 (a Tor exit) here; neither is a country.
    let cc = get("loc=", "country").filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase()) && c != "XX");
    Some(Exit { ip: get("ip=", "ip")?.parse().ok()?, cc })
}

/// Asked through the tunnel, never of a local database: those are out of date
/// for exactly the addresses that matter. Without a proxy the request is kept
/// on IPv4: over IPv6 it could bypass the tunnel and report the wrong address.
async fn seen_from(proxy: Option<u16>, secs: u64) -> Option<Exit> {
    let b = reqwest::Client::builder().https_only(true).timeout(Duration::from_secs(secs));
    let c = match proxy { Some(p) => b.proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{p}")).ok()?), None => b.no_proxy().local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)) }.build().ok()?;
    let mut best = None;
    for url in ["https://www.cloudflare.com/cdn-cgi/trace", "https://api.country.is/"] {
        let Ok(r) = c.get(url).send().await else { continue };
        let Some(e) = r.text().await.ok().and_then(|t| parse_exit(&t)) else { continue };
        // Through Tor, use our two-source list: many services answer "Tor" instead of a country.
        let e = if proxy.is_some() && e.cc.is_none() { Exit { cc: tor_geoip::GeoipDb::new_embedded().lookup_country_code(e.ip).map(|c| c.get().to_string()), ..e } } else { e };
        if e.cc.is_some() { return Some(e); }
        best = Some(e);
    }
    best
}

impl Engine {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let e = Self { dir, op: Mutex::new(()), busy: AtomicUsize::new(0), ticket: watch::channel(0).0, list: Mutex::default(), client: Mutex::default(), proxy: StdMutex::default(),
            session: StdMutex::default(), recovering: StdMutex::default(), lost: StdMutex::default(), direct: StdMutex::default(), split_for_tests: false };
        let _ = proxy::restore(&e.backup());
        // Windows keeps a VPN up when its program crashes; nobody would be watching this one.
        ras::hang_up();
        e
    }
    fn backup(&self) -> PathBuf { backup_file(&self.dir) }

    pub async fn locations(&self) -> Vec<Location> {
        let mut out: Vec<Location> = BROWSER.iter().map(|(cc, name)| Location { id: format!("browser-{cc}"), cc: cc.to_string(), name: name.to_string(), mode: Mode::Browser, servers: 0 }).collect();
        if !cfg!(windows) { return out; } // the whole-device tunnel uses a Windows feature
        let mut by: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for s in self.servers().await.unwrap_or_default() { by.entry(s.cc).or_insert((s.country, 0)).1 += 1; }
        let mut dev: Vec<Location> = by.into_iter().map(|(cc, (name, n))| Location { id: format!("device-{cc}"), name: if cc == "KR" { "South Korea".into() } else { name }, cc, mode: Mode::Device, servers: n }).collect();
        dev.sort_by(|a, b| b.servers.cmp(&a.servers).then(a.name.cmp(&b.name)));
        out.append(&mut dev);
        out
    }

    /// Volunteer servers come and go, so the list is refreshed after half an hour.
    async fn servers(&self) -> Result<Vec<gate::Server>, String> {
        let mut l = self.list.lock().await;
        if l.0.map_or(true, |t| t.elapsed() > Duration::from_secs(1800)) {
            match gate::servers(&self.dir.join("servers.json")).await {
                Ok(new) => *l = (Some(Instant::now()), new),
                Err(e) if l.1.is_empty() => return Err(e),
                Err(_) => {}
            }
        }
        Ok(l.1.clone())
    }

    /// Takes over from whatever is running, automatic reconnection included.
    fn take_ticket(&self) -> u64 {
        let mut t = 0;
        self.ticket.send_modify(|v| { *v += 1; t = *v; });
        *lk(&self.recovering) = None;
        *lk(&self.lost) = None;
        t
    }
    fn current(&self, t: u64) -> bool { *self.ticket.borrow() == t }
    async fn superseded(&self, t: u64) { let _ = self.ticket.subscribe().wait_for(|v| *v != t).await; }

    pub async fn connect(&self, id: &str, progress: impl Fn(&str) + Sync) -> Result<Session, String> {
        let _busy = Busy::new(&self.busy);
        let t = self.take_ticket();
        self.attempt(id, t, false, &progress).await
    }

    /// `hold` keeps the browser proxy in place on failure, so browsers fail closed between retries.
    async fn attempt(&self, id: &str, t: u64, hold: bool, progress: &(impl Fn(&str) + Sync)) -> Result<Session, String> {
        let _g = self.op.lock().await;
        let r = tokio::select! {
            biased;
            _ = self.superseded(t) => Err("cancelled".into()),
            r = self.connect_inner(id, hold, progress) => r,
        };
        if r.is_err() { self.teardown(hold).await?; }
        r
    }

    async fn connect_inner(&self, id: &str, hold: bool, progress: &(impl Fn(&str) + Sync)) -> Result<Session, String> {
        let (mode, cc) = id.split_once('-').ok_or("unknown location")?;
        let to_browser = mode == "browser" && BROWSER.iter().any(|b| b.0 == cc);
        // Browser to browser: the old route stays until the new one is ready, so nothing goes direct meanwhile.
        let keep = hold || (to_browser && lk(&self.proxy).is_some());
        self.teardown(keep).await?;
        let (mode, exit) = match mode {
            "device" => {
                progress("Finding the fastest server");
                if !online() { return Err("This laptop is not connected to the internet.".into()); }
                let ranked = gate::ranked(&self.servers().await?, cc).await;
                if ranked.is_empty() { return Err("No server in this country is answering right now. Try another location.".into()); }
                let direct = Direct { public: seen_from(None, 8).await.map(|e| e.ip), v4: route(false), v6: route(true) };
                *lk(&self.direct) = direct;
                let mut last = String::new();
                let mut hit = None;
                for (i, s) in ranked.iter().take(4).enumerate() {
                    progress(if i == 0 { "Securing the tunnel" } else { "Trying another server" });
                    match ras::connect(&s.host, self.split_for_tests).await {
                        Ok(()) => {
                            progress("Checking the exit");
                            match seen_from(None, 12).await {
                                Some(e) if self.split_for_tests => { hit = Some(e); break }
                                Some(e) if direct.replaced_by(route(false), e.ip) => match &e.cc {
                                    Some(c) if c != cc => last = format!("the server is really in {c}"),
                                    _ => { hit = Some(e); break }
                                },
                                Some(_) => last = "traffic was not going through the tunnel".into(),
                                None => last = "no internet through this server".into(),
                            }
                            ras::disconnect().await;
                        }
                        Err(e) => last = e,
                    }
                }
                (Mode::Device, hit.ok_or(format!("Could not connect: {last}"))?)
            }
            "browser" if to_browser => {
                let client = {
                    let mut slot = self.client.lock().await;
                    if slot.is_none() {
                        progress("Checking where the exits are");
                        let wanted: Vec<&str> = BROWSER.iter().map(|b| b.0).collect();
                        exits::install(&exits::load(&self.dir.join("exits.json"), &wanted).await?)?;
                        *slot = Some(tor::create(&self.dir).await?);
                    }
                    slot.clone().ok_or("Tor unavailable")?
                };
                progress("Joining the Tor network");
                tor::ready(&client).await?;
                progress("Building a private route");
                let (mut found, mut wrong): (Option<(tor::Proxy, Exit)>, Option<String>) = (None, None);
                let began = Instant::now();
                for _ in 0..6 { // each start is a new isolated circuit, so usually another exit
                    if began.elapsed() > Duration::from_secs(45) { break; }
                    let p = tor::start(client.clone(), cc).await?;
                    let Some(e) = seen_from(Some(p.port), 40).await else { continue };
                    match &e.cc {
                        Some(c) if c == cc => { found = Some((p, e)); break }
                        Some(c) => { progress("Looking for another exit"); wrong = Some(c.clone()); }
                        None => found = Some((p, e)), // works, country unknown: keep looking for a confirmed one
                    }
                }
                let (p, exit) = found.ok_or_else(|| match wrong {
                    Some(c) => format!("The exits listed for this country are really elsewhere right now (last one: {c}). Try again, or choose another location."),
                    None => "No exit in this country is answering right now. Try again in a minute.".into(),
                })?;
                proxy::enable(p.port, &self.backup()).map_err(|e| format!("{OS} refused the proxy setting: {e}"))?;
                *lk(&self.proxy) = Some(p);
                (Mode::Browser, exit)
            }
            _ => return Err("unknown location".into()),
        };
        // No await from here on: a cancel can no longer split these steps.
        let mut s = Session { id: id.into(), cc: cc.into(), mode, since: now(), ip: None, exit_cc: None, warning: None, partial: false };
        self.describe(&mut s, exit);
        *lk(&self.session) = Some(s.clone());
        Ok(s)
    }

    /// Fills in what was seen at the exit, and anything the person should know about it.
    fn describe(&self, s: &mut Session, e: Exit) {
        let ip = Some(e.ip.to_string());
        s.exit_cc = e.cc.or_else(|| s.exit_cc.take().filter(|_| s.ip == ip)); // same address, same country
        s.ip = ip;
        s.partial = s.mode == Mode::Device && lk(&self.direct).leaks_v6(route(true));
        s.warning = if s.partial {
            Some("This network also uses IPv6, which the tunnel does not carry. Sites that use IPv6 can still see your real address.".into())
        } else {
            match &s.exit_cc {
                Some(c) if *c == s.cc => None,
                Some(c) => Some(format!("Sites now see an address in {c}, not {}. Turn AVPN off and on for another exit.", s.cc)),
                None => Some("Your address is hidden, but the country of this exit could not be confirmed.".into()),
            }
        };
    }

    /// Fails only if the Windows proxy could not be put back; our proxy then
    /// keeps running, because Windows still depends on it.
    async fn teardown(&self, keep_proxy: bool) -> Result<(), String> {
        *lk(&self.session) = None;
        ras::disconnect().await;
        if keep_proxy { return Ok(()); }
        proxy::restore(&self.backup()).map_err(|e| format!("Your {OS} proxy setting could not be restored ({e}). Turn AVPN on and off again."))?;
        *lk(&self.proxy) = None;
        Ok(())
    }

    pub async fn disconnect(&self) -> Result<(), String> {
        let _busy = Busy::new(&self.busy);
        self.take_ticket();
        let _g = self.op.lock().await;
        self.teardown(false).await
    }

    /// Last-moment cleanup when Windows or the person ends the process. Cannot wait for anything async.
    pub fn shutdown(&self) {
        self.take_ticket();
        let _ = proxy::restore(&self.backup());
        ras::hang_up();
    }

    /// Nothing on, starting or being rebuilt.
    pub fn idle(&self) -> bool { self.busy.load(Ordering::SeqCst) == 0 && lk(&self.session).is_none() && lk(&self.recovering).is_none() }

    pub async fn status(&self) -> Status {
        let dropped = |s: Session| {
            let m = match s.mode { Mode::Device => "Your real address is visible until it reconnects", Mode::Browser => "Browsing is paused until it reconnects" };
            Status { state: "dropped", session: Some(s), message: Some(m.into()) }
        };
        if let Some(s) = lk(&self.recovering).clone() { return dropped(s); }
        if self.busy.load(Ordering::SeqCst) > 0 { return Status { state: "busy", session: None, message: None }; }
        let s = lk(&self.session).clone();
        match s {
            Some(s) if !self.carrying(s.mode).await => dropped(s),
            Some(s) => Status { state: "on", session: Some(s), message: None },
            None => Status { state: "off", session: None, message: lk(&self.lost).clone() },
        }
    }

    /// Cheap local check that the tunnel exists and is the way out.
    async fn carrying(&self, mode: Mode) -> bool {
        match mode {
            Mode::Browser => lk(&self.proxy).as_ref().is_some_and(tor::Proxy::alive),
            Mode::Device => ras::up().await && (self.split_for_tests || { let r = route(false); r.is_some() && r != lk(&self.direct).v4 }),
        }
    }

    /// Runs for the life of the app: notices drops, dead routes and sleep, and reconnects.
    /// `changed` gets each new state, plus "lost" when reconnecting was given up.
    pub async fn watch(&self, changed: impl Fn(&str) + Sync) {
        {   // A crashed run may have left the tunnel up while the app shows "off".
            let _g = self.op.lock().await;
            if lk(&self.session).is_none() { ras::disconnect().await; }
        }
        let (mut seen, mut checked) = ("off", Instant::now());
        loop {
            sleep(Duration::from_secs(3)).await;
            let state = self.status().await.state;
            if state != seen { seen = state; checked = Instant::now(); changed(state); }
            let t = *self.ticket.borrow();
            let Some(s) = lk(&self.session).clone() else { continue };
            let due = checked.elapsed() > Duration::from_secs(60);
            if due { checked = Instant::now(); }
            if self.healthy(&s, t, due).await { continue; }
            seen = "dropped";
            changed(seen);
            if self.recover(s, t).await { changed("lost"); }
        }
    }

    /// Once a minute, or when sites stop answering, asks the outside world through the tunnel.
    async fn healthy(&self, s: &Session, t: u64, due: bool) -> bool {
        if !self.carrying(s.mode).await { return false; }
        let (port, suspect) = lk(&self.proxy).as_ref().map_or((None, false), |p| (Some(p.port), p.suspect()));
        if !due && !suspect { return true; }
        for pause in [0, 4, 8] {
            sleep(Duration::from_secs(pause)).await;
            let exit = seen_from(port, 20).await;
            if !self.current(t) { return true; }
            let Some(exit) = exit else { continue };
            if s.mode == Mode::Device && !self.split_for_tests && !lk(&self.direct).replaced_by(route(false), exit.ip) { return false; }
            // Tor changes exits by itself now and then; keep what is shown true.
            if let Some(s) = lk(&self.session).as_mut() { self.describe(s, exit); }
            return true;
        }
        false
    }

    /// Rebuilds the same location, with growing pauses. True if it gave up.
    async fn recover(&self, s: Session, t: u64) -> bool {
        {   // Only if nobody is changing things and this is still the session that dropped.
            let Ok(_g) = self.op.try_lock() else { return false };
            let mut r = lk(&self.recovering);
            let same = lk(&self.session).as_ref().is_some_and(|x| x.id == s.id && x.since == s.since);
            if !same || !self.current(t) { return false; }
            *r = Some(s.clone());
        }
        let tries = async {
            for pause in [0, 4, 12, 30, 60] {
                sleep(Duration::from_secs(pause)).await;
                // Asleep, or no Wi-Fi yet: that is not the server's fault, so it does not use up a try.
                while !online() { sleep(Duration::from_secs(3)).await; }
                if self.attempt(&s.id, t, s.mode == Mode::Browser, &|_: &str| {}).await.is_ok() { return true; }
            }
            false
        };
        // Whoever supersedes us cleans up what an unfinished try leaves behind.
        let ok = tokio::select! { biased; _ = self.superseded(t) => return false, r = tries => r };
        let mut gave_up = false;
        if !ok {
            let _g = self.op.lock().await;
            if self.current(t) {
                gave_up = true;
                let left = self.teardown(false).await.err();
                let mut lost = lk(&self.lost);
                if self.current(t) { *lost = Some(left.unwrap_or_else(|| "The connection was lost and could not be restored. Your real address is visible.".into())); }
            }
        }
        *lk(&self.recovering) = None;
        gave_up
    }
}

pub fn backup_file(dir: &std::path::Path) -> PathBuf { dir.join("proxy-backup.json") }

#[cfg(test)]
mod tests {
    use super::*;
    fn ip(s: &str) -> IpAddr { s.parse().unwrap() }
    #[test]
    fn exit_must_differ() {
        let d = Direct { public: Some(ip("81.0.0.1")), v4: Some(ip("192.168.1.5")), v6: None };
        assert!(d.replaced_by(Some(ip("10.211.1.9")), ip("219.100.37.238")));
        assert!(!d.replaced_by(Some(ip("10.211.1.9")), ip("81.0.0.1")), "same public address");
        assert!(!d.replaced_by(Some(ip("192.168.1.5")), ip("219.100.37.238")), "route did not move");
        assert!(!d.replaced_by(None, ip("219.100.37.238")));
    }
    #[test]
    fn ipv6_leak() {
        let d = Direct { v6: Some(ip("2a01:cb00:1:2::5")), ..Default::default() };
        assert!(d.leaks_v6(Some(ip("2a01:cb00:1:2::77"))), "temporary addresses rotate inside one network");
        assert!(!d.leaks_v6(None) && !d.leaks_v6(Some(ip("2001:db8::1"))) && !Direct::default().leaks_v6(Some(ip("2a01::1"))));
    }
    #[test]
    fn exit_answers() {
        let e = |a: &str, c: Option<&str>| Some(Exit { ip: ip(a), cc: c.map(Into::into) });
        assert_eq!(parse_exit("fl=1\nip=1.2.3.4\nts=2\nloc=ES\n"), e("1.2.3.4", Some("ES")));
        assert_eq!(parse_exit("ip=1.2.3.4\nloc=T1\n"), e("1.2.3.4", None), "Tor exit is not a country");
        assert_eq!(parse_exit("ip=1.2.3.4\nloc=XX\n"), e("1.2.3.4", None));
        assert_eq!(parse_exit(r#"{"ip":"85.155.15.220","country":"DE"}"#), e("85.155.15.220", Some("DE")));
        assert_eq!(parse_exit("ip=<script>"), None);
        assert_eq!(parse_exit("<html>login</html>"), None);
    }
}
