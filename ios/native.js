// Runs before app.js inside the iPhone app. It answers the /api/ requests the
// web version would send to a server, so the app needs no server at all.
import { source, servers, torExits, identify, locations, ovpn } from './gate.js';
const ask = m => window.webkit.messageHandlers.avpn.postMessage(m);
source.text = url => ask({ op: 'get', url });

const orNull = p => Promise.race([p.catch(() => null), new Promise(r => setTimeout(r, 8000, null))]);
async function trace() {
  // By address first: that one always answers over IPv4, which the VPN lists use.
  const t = await ask({ op: 'get', url: 'https://1.1.1.1/cdn-cgi/trace' }).catch(() => ask({ op: 'get', url: 'https://www.cloudflare.com/cdn-cgi/trace' }));
  return Object.fromEntries(t.split('\n').map(l => l.split('=')));
}
async function profile(cc) {
  for (const s of (await servers()).filter(s => s.cc === cc).slice(0, 5)) { try { return ovpn(s.ovpn); } catch {} }
  throw new Error('No server in this country right now.');
}
const api = {
  async servers() { return locations(await servers().catch(() => [])); },
  async ip() {
    const [t, list, exits] = await Promise.all([trace(), orNull(servers()), orNull(torExits())]);
    const tor = t.loc === 'T1'; // Cloudflare's own mark for a Tor exit
    return { ip: t.ip, cc: /^[A-Z]{2}$/.test(t.loc) ? t.loc : null, via: tor ? 'tor' : identify(t.ip, list, exits), checked: tor || !!(list && exits) };
  },
};
window.fetch = async path => {
  const f = api[String(path).replace('/api/', '')];
  if (!f) throw new TypeError('blocked');
  return new Response(JSON.stringify(await f()), { headers: { 'Content-Type': 'application/json' } });
};
document.addEventListener('click', async e => {
  const a = e.target.closest?.('a[href^="/api/profile"]'); if (!a) return;
  e.preventDefault();
  const cc = new URL(a.href).searchParams.get('cc'), label = a.textContent;
  a.textContent = 'Getting the server…';
  try { await ask({ op: 'share', name: `AVPN-${cc}.ovpn`, text: await profile(cc) }); a.textContent = label; }
  catch { a.textContent = 'No server is answering. Try again'; }
}, true);
