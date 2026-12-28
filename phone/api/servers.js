import { servers, locations } from '../lib/gate.js';
export default async function (req, res) {
  let list = []; try { list = await servers(); } catch {} // Orbot locations still work without the directory
  // A list without the direct servers must not be kept by the CDN.
  res.setHeader('Cache-Control', list.length ? 'public, max-age=60, s-maxage=300' : 'no-store'); res.status(200).json(locations(list));
}
