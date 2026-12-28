import { servers, ovpn } from '../lib/gate.js';
export default async function (req, res) {
  const q = new URLSearchParams(req.url.split('?')[1] || ''), cc = q.get('cc') || '';
  res.setHeader('Cache-Control', 'no-store');
  if (!/^[A-Z]{2}$/.test(cc)) return res.status(400).send('Unknown location');
  try {
    const list = (await servers()).filter(s => s.cc === cc);
    for (const s of list.slice(0, 5)) {
      try {
        const body = ovpn(s.ovpn);
        res.setHeader('Content-Type', 'application/x-openvpn-profile'); res.setHeader('Content-Disposition', `attachment; filename="AVPN-${cc}.ovpn"`); return res.status(200).send(body);
      } catch {}
    }
    res.status(404).send('No server in this country right now');
  } catch { res.status(503).send('The server list is not answering'); }
}
