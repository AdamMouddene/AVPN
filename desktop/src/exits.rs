//! Which Tor exits are really in which country.
//!
//! The list compiled into the Tor library is out of date: it put German and
//! Dutch addresses in Spain. We replace it with the Tor Project's live
//! directory, and keep an exit only if a second database agrees. An exit we
//! cannot confirm is simply never used.
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashMap}, net::Ipv4Addr, path::Path, time::{Duration, SystemTime}};
use tor_geoip::GeoipDb;

const DIRECTORY: &str = "https://onionoo.torproject.org/details?running=true&flag=Exit&fields=or_addresses,exit_addresses,country,exit_probability,as";
const SECOND: &str = "https://api.country.is/";
/// Asked one address at a time, so only for countries where providers often
/// register addresses that sit elsewhere.
const THIRD: &str = "https://ipinfo.io/";
const DISPUTED: &[&str] = &["GB", "IT"];
/// (network, country) pairs that databases disagree about: this host's "Swiss" range is placed in Luxembourg by some.
const DOUBTFUL: &[(&str, &str)] = &[("AS53667", "CH")];
const PER_COUNTRY: usize = 60;
const FRESH: Duration = Duration::from_secs(6 * 3600);
const USABLE: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct Directory { relays: Vec<Relay> }
#[derive(Deserialize, Clone)]
struct Relay {
    #[serde(default)] or_addresses: Vec<String>,
    #[serde(default)] exit_addresses: Vec<String>,
    #[serde(default)] country: String,
    #[serde(default)] exit_probability: f64,
    #[serde(default, rename = "as")] network: String,
}
#[derive(Serialize, Deserialize)]
struct Answer { ip: String, #[serde(default)] country: Option<String> }

/// Address the relay is listed under -> country.
pub type Exits = BTreeMap<Ipv4Addr, String>;

impl Relay {
    fn listed(&self) -> Option<Ipv4Addr> { self.or_addresses.iter().find_map(|a| a.rsplit_once(':')?.0.parse().ok()) }
    /// Addresses websites see. They can differ from the listed one.
    fn seen(&self) -> Vec<String> {
        if self.exit_addresses.is_empty() { self.listed().map(|a| a.to_string()).into_iter().collect() } else { self.exit_addresses.clone() }
    }
}

/// The largest exits of each wanted country, according to the directory.
fn candidates(mut relays: Vec<Relay>, wanted: &[&str]) -> Vec<Relay> {
    relays.sort_by(|a, b| b.exit_probability.total_cmp(&a.exit_probability));
    let mut n: HashMap<String, usize> = HashMap::new();
    relays.into_iter().filter_map(|mut r| {
        r.country = r.country.to_ascii_uppercase();
        if !wanted.contains(&r.country.as_str()) || r.listed().is_none() || DOUBTFUL.contains(&(r.network.as_str(), r.country.as_str())) { return None; }
        let k = n.entry(r.country.clone()).or_default();
        *k += 1;
        (*k <= PER_COUNTRY).then_some(r)
    }).collect()
}

/// Drops what the third database places elsewhere. No answer is not a no.
fn without_disputed(relays: Vec<Relay>, third: &HashMap<String, String>) -> Vec<Relay> {
    relays.into_iter().filter(|r| r.seen().iter().all(|ip| third.get(ip).is_none_or(|c| *c == r.country))).collect()
}

fn confirmed(relays: &[Relay], second: &HashMap<String, String>) -> Exits {
    relays.iter().filter(|r| r.seen().iter().all(|ip| second.get(ip) == Some(&r.country)))
        .filter_map(|r| Some((r.listed()?, r.country.clone()))).collect()
}

async fn body(mut res: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(c) = res.chunk().await.map_err(|e| e.to_string())? {
        if out.len() + c.len() > MAX_BYTES { return Err("answer too large".into()); }
        out.extend_from_slice(&c);
    }
    Ok(out)
}

async fn download(wanted: &[&str]) -> Result<Exits, String> {
    let http = reqwest::Client::builder().no_proxy().https_only(true).timeout(Duration::from_secs(25)).build().map_err(|e| e.to_string())?;
    let ok = |r: reqwest::Result<reqwest::Response>| r.and_then(|r| r.error_for_status()).map_err(|e| e.to_string());
    let dir: Directory = serde_json::from_slice(&body(ok(http.get(DIRECTORY).send().await)?).await?).map_err(|e| e.to_string())?;
    let relays = candidates(dir.relays, wanted);
    let mut ips: Vec<String> = relays.iter().flat_map(Relay::seen).collect();
    ips.sort(); ips.dedup();
    let mut second = HashMap::new();
    for part in ips.chunks(100) {
        let req = http.post(SECOND).header("Content-Type", "application/json").body(serde_json::to_vec(part).map_err(|e| e.to_string())?);
        let got: Vec<Answer> = serde_json::from_slice(&body(ok(req.send().await)?).await?).map_err(|e| e.to_string())?;
        second.extend(got.into_iter().filter_map(|a| Some((a.ip, a.country?))));
    }
    let mut asks = tokio::task::JoinSet::new();
    for ip in relays.iter().filter(|r| DISPUTED.contains(&r.country.as_str())).flat_map(Relay::seen) {
        let http = http.clone();
        asks.spawn(async move {
            let res = http.get(format!("{THIRD}{ip}/json")).timeout(Duration::from_secs(8)).send().await.ok()?.error_for_status().ok()?;
            let a: Answer = serde_json::from_slice(&body(res).await.ok()?).ok()?;
            Some((ip, a.country?))
        });
    }
    let mut third = HashMap::new();
    while let Some(a) = asks.join_next().await { third.extend(a.ok().flatten()); }
    let list = confirmed(&without_disputed(relays, &third), &second);
    if list.is_empty() { Err("no exit could be confirmed".into()) } else { Ok(list) }
}

/// Confirmed exits: recent copy on disk, else a new download, else an older copy.
pub async fn load(cache: &Path, wanted: &[&str]) -> Result<Exits, String> {
    let age = tokio::fs::metadata(cache).await.and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    let old: Option<Exits> = tokio::fs::read(cache).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|l: &Exits| !l.is_empty());
    if let (Some(l), Some(a)) = (&old, age) { if a < FRESH { return Ok(l.clone()); } }
    match download(wanted).await {
        Ok(l) => { if let Ok(j) = serde_json::to_vec(&l) { let _ = tokio::fs::write(cache, j).await; } Ok(l) }
        Err(e) => old.filter(|_| age.is_some_and(|a| a < USABLE)).ok_or(format!("Could not confirm where the exits are ({e})")),
    }
}

