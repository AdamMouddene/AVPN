//! Browser tunnel: a loopback HTTP proxy whose traffic leaves through Tor
//! exits in one chosen country. Host names go into the tunnel unresolved, so
//! DNS does not leak.
use arti_client::{config::TorClientConfigBuilder, DataStream, ErrorKind, HasKind, StreamPrefs, TorClient};
use std::{net::Ipv6Addr, path::Path, sync::{atomic::{AtomicU32, AtomicU64, Ordering}, Arc}, time::{Duration, Instant}};
use tokio::{io::{split, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::Semaphore, task::JoinHandle, time::{sleep, timeout}};
use tor_rtcompat::PreferredRuntime;

pub type Client = Arc<TorClient<PreferredRuntime>>;
const MAX_HEAD: usize = 32 * 1024;
const IDLE: Duration = Duration::from_secs(15 * 60);

pub struct Proxy { pub port: u16, task: JoinHandle<()>, fails: Arc<AtomicU32> }
impl Drop for Proxy { fn drop(&mut self) { self.task.abort(); } }
impl Proxy {
    pub fn alive(&self) -> bool { !self.task.is_finished() }
    /// Several sites in a row could not be reached: worth testing the route itself.
    pub fn suspect(&self) -> bool { self.fails.load(Ordering::Relaxed) >= 4 }
}

/// The client is kept even if it is not ready yet, so cancelling does not
/// throw away what was already downloaded.
pub async fn create(dir: &Path) -> Result<Client, String> {
    let cfg = TorClientConfigBuilder::from_directories(dir.join("tor-state"), dir.join("tor-cache")).build().map_err(|e| e.to_string())?;
    TorClient::builder().config(cfg).create_unbootstrapped_async().await.map_err(|e| format!("Tor could not start: {e}"))
}
pub async fn ready(c: &Client) -> Result<(), String> {
    timeout(Duration::from_secs(90), c.bootstrap()).await
        .map_err(|_| "The Tor network did not answer in time".to_string())?.map_err(|e| format!("Tor could not start: {e}"))
}

pub async fn start(client: Client, cc: &str) -> Result<Proxy, String> {
    let mut prefs = StreamPrefs::new();
    prefs.exit_country(cc.parse().map_err(|_| "bad country code".to_string())?);
    prefs.new_isolation_group(); // fresh circuits each time, so a retry does not reuse a dead route
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let slots = Arc::new(Semaphore::new(512));
    let fails = Arc::new(AtomicU32::new(0));
    let count = fails.clone();
    let task = tokio::spawn(async move {
        let mut conns = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
                r = listener.accept() => {
                    let Ok((sock, _)) = r else { sleep(Duration::from_millis(50)).await; continue };
                    let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                    let (client, prefs, count) = (client.clone(), prefs.clone(), count.clone());
                    conns.spawn(async move { let _slot = slot; let _ = serve(sock, client, prefs, &count).await; });
                }
            }
        }
    });
    Ok(Proxy { port, task, fails })
}

/// `body` is how many bytes of request body follow the head.
#[derive(Debug, PartialEq)]
struct Head { host: String, port: u16, connect: bool, forward: Vec<u8>, body: u64 }

fn split_host(a: &str, default: Option<u16>) -> Option<(String, u16)> {
    let (h, p, v6) = if let Some(r) = a.strip_prefix('[') {
        let (h, rest) = r.split_once(']')?;
        (h, match rest.strip_prefix(':') { Some(p) => p.parse().ok()?, None if rest.is_empty() => default?, _ => return None }, true)
    } else {
        match a.split_once(':') { Some((h, p)) => (h, p.parse().ok()?, false), None => (a, default?, false) }
    };
    let ok = if v6 { h.parse::<Ipv6Addr>().is_ok() } else { !h.is_empty() && h.len() <= 253 && h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) };
    (ok && p > 0).then(|| (h.to_string(), p))
}

