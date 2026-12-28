import { globe } from './globe.js';
import { bridge, fixed } from './bridge.js';
const $ = id => document.getElementById(id), body = document.body;
const AT = { FR:[2.4,48.9],DE:[13.4,52.5],NL:[4.9,52.4],GB:[-.1,51.5],CH:[8.5,47.4],SE:[18,59.3],IT:[12.5,41.9],PL:[21,52.2],AT:[16.4,48.2],
  JP:[139.7,35.7],KR:[127,37.6],US:[-98,39],CA:[-79.4,43.7],TH:[100.5,13.8],RO:[26.1,44.4],VN:[105.8,21],BR:[-46.6,-23.5],IN:[77.2,28.6],ID:[106.8,-6.2],TW:[121.5,25],
  RU:[37.6,55.8],UA:[30.5,50.5],AU:[151.2,-33.9],MX:[-99.1,19.4],AR:[-58.4,-34.6],TR:[29,41],SG:[103.8,1.35],HK:[114.2,22.3],MA:[-7.6,33.6],PA:[-79.5,9],ZA:[28,-26.2],NO:[10.7,59.9],FI:[24.9,60.2],PT:[-9.1,38.7] };
const world = globe($('globe'));
// A browser location saved by an older version may be gone; that list is fixed, so we know at once.
if (!bridge.kinds[(localStorage.pick || 'browser').split('-')[0]] || /^browser-/.test(localStorage.pick) && !fixed.some(l => l.id === localStorage.pick)) localStorage.removeItem('pick');
let locs = fixed, loading = true, pick = /^(browser|device)-[A-Z]{2}$/.test(localStorage.pick) ? localStorage.pick : 'browser-FR', state = 'off', session = null, tick = 0, view = null, label = 'Connecting', message = null;

