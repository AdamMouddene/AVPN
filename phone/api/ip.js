import { servers, torExits, identify } from '../lib/gate.js';
const soon = p => Promise.race([p.catch(() => null), new Promise(r => setTimeout(r, 6000, null).unref?.())]);
// `via` is set only on a positive match. `checked` is false when a list was missing, so "no match" means nothing.
export default async function (req, res) {
  const ip = String(req.headers['x-real-ip'] || req.socket?.remoteAddress || '').replace(/^::ffff:/, '') || null, cc = req.headers['x-vercel-ip-country'];
  const [list, exits] = await Promise.all([soon(servers()), soon(torExits())]);
  res.setHeader('Cache-Control', 'no-store');
  res.status(200).json({ ip, cc: /^[A-Z]{2}$/.test(cc || '') ? cc : null, via: identify(ip, list, exits), checked: !!(list && exits) });
}