const BAD: &str = "400 Bad Request";
/// Accepts only real proxy requests (CONNECT, or an absolute http:// URL).
/// A web page poking at 127.0.0.1 sends a relative path and is refused.
/// Anything two parsers could read differently is refused too.
fn parse_head(raw: &[u8]) -> Result<Head, &'static str> {
    let text = std::str::from_utf8(raw).ok().and_then(|t| t.strip_suffix("\r\n\r\n")).ok_or(BAD)?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next().ok_or(BAD)?.split(' ');
    let (Some(method), Some(target), Some(version), None) = (first.next(), first.next(), first.next(), first.next()) else { return Err(BAD) };
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1") || !token(method) || text.bytes().any(|b| b.is_ascii_control() && !b"\r\n\t".contains(&b)) { return Err(BAD); }
    let mut headers = Vec::new();
    for l in lines {
        let (name, value) = l.split_once(':').ok_or(BAD)?;
        if !token(name) || value.contains(['\r', '\n']) { return Err(BAD); }
        headers.push((name.to_ascii_lowercase(), l, value.trim()));
    }
    if method == "CONNECT" {
        let (host, port) = split_host(target, None).ok_or(BAD)?;
        return Ok(Head { host, port, connect: true, forward: vec![], body: 0 });
    }
    let rest = target.strip_prefix("http://").ok_or(BAD)?;
    if rest.contains(['\r', '\n', '\t']) { return Err(BAD); }
    let cut = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, port) = split_host(&rest[..cut], Some(80)).ok_or(BAD)?;
    let of = |n: &str| headers.iter().filter(|h| h.0 == n).map(|h| h.2).collect::<Vec<_>>();
    // Without a length we could not tell where this request ends and the next,
    // possibly for another site, begins.
    if !of("transfer-encoding").is_empty() { return Err("411 Length Required"); }
    let body = match of("content-length")[..] {
        [] => 0,
        [n] if n.bytes().all(|b| b.is_ascii_digit()) => n.parse().map_err(|_| BAD)?,
        _ => return Err(BAD),
    };
    let named: Vec<String> = of("connection").iter().flat_map(|v| v.split(',')).map(|t| t.trim().to_ascii_lowercase()).collect();
    let slash = if rest[cut..].starts_with('/') { "" } else { "/" };
    // Host is rewritten from the URL: the site we connect to is the site we name.
    let mut out = format!("{method} {slash}{} {version}\r\nHost: {}\r\n", &rest[cut..], &rest[..cut]);
    for (name, line, _) in &headers {
        let hop = matches!(name.as_str(), "host" | "connection" | "keep-alive" | "upgrade" | "te" | "trailer") || name.starts_with("proxy-");
        if !hop && (name == "content-length" || !named.contains(name)) { out.push_str(line); out.push_str("\r\n"); }
    }
    out.push_str("Connection: close\r\n\r\n");
    Ok(Head { host, port, connect: false, forward: out.into_bytes(), body })
}
fn token(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) }

