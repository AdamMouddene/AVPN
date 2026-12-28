// VPN Gate directory, plus profiles for OpenVPN Connect on iPhone.
const HOST = /^[a-z0-9][a-z0-9-]{0,62}\.opengw\.net$/, IP = /^(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?!$)|$)){4}$/;
const BROWSER = { FR:'France',DE:'Germany',NL:'Netherlands',GB:'United Kingdom',CH:'Switzerland',SE:'Sweden',IT:'Italy',PL:'Poland',AT:'Austria' };
const MAX = 8 * 1024 * 1024, TTL = 5 * 60e3;

async function text(url) {
  const r = await fetch(url, { signal: AbortSignal.timeout(20000), redirect: 'error' });
  if (!r.ok) throw new Error('directory answered ' + r.status);
  const parts = []; let size = 0;
  for await (const c of r.body) { if ((size += c.length) > MAX) throw new Error('directory too large'); parts.push(c); }
  return Buffer.concat(parts).toString('utf8');
}
/** How lists are downloaded. The iPhone app swaps this for a native request. */
export const source = { text };
export function parse(csv) {
  return csv.split(/\r?\n/).filter(l => l && !/^[*#]/.test(l)).map(l => l.split(',')).filter(f => f.length >= 15)
    .map(f => ({ host: f[0].toLowerCase() + '.opengw.net', ip: f[1], score: +f[2] || 0, name: f[5], cc: f[6], ovpn: f.at(-1) }))
    .filter(s => HOST.test(s.host) && IP.test(s.ip) && /^[A-Z]{2}$/.test(s.cc) && /^[\p{L} .'()-]{2,90}$/u.test(s.name))
    .sort((a, b) => b.host.startsWith('public-vpn-') - a.host.startsWith('public-vpn-') || b.score - a.score);
}
/** One load at a time, shared by all callers. After a failure the last good value is used for up to `stale`, and the source is left alone for 30 s. */
export function cached(load, ttl, stale, now = Date.now) {
  let good = null, retry = 0, busy = null, error;
  return async () => {
    if (good && now() - good.at < ttl) return good.value;
    if (now() >= retry) await (busy ||= load().then(value => { good = { at: now(), value }; }, e => { error = e; retry = now() + 30e3; }).finally(() => { busy = null; }));
    if (good && now() - good.at < stale) return good.value;
    throw error || new Error('no data');
  };
}
export const servers = cached(async () => {
  const list = parse(await source.text('https://www.vpngate.net/api/iphone/')); if (!list.length) throw new Error('directory empty'); return list;
}, TTL, 24 * 3600e3);
export const torExits = cached(async () => {
  const s = new Set((await source.text('https://check.torproject.org/torbulkexitlist')).split(/\s+/).filter(x => IP.test(x)));
  if (s.size < 100) throw new Error('exit list incomplete'); return s;
}, 30 * 60e3, 6 * 3600e3);
/**
 * Which known VPN exit is this address? 'tor', 'gate', or null for "not a known one", which is not proof of no VPN.
 * University-run public-vpn servers leave from a neighbour of their listed address, so their whole /24 counts.
 * Home volunteers get an exact match only: their neighbours are ordinary people.
 */
export function identify(ip, list, exits) {
  if (!IP.test(ip || '')) return null;
  if (exits?.has(ip)) return 'tor';
  const net = a => a.slice(0, a.lastIndexOf('.') + 1);
  return list?.some(s => s.ip === ip || (s.host.startsWith('public-vpn-') && net(s.ip) === net(ip))) ? 'gate' : null;
}
const NAMES = new Intl.DisplayNames('en', { type: 'region', fallback: 'none' });
/** The directory uses long official names; people look for the short ones. */
const country = s => s.cc === 'KR' ? 'South Korea' : NAMES.of(s.cc) || s.name;
export function locations(list) {
  const out = Object.entries(BROWSER).map(([cc, name]) => ({ id: 'browser-' + cc, cc, name, mode: 'browser', via: 'orbot', servers: 0 })), by = new Map();
  for (const s of list) { const c = by.get(s.cc) || { id: 'device-' + s.cc, cc: s.cc, name: country(s), mode: 'device', via: 'openvpn', servers: 0 }; c.servers++; by.set(s.cc, c); }
  return out.concat([...by.values()].sort((a, b) => b.servers - a.servers));
}
/** Rebuilds the config from known-good fields; anything else in the source is dropped. */
export function ovpn(b64) {
  const t = new TextDecoder().decode(Uint8Array.from(atob(b64.trim()), c => c.charCodeAt(0))), one = re => t.match(re)?.[1];
  const proto = one(/^proto (tcp|udp)\s*$/m), [, ip, port] = t.match(/^remote (\S+) (\d{1,5})\s*$/m) || [];
  const pem = (tag, kind) => one(new RegExp(`<${tag}>\\s*(-----BEGIN ${kind}-----[A-Za-z0-9+/=\\s]+-----END ${kind}-----(?:\\s*-----BEGIN ${kind}-----[A-Za-z0-9+/=\\s]+-----END ${kind}-----)*)\\s*</${tag}>`));
  const ca = pem('ca', 'CERTIFICATE'), cert = pem('cert', 'CERTIFICATE'), key = pem('key', '(?:RSA )?PRIVATE KEY');
  if (!proto || !IP.test(ip || '') || !(+port > 0 && +port < 65536) || !ca) throw new Error('unusable config');
  return ['client', 'dev tun', `proto ${proto}`, `remote ${ip} ${port}`, 'cipher AES-128-CBC', 'data-ciphers AES-128-CBC', 'auth SHA1', 'resolv-retry infinite', 'nobind', 'persist-key', 'persist-tun', 'redirect-gateway def1', 'block-ipv6', 'auth-user-pass', 'remote-cert-tls server', 'verify-x509-name opengw.net name',
    `<ca>\n${ca}\n</ca>`, ...(cert && key ? [`<cert>\n${cert}\n</cert>`, `<key>\n${key}\n</key>`] : []), ''].join('\n');
}
