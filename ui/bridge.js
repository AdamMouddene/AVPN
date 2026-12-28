// Same interface, two hosts: the Windows app (Tauri) or the iPhone web app.
const T = window.__TAURI__;
const $ = id => document.getElementById(id);
if (T) {
  const w = T.window.getCurrentWindow();
  document.querySelector('.win').hidden = false; $('min').onclick = () => w.minimize(); $('close').onclick = () => w.close();
}
// Known up front, so France is usable before the server list arrives.
export const fixed = Object.entries({ FR: 'France', DE: 'Germany', NL: 'Netherlands', GB: 'United Kingdom', CH: 'Switzerland', SE: 'Sweden', IT: 'Italy', PL: 'Poland', AT: 'Austria' })
  .map(([cc, name]) => ({ id: 'browser-' + cc, cc, name, mode: 'browser', via: 'orbot', servers: 0 }));
const mac = T && navigator.platform.startsWith('Mac');
const desktop = T && {
  live: true,
  kinds: mac ? { browser: { title: 'Browser only', text: 'Covers browsers and apps that use the macOS web proxy. Other apps, and video calls inside the browser, can use your real address.', short: 'Browser only', on: 'Browser protected', scope: 'Other apps still use your real address' } } : { browser: { title: 'Browser only', text: 'Covers browsers and apps that use the Windows proxy. Other apps, and video calls inside the browser, can use your real address.', short: 'Browser only', on: 'Browser protected', scope: 'Other apps still use your real address' },
    device: { title: 'Whole device', text: 'Covers every app on this laptop. Your network may still see the names of sites you visit.', short: 'Whole device', on: 'Laptop protected', scope: 'Every app is covered' } },
  locations: () => T.core.invoke('locations'), connect: l => T.core.invoke('connect', { id: l.id }), disconnect: () => T.core.invoke('disconnect'),
  status: () => T.core.invoke('status'), onProgress: f => T.event.listen('progress', e => f(e.payload)),
};

const ready = () => { try { return [].concat(JSON.parse(localStorage.ready || '[]')); } catch { return []; } };
const get = async p => { const r = await fetch(p, { cache: 'no-store' }); if (!r.ok) throw new Error('The server list is not answering. Try again in a moment.'); return r.json(); };
const el = (t, x, c) => { const e = document.createElement(t); if (x) e.textContent = x; if (c) e.className = c; return e; };
const APP = { orbot: ['Orbot', 'https://apps.apple.com/app/orbot/id1609461599'], openvpn: ['OpenVPN Connect', 'https://apps.apple.com/app/openvpn-connect/id590379981'] };
// Inside the iPhone app, Shortcuts can come straight back to us.
const shortcut = on => { const name = encodeURIComponent(on ? 'AVPN On' : 'AVPN Off'); location.href = window.webkit?.messageHandlers?.avpn ? `shortcuts://x-callback-url/run-shortcut?name=${name}&x-success=avpn-app://&x-cancel=avpn-app://&x-error=avpn-app://` : 'shortcuts://run-shortcut?name=' + name; };
let home = localStorage.home || '';

