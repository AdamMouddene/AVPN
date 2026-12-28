//! VPN Gate: public volunteer servers. We only ever use hosts under
//! opengw.net, whose TLS certificate Windows verifies during the SSTP handshake.
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path, sync::OnceLock, time::Duration};
use tokio::{net::TcpStream, task::JoinSet, time::{timeout, Instant}};

const LIST_URL: &str = "https://www.vpngate.net/en/";
const MAX_LIST_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Server { pub cc: String, pub country: String, pub host: String, pub mbps: f32 }

macro_rules! re {
    ($name:ident, $pat:literal) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| Regex::new($pat).expect("valid regex"))
        }
    };
}
re!(row_re, r"(?s)<tr>(.*?)</tr>");
re!(flag_re, r"flags/([A-Z]{2})\.png[^>]*>\s*<br>([^<]{2,40})<");
re!(sstp_re, r"(?s)SSTP Hostname.*?<span[^>]*>([^<]+)<");
re!(speed_re, r"([\d.,]+) Mbps");
re!(host_re, r"^[a-z0-9][a-z0-9-]{0,62}\.opengw\.net(:[0-9]{1,5})?$");

pub fn valid_host(h: &str) -> bool {
    host_re().is_match(h) && h.split_once(':').map_or(true, |(_, p)| p.parse::<u16>().map_or(false, |p| p > 0))
}

pub fn parse(html: &str) -> Vec<Server> {
    let mut seen = HashSet::new();
    row_re().captures_iter(html).filter_map(|c| {
        let row = c.get(1)?.as_str();
        let flag = flag_re().captures(row)?;
        let host = sstp_re().captures(row)?[1].trim().to_ascii_lowercase();
        if !valid_host(&host) || !seen.insert(host.clone()) { return None; }
        let mbps = speed_re().captures(row).and_then(|m| m[1].replace(',', "").parse().ok()).unwrap_or(0.0);
        Some(Server { cc: flag[1].into(), country: flag[2].trim().into(), host, mbps })
    }).collect()
}

async fn download() -> Result<Vec<Server>, String> {
    let client = reqwest::Client::builder().no_proxy().https_only(true).timeout(Duration::from_secs(20))
        .build().map_err(|e| e.to_string())?;
    let mut res = client.get(LIST_URL).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > MAX_LIST_BYTES { return Err("server list too large".into()); }
        body.extend_from_slice(&chunk);
    }
    let list = parse(&String::from_utf8_lossy(&body));
    if list.is_empty() { Err("server list was empty".into()) } else { Ok(list) }
}

/// Fresh list, falling back to the last good copy on disk.
pub async fn servers(cache: &Path) -> Result<Vec<Server>, String> {
    match download().await {
        Ok(list) => {
            if let Ok(j) = serde_json::to_vec(&list) { let _ = tokio::fs::write(cache, j).await; }
            Ok(list)
        }
        Err(e) => {
            let old: Vec<Server> = tokio::fs::read(cache).await.ok()
                .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let old: Vec<_> = old.into_iter().filter(|s| valid_host(&s.host) && s.cc.len() == 2 && s.cc.bytes().all(|b| b.is_ascii_uppercase())).collect();
            if old.is_empty() { Err(format!("Could not load the server list ({e})")) } else { Ok(old) }
        }
    }
}

/// Servers in `cc` that answer right now, best first. University-run
/// "public-vpn" machines win over home volunteers; then lowest latency.
pub async fn ranked(list: &[Server], cc: &str) -> Vec<Server> {
    let mut cand: Vec<Server> = list.iter().filter(|s| s.cc == cc).cloned().collect();
    cand.sort_by(|a, b| institutional(b).cmp(&institutional(a)).then(b.mbps.total_cmp(&a.mbps)));
    cand.truncate(16);
    let mut set = JoinSet::new();
    for s in cand {
        set.spawn(async move {
            let addr = if s.host.contains(':') { s.host.clone() } else { format!("{}:443", s.host) };
            let t = Instant::now();
            match timeout(Duration::from_secs(12), TcpStream::connect(addr)).await {
                Ok(Ok(_)) => Some((t.elapsed(), s)),
                _ => None,
            }
        });
    }
    let mut ok = Vec::new();
    // Normally over in 4 s. Slow name lookups can delay every server at once,
    // so while none has answered, keep waiting instead of giving up.
    let began = Instant::now();
    loop {
        let left = Duration::from_secs(if ok.is_empty() { 13 } else { 4 }).saturating_sub(began.elapsed());
        match timeout(left, set.join_next()).await {
            Ok(Some(Ok(Some(x)))) => ok.push(x),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    ok.sort_by(|a, b| institutional(&b.1).cmp(&institutional(&a.1)).then(a.0.cmp(&b.0)));
    ok.into_iter().map(|x| x.1).collect()
}

fn institutional(s: &Server) -> bool { s.host.starts_with("public-vpn-") }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hosts() {
        for h in ["public-vpn-90.opengw.net", "vpn1.opengw.net:1697"] { assert!(valid_host(h), "{h}"); }
        for h in ["evil.com", "a.opengw.net.evil.com", "a.opengw.net:0", "a.opengw.net:99999", "a';calc;'.opengw.net", "", "-a.opengw.net", "a.opengw.net\n"] {
            assert!(!valid_host(h), "{h}");
        }
    }
    #[test]
    fn rows() {
        let r = |h: &str| format!("<tr><td><img src='../images/flags/JP.png' width='32' height='32' /><br>Japan</td><b>1,292.76 Mbps</b>SSTP Hostname :<br /><b><span style='x' >{h}</span></tr>");
        let l = parse(&(r("a.opengw.net") + &r("a.opengw.net") + &r("evil.com")));
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].cc.as_str(), l[0].country.as_str(), l[0].mbps), ("JP", "Japan", 1292.76));
    }
}