async fn refuse(sock: &mut TcpStream, why: &str) -> std::io::Result<()> {
    sock.write_all(format!("HTTP/1.1 {why}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await
}

async fn dial(client: &Client, prefs: &StreamPrefs, head: &Head, fails: &AtomicU32) -> Option<DataStream> {
    for _ in 0..3 {
        match timeout(Duration::from_secs(30), client.connect_with_prefs((head.host.as_str(), head.port), prefs)).await {
            Ok(Ok(s)) => { fails.store(0, Ordering::Relaxed); return Some(s); }
            // The site's own answer, or a target Tor never allows: asking again changes nothing.
            Ok(Err(e)) if matches!(e.kind(), ErrorKind::RemoteHostNotFound | ErrorKind::RemoteConnectionRefused | ErrorKind::InvalidStreamTarget | ErrorKind::ForbiddenStreamTarget) => return None,
            r => if std::env::var_os("AVPN_LOG").is_some() { eprintln!("tor: {}:{} {}", head.host, head.port, match r { Ok(Err(e)) => format!("{:?}", e), _ => "timed out".into() }) },
        }
    }
    fails.fetch_add(1, Ordering::Relaxed);
    None
}

async fn serve(mut sock: TcpStream, client: Client, prefs: StreamPrefs, fails: &AtomicU32) -> std::io::Result<()> {
    let _ = sock.set_nodelay(true);
    let mut buf = Vec::with_capacity(2048);
    let end = timeout(Duration::from_secs(20), async {
        loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { return Ok(i + 4); }
            if buf.len() > MAX_HEAD || sock.read_buf(&mut buf).await? == 0 { return Err(std::io::ErrorKind::InvalidData.into()); }
        }
    }).await.unwrap_or_else(|_| Err(std::io::Error::from(std::io::ErrorKind::TimedOut)))?;
    let head = match parse_head(&buf[..end]) { Ok(h) => h, Err(why) => return refuse(&mut sock, why).await };
    let Some(mut tor) = dial(&client, &prefs, &head, fails).await else { return refuse(&mut sock, "502 Bad Gateway").await };
    if head.connect { sock.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?; } else { tor.write_all(&head.forward).await?; }
    relay(sock, tor, &buf[end..], (!head.connect).then_some(head.body), IDLE).await
}

/// Copies both ways until done, or until nothing has moved for `idle`.
/// With `limit`, only that many bytes go out: one connection carries one plain
/// request, so a second one can never reach the wrong site.
async fn relay(a: impl AsyncRead + AsyncWrite, b: impl AsyncRead + AsyncWrite, early: &[u8], limit: Option<u64>, idle: Duration) -> std::io::Result<()> {
    let ((ar, mut aw), (br, mut bw)) = (split(a), split(b));
    let max = limit.unwrap_or(u64::MAX);
    let early = &early[..(early.len() as u64).min(max) as usize];
    let (start, last) = (Instant::now(), AtomicU64::new(0));
    let out = async {
        bw.write_all(early).await?;
        bw.flush().await?;
        pump(ar.take(max - early.len() as u64), &mut bw, start, &last).await?;
        // A plain request is over when the answer is, not when it was sent.
        if limit.is_none() { bw.shutdown().await } else { std::future::pending().await }
    };
    let back = async { pump(br, &mut aw, start, &last).await?; aw.shutdown().await };
    let both = async {
        if limit.is_none() { return tokio::try_join!(out, back).map(|_| ()); }
        tokio::select! { r = out => r, r = back => r }
    };
    let quiet = async {
        loop {
            let since = start.elapsed().saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)));
            if since >= idle { return; }
            sleep(idle - since).await;
        }
    };
    tokio::select! { r = both => r, _ = quiet => Err(std::io::ErrorKind::TimedOut.into()) }
}
async fn pump(mut r: impl AsyncRead + Unpin, w: &mut (impl AsyncWrite + Unpin), start: Instant, last: &AtomicU64) -> std::io::Result<()> {
    let mut buf = vec![0; 16 * 1024];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 { return Ok(()); }
        w.write_all(&buf[..n]).await?;
        w.flush().await?; // Tor streams hold data back until flushed
        last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn forward(raw: &str) -> String { String::from_utf8(parse_head(raw.as_bytes()).unwrap().forward).unwrap() }
    #[test]
    fn heads() {
        let h = parse_head(b"CONNECT example.com:443 HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        assert_eq!((h.host.as_str(), h.port, h.connect), ("example.com", 443, true));
        assert_eq!(forward("GET http://a.es/x?y=1 HTTP/1.1\r\nHost: other.es\r\nProxy-Connection: keep-alive\r\nConnection: X-Hop\r\nX-Hop: 1\r\nA: b\r\n\r\n"),
            "GET /x?y=1 HTTP/1.1\r\nHost: a.es\r\nA: b\r\nConnection: close\r\n\r\n");
        assert_eq!(forward("GET http://a.es:81?q HTTP/1.1\r\n\r\n"), "GET /?q HTTP/1.1\r\nHost: a.es:81\r\nConnection: close\r\n\r\n");
        assert_eq!(parse_head(b"POST http://a.es/ HTTP/1.1\r\nContent-Length: 12\r\n\r\n").unwrap().body, 12);
        assert_eq!(parse_head(b"CONNECT [2606:4700::1]:443 HTTP/1.1\r\n\r\n").unwrap().host, "2606:4700::1");
        for bad in ["GET / HTTP/1.1\r\n\r\n", "CONNECT a.com HTTP/1.1\r\n\r\n", "CONNECT a.com:0 HTTP/1.1\r\n\r\n", "GET https://a.com/ HTTP/1.1\r\n\r\n", "CONNECT a b:443 HTTP/1.1\r\n\r\n", "x\r\n\r\n",
            "CONNECT a:b:443 HTTP/1.1\r\n\r\n", "CONNECT [::zz]:443 HTTP/1.1\r\n\r\n", "GET http://u@a.com/ HTTP/1.1\r\n\r\n", "GET http://a/ HTTP/1.1\r\n A: folded\r\n\r\n",
            "GET http://a/ HTTP/1.1\r\nA : b\r\n\r\n", "GET http://a/ HTTP/1.1\r\nA: b\nX: y\r\n\r\n", "GET http://a/ HTTP/1.1\r\nA: \0\r\n\r\n", "GET http://a/ HTTP/1.1\r\nnocolon\r\n\r\n", "GET http://a/\nX HTTP/1.1\r\n\r\n",
            "POST http://a/ HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n", "POST http://a/ HTTP/1.1\r\nContent-Length: +1\r\n\r\n", "POST http://a/ HTTP/1.1\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n"] {
            assert!(parse_head(bad.as_bytes()).is_err(), "{bad}");
        }
    }
    #[tokio::test]
    async fn plain_requests_do_not_mix() { // in-memory pipes, no sockets
        let ((mut app, a), (b, mut site)) = (tokio::io::duplex(1024), tokio::io::duplex(1024));
        let t = tokio::spawn(async move { relay(a, b, b"12", Some(5), Duration::from_secs(5)).await });
        app.write_all(b"345GET http://other/ HTTP/1.1\r\n").await.unwrap();
        let mut got = [0; 5];
        site.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"12345");
        assert!(timeout(Duration::from_millis(100), site.read(&mut got)).await.is_err(), "second request must stay out");
        site.write_all(b"answer").await.unwrap();
        drop(site);
        let mut back = String::new();
        app.read_to_string(&mut back).await.unwrap();
        assert_eq!(back, "answer");
        t.await.unwrap().unwrap();
    }
    #[tokio::test]
    async fn idle_connections_end() {
        let ((_app, a), (b, _site)) = (tokio::io::duplex(64), tokio::io::duplex(64));
        assert_eq!(relay(a, b, b"", None, Duration::from_millis(60)).await.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }
}