const KIND = bridge.kinds;
// The chosen location is always the one shown and the one connected to, even before the
// list arrives. Only load() below may replace it, with a notice, and that never connects by itself.
const named = id => { const [mode, cc] = id.split('-'); let name = cc; try { name = new Intl.DisplayNames('en', { type: 'region' }).of(cc); } catch {} return { id, cc, mode, name, servers: 0 }; };
const cur = () => locs.find(l => l.id === pick) || named(pick);
function flag(el, cc) {
  el.textContent = ''; el.style.backgroundImage = '';
  const src = `flags/${cc.toLowerCase()}.svg`, i = new Image();
  i.onload = () => { el.style.backgroundImage = `url(${src})`; }; i.onerror = () => { el.textContent = cc; }; i.src = src;
}
function list() {
  const q = $('q').value.trim().toLowerCase(), box = $('list'), seg = $('seg'), now = view || cur().mode; box.replaceChildren();
  if (!seg.children.length) for (const [mode, k] of Object.entries(KIND)) {
    const b = document.createElement('button'); b.textContent = k.title; b.dataset.mode = mode;
    b.onclick = () => { view = mode; $('q').value = ''; list(); $('list').scrollTop = 0; }; seg.append(b);
  }
  seg.hidden = seg.children.length < 2;
  for (const b of seg.children) b.setAttribute('aria-pressed', !q && b.dataset.mode === now);
  for (const [mode, k] of Object.entries(KIND)) {
    if (!q && mode !== now) continue;
    const some = locs.filter(l => l.mode === mode && l.name.toLowerCase().includes(q));
    if (!some.length) continue;
    const h = document.createElement('h2'), p = document.createElement('p'); h.textContent = k.title; p.textContent = k.text; p.className = 'hint'; q ? box.append(h, p) : box.append(p);
    for (const l of some) {
      const b = document.createElement('button'), f = document.createElement('span'), n = document.createElement('span'), s = document.createElement('small');
      b.className = 'loc'; b.dataset.id = l.id; b.setAttribute('aria-pressed', l.id === cur().id); f.className = 'flag'; flag(f, l.cc); n.textContent = l.name;
      s.textContent = l.servers ? `${l.servers} server${l.servers > 1 ? 's' : ''}` : ''; b.append(f, n, s);
      b.onclick = () => choose(l.id); box.append(b);
    }
  }
  if (!box.children.length) { const p = document.createElement('p'); p.className = 'empty'; p.textContent = q ? 'No location matches that search.' : loading ? '' : 'No locations here right now.'; box.append(p); }
  if (loading && !q) { const p = document.createElement('p'); p.className = 'empty'; p.textContent = 'Finding more locations'; box.append(p); }
}
const narrow = matchMedia('(max-width:760px)');
function sheet(open) {
  if (!narrow.matches) return;
  body.classList.toggle('sheet', open); document.querySelector('.hero').inert = open; $('where').setAttribute('aria-expanded', open);
  if (open) { view = null; list(); const c = document.querySelector('.loc[aria-pressed=true]'); c?.focus({ preventScroll: true }); c?.scrollIntoView({ block: 'nearest' }); } else $('where').focus();
}
narrow.onchange = () => { body.classList.remove('sheet'); document.querySelector('.hero').inert = false; };
function choose(id) {
  const changed = id !== pick; pick = localStorage.pick = id;
  for (const b of document.querySelectorAll('.loc')) b.setAttribute('aria-pressed', b.dataset.id === id);
  sheet(false); paint();
  if (bridge.live && changed && (state === 'on' || state === 'dropped' || (state === 'busy' && label !== 'Turning off'))) turnOn();
}
const clock = s => { const h = s / 3600 | 0, m = (s / 60 | 0) % 60, x = String(s % 60).padStart(2, '0'); return h ? `${h}:${String(m).padStart(2, '0')}:${x}` : `${m}:${x}`; };
// On, being restored, or possibly on: the button then means "turn off".
const engaged = () => state === 'on' || state === 'dropped' || (state === 'unsure' && !!session?.wanted);
function note(text) { if ($('note').textContent !== (text || '')) $('note').textContent = text || ''; }
function paint(msg) {
  const l = cur(); body.dataset.state = state;
  if (l) { flag($('wflag'), l.cc); $('wname').textContent = l.name; $('wmode').textContent = KIND[l.mode].short; world.face(AT[l.cc] || [0, 20]); }
  world.tint({ on: '#5ff0c0', busy: '#ffd479', dropped: '#ff9a8f' }[state] || '#7cc4ff');
  $('title').textContent = { off: 'Not protected', busy: label, on: session?.partial ? 'Partly protected' : KIND[session?.mode || l.mode].on, dropped: 'Reconnecting', unsure: 'Not verified' }[state];
  $('power').setAttribute('aria-pressed', state === 'on');
  $('power').setAttribute('aria-label', state === 'busy' ? 'Cancel' : engaged() ? 'Turn VPN off' : 'Turn VPN on');
  if (msg) $('sub').textContent = msg; else sub();
}
function sub() {
  if (state === 'on') $('sub').textContent = (session?.partial ? 'IPv6 traffic is not covered' : KIND[session?.mode || cur().mode].scope) + '\n' + [session?.ip, session?.since && clock(Math.max(0, Math.floor(Date.now() / 1000) - session.since))].filter(Boolean).join('  ·  ');
  else if (state === 'off') $('sub').textContent = 'Your real address is visible';
  else if (state === 'dropped') $('sub').textContent = message || 'Your real address may be visible until it reconnects';
  else if (state === 'unsure') $('sub').textContent = 'Your address changed, but this app cannot confirm that a VPN is on';
}
async function turnOn() {
  const me = ++tick; label = 'Connecting'; state = 'busy'; note(); paint('Starting');
  try { const s = await bridge.connect(cur()); if (me !== tick) return; session = s; state = s ? s.unsure ? 'unsure' : 'on' : 'off'; note(s?.warning); }
  catch (e) { if (me !== tick) return; state = 'off'; session = null; if (String(e) !== 'cancelled') note(String(e?.message || e)); }
  paint();
}
async function turnOff() {
  const me = ++tick; label = 'Turning off'; state = 'busy'; note(); paint(' ');
  let failed = ''; try { await bridge.disconnect(); } catch (e) { failed = String(e?.message || e); }
  if (me !== tick) return; state = 'off'; session = null; paint(); note(failed); poll();
}
$('power').onclick = () => state === 'busy' || engaged() ? turnOff() : turnOn();
$('where').onclick = () => sheet(true);
$('scrim').onclick = () => sheet(false);
addEventListener('keydown', e => { if (e.key === 'Escape' && body.classList.contains('sheet')) sheet(false); });
$('q').oninput = list;
bridge.onProgress(m => { if (state === 'busy') $('sub').textContent = m; });
async function poll() {
  if (state === 'busy') return;
  const me = tick;
  try {
    const s = await bridge.status(); if (me !== tick || state === 'busy' || s.state === 'busy') return;
    const was = state, before = session; session = s.session; state = s.state; message = s.message;
    // Show what is really connected, for example after the window was reloaded.
    if (session?.id && session.id !== pick) { pick = session.id; list(); paint(); }
    if (was !== state) { paint(); note(state === 'off' ? message : session?.warning); }
    else if (before?.partial !== session?.partial) { paint(); note(session?.warning); }
    else { sub(); if (before?.warning !== session?.warning) note(session?.warning); }
  } catch {}
}
setInterval(() => bridge.live || !document.hidden ? poll() : 0, bridge.live ? 2000 : 15000);
setInterval(() => state === 'on' && sub(), 1000);
document.addEventListener('visibilitychange', () => document.hidden || poll());
list(); paint();
// The directory uses long official names; people look for the short ones.
const NAMES = new Intl.DisplayNames('en', { type: 'region', fallback: 'none' });
async function load() {
  try { locs = (await bridge.locations()).map(l => ({ ...l, name: l.cc === 'KR' ? 'South Korea' : NAMES.of(l.cc) || l.name })); } catch { loading = false; list(); note('Could not load locations. Check your internet connection.'); return setTimeout(load, 30000); }
  loading = false; list(); paint(); await poll();
  const old = named(pick), same = locs.filter(x => x.mode === old.mode), idle = state !== 'busy' && !engaged();
  if (KIND.device && !locs.some(x => x.mode === 'device')) { // the directory did not answer: keep the choice, never trade it for less coverage
    if (idle && old.mode === 'device') note(`${KIND.device.title} locations could not be loaded yet.`);
    return setTimeout(load, 30000);
  }
  if (same.some(x => x.id === pick) || !same.length || !idle) return;
  // Gone from the list: offer the same coverage elsewhere, say so, and wait for the power button.
  pick = same[0].id; list(); paint(); note(`${old.name} is offline. ${same[0].name} is selected instead (${KIND[old.mode].short}).`);
}
load();