/// Makes the Tor library use only these exits. Call before starting Tor.
pub fn install(list: &Exits) -> Result<(), String> {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.load(std::sync::atomic::Ordering::SeqCst) { return Ok(()); } // Tor failed to start after an earlier install
    let v4: String = list.iter().map(|(ip, cc)| format!("{0},{0},{cc}\n", u32::from(*ip))).collect();
    let db = GeoipDb::new_from_legacy_format(&v4, "", false).map_err(|e| e.to_string())?;
    if GeoipDb::replace_embedded(db) { DONE.store(true, std::sync::atomic::Ordering::SeqCst); Ok(()) } else { Err("exit list was loaded too late".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(ip: &str, exit: &[&str], cc: &str, p: f64) -> Relay {
        Relay { or_addresses: vec!["[2001:db8::1]:443".into(), format!("{ip}:443")], exit_addresses: exit.iter().map(|s| s.to_string()).collect(), country: cc.into(), exit_probability: p, network: String::new() }
    }
    #[test]
    fn needs_two_sources() {
        let l = candidates(vec![r("1.1.1.1", &[], "es", 0.1), r("1.1.1.2", &["9.9.9.9"], "es", 0.2), r("1.1.1.3", &[], "es", 0.3), r("1.1.1.4", &[], "vg", 0.4)], &["ES"]);
        assert_eq!(l.len(), 3);
        // .2 leaves through an address elsewhere; .3 is unknown to the second source.
        let second = [("1.1.1.1", "ES"), ("1.1.1.2", "ES"), ("9.9.9.9", "DE")].map(|(a, b)| (a.to_string(), b.to_string())).into();
        let ok = confirmed(&l, &second);
        assert_eq!(ok.into_iter().collect::<Vec<_>>(), [("1.1.1.1".parse().unwrap(), "ES".to_string())]);
    }
    #[test]
    fn disputed_exits_are_left_out() {
        let swiss = |n: &str, ip: &str| Relay { network: n.into(), ..r(ip, &[], "ch", 0.1) };
        let l = candidates(vec![swiss("AS53667", "1.0.0.1"), swiss("AS1", "1.0.0.2"), r("2.0.0.1", &[], "gb", 0.1), r("2.0.0.2", &[], "gb", 0.1), r("2.0.0.3", &[], "gb", 0.1)], &["CH", "GB"]);
        let third = [("2.0.0.1", "GB"), ("2.0.0.2", "DE")].map(|(a, b)| (a.to_string(), b.to_string())).into();
        let mut left: Vec<_> = without_disputed(l, &third).iter().map(|r| r.listed().unwrap().to_string()).collect();
        left.sort();
        assert_eq!(left, ["1.0.0.2", "2.0.0.1", "2.0.0.3"]);
    }
    #[test]
    fn replaces_builtin_list() {
        install(&[("194.53.137.42".parse().unwrap(), "ES".to_string())].into()).unwrap();
        let db = GeoipDb::new_embedded();
        let cc = |ip: &str| db.lookup_country_code(ip.parse().unwrap()).map(|c| c.get().to_string());
        assert_eq!(cc("194.53.137.42").as_deref(), Some("ES"));
        assert_eq!(cc("85.155.15.220"), None);
        let both = db.lookup_country_code_multi(["194.53.137.42".parse().unwrap(), "2001:db8::1".parse().unwrap()]);
        assert_eq!(both.map(|c| c.get().to_string()).as_deref(), Some("ES"));
    }
}