function guide(l) {
  const steps = {
    orbot: [['Install Orbot', 'Free, from the Tor Project. It is the VPN that reaches ' + l.name + '.'], ['Set the exit country', `In Orbot open Settings and enter ${l.cc} as the exit country.`], ['Start it once', 'Tap Start and allow the VPN configuration.']],
    openvpn: [['Install OpenVPN Connect', 'Free, no account needed.'], ['Add the location', 'Tap the Add button below, then open the file with OpenVPN Connect.'], ['Connect once', 'Allow the VPN configuration. Username and password are both vpn.']],
  }[l.via].concat(l.via === 'orbot' ? [] : [['Make the on and off buttons', 'In Shortcuts create "AVPN On" and "AVPN Off", each with one Set VPN action pointing to this VPN.']]);
  return new Promise(done => {
    const d = $('setup'), b = $('sbody'); b.replaceChildren();
    const h = el('h2', 'Set up ' + l.name); h.id = 'stitle'; const ol = el('ol');
    for (const [t, p] of steps) { const li = el('li'); li.append(el('b', t), el('p', p)); ol.append(li); }
    const link = (t, href, main) => { const a = el('a', t, 'btn' + (main ? ' main' : '')); a.href = href; return a; };
    b.append(h, ol);
    if (APP[l.via]) b.append(link('Get ' + APP[l.via][0], APP[l.via][1], l.via === 'orbot'));
    if (l.via !== 'orbot') b.append(link('Add ' + l.name, `/api/profile?cc=${l.cc}`, true));
    b.append(l.via === 'orbot' ? link('Open Orbot settings', 'https://orbot.app/rc/show/settings') : link('Open Shortcuts', 'shortcuts://create-shortcut'));
    const ok = el('button', 'I have done this', 'btn'), no = el('button', 'Not now', 'btn');
    ok.onclick = () => { localStorage.ready = JSON.stringify([...new Set([...ready(), l.id])]); d.close('ok'); }; no.onclick = () => d.close('');
    b.append(ok, no); d.returnValue = ''; d.onclose = () => done(d.returnValue === 'ok'); d.showModal();
  });
}
// A changed address proves nothing: moving from Wi-Fi to mobile data does that too.
// "on" needs the server to recognise the exit; if it cannot tell, neither do we.
async function seen() {
  const me = await get('/api/ip'), wanted = localStorage.wanted || '', moved = !!home && me.ip !== home;
  if (me.via) {
    const cc = wanted.split('-')[1];
    return { state: 'on', session: { ip: me.ip, mode: me.via === 'tor' ? 'browser' : 'device',
      warning: cc && me.cc && cc !== me.cc ? `Sites see an address in ${me.cc}, not ${cc}.${me.via === 'tor' ? ' Set the exit country in Orbot.' : ''}` : null } };
  }
  if (!home && me.checked && !wanted) home = localStorage.home = me.ip || '';
  return moved || (home ? !me.ip : !me.checked) ? { state: 'unsure', session: { ip: me.ip, wanted: !!wanted } } : { state: 'off', session: null };
}
const phone = {
  live: false,
  kinds: { browser: { title: 'Through Orbot', text: 'Covers every app, using the free Orbot app', short: 'Through Orbot', on: 'iPhone protected', scope: 'Every app is covered' }, device: { title: 'Direct', text: 'Covers every app on this iPhone', short: 'All apps', on: 'iPhone protected', scope: 'Every app is covered' } },
  locations: () => get('/api/servers'),
  async connect(l) {
    if (!l.via) l = (await this.locations()).find(x => x.id === l.id); // chosen before the list arrived
    if (!l) throw new Error('This location is offline. Choose another one.');
    if (!ready().includes(l.id) && !(await guide(l))) return null;
    const me = await get('/api/ip'); if (!me.via) home = localStorage.home = me.ip || '';
    localStorage.via = l.via; localStorage.wanted = l.id;
    if (l.via === 'orbot') location.href = 'https://orbot.app/rc/start'; else shortcut(true);
    let s = null, unsure = 0;
    for (let i = 0; i < 20 && unsure < 6; i++) {
      await new Promise(r => setTimeout(r, 2000)); s = await seen().catch(() => null);
      if (s?.state === 'on') return s.session; unsure = s?.state === 'unsure' ? unsure + 1 : 0;
    }
    if (s?.state === 'unsure') return { ...s.session, unsure: true };
    localStorage.wanted = '';
    throw new Error(l.via === 'orbot' ? 'The VPN did not turn on. Open Orbot and tap Start.' : 'The VPN did not turn on. Open Shortcuts and check that "AVPN On" points to the right VPN.');
  },
  async disconnect() { // Orbot has no remote stop, by design: open it so the person can tap Stop.
    localStorage.wanted = ''; if (localStorage.via === 'orbot') location.href = 'https://orbot.app/rc/show'; else shortcut(false); await new Promise(r => setTimeout(r, 4000)); },
  status: seen, onProgress() {},
};
export const bridge = desktop || phone;
