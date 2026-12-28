import test from 'node:test'; import assert from 'node:assert/strict';
import { parse, locations, ovpn, cached, identify } from './lib/gate.js';
const cert = '-----BEGIN CERTIFICATE-----\nQUJD\n-----END CERTIFICATE-----';
const good = `dev tun\r\nproto tcp\r\nremote 1.2.3.4 443\r\nup /bin/evil\r\nscript-security 2\r\n<ca>\r\n${cert}\r\n</ca>\r\n`, b = s => Buffer.from(s).toString('base64');
test('ovpn keeps only known fields', () => { const o = ovpn(b(good)); assert.match(o, /remote 1\.2\.3\.4 443/); assert.doesNotMatch(o, /evil|script-security/); assert.match(o, /verify-x509-name opengw\.net name/); });
test('ovpn rejects bad remotes', () => { for (const r of ['evil.com 443', '1.2.3.4 0', '1.2.3.4 70000', '999.1.1.1 1']) assert.throws(() => ovpn(b(good.replace('1.2.3.4 443', r)))); });
test('list parsing', () => {
  const row = (h, c) => [h, '1.2.3.4', 9, 1, 1, 'Japan', c, 1, 1, 1, 1, 'x', 'op', 'msg', b(good)].join(',');
  const l = parse('*x\r\n#h\r\n' + row('ab', 'JP') + '\r\n' + row('b<d', 'JP') + '\r\n' + row('public-vpn-1', 'JP') + '\r\n');
  assert.deepEqual(l.map(s => s.host), ['public-vpn-1.opengw.net', 'ab.opengw.net']);
  const L = locations(l); assert.equal(L[0].name, 'France'); assert.deepEqual([L.at(-1).via, L.at(-1).servers], ['openvpn', 2]);
});
test('long official names are kept and shortened', () => {
  const l = parse(['ab', '1.2.3.4', 9, 1, 1, 'United Kingdom of Great Britain and Northern Ireland', 'GB', 1, 1, 1, 1, 'x', 'op', 'msg', b(good)].join(','));
  assert.deepEqual([l.length, locations(l).at(-1).name], [1, 'United Kingdom']);
});
test('an exit is named only on a positive match', () => {
  const list = [{ host: 'public-vpn-90.opengw.net', ip: '219.100.37.55' }, { host: 'vpn123.opengw.net', ip: '81.2.3.4' }], tor = new Set(['185.1.1.1']);
  assert.equal(identify('219.100.37.238', list, tor), 'gate'); assert.equal(identify('81.2.3.4', list, tor), 'gate'); assert.equal(identify('185.1.1.1', list, tor), 'tor');
  assert.equal(identify('81.2.3.5', list, tor), null, 'neighbour of a home volunteer'); assert.equal(identify('219.100.3.7', list, tor), null);
  for (const x of [null, '', '2001:db8::1', 'x']) assert.equal(identify(x, list, tor), null); assert.equal(identify('185.1.1.1', null, null), null);
});
test('cache shares loads, survives failures and backs off', async () => {
  let now = 0, n = 0, fail = false; const get = cached(async () => { n++; if (fail) throw new Error('down'); return n; }, 100, 1e6, () => now);
  assert.deepEqual(await Promise.all([get(), get(), get()]), [1, 1, 1]); now = 200; fail = true;
  assert.equal(await get(), 1); assert.equal(await get(), 1); assert.equal(n, 2, 'no retry straight after a failure');
  now = 31e3; fail = false; assert.equal(await get(), 3); now = 2e6; fail = true; await assert.rejects(get(), /down/, 'too old to trust');
});
