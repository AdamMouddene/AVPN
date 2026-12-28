// Local preview only (loopback). Hosting uses the same api/ files.
import http from 'node:http'; import { readFile } from 'node:fs/promises'; import path from 'node:path'; import { fileURLToPath } from 'node:url';
const root = fileURLToPath(new URL('public/', import.meta.url)), T = { '.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml','.png':'image/png','.webmanifest':'application/manifest+json' };
http.createServer(async (q, r) => {
  r.status = c => (r.statusCode = c, r); r.json = o => { r.setHeader('Content-Type', 'application/json'); r.end(JSON.stringify(o)); }; r.send = s => r.end(s);
  try { // a malformed URL is a 404, not a crash
    const p = decodeURIComponent(q.url.split('?')[0]), a = p.match(/^\/api\/(servers|ip|profile)$/);
    if (a) return await (await import(`./api/${a[1]}.js`)).default(q, r);
    const f = path.join(root, p === '/' ? 'index.html' : p); if (!f.startsWith(root)) throw 0;
    const b = await readFile(f); r.setHeader('Content-Type', T[path.extname(f)] || 'application/octet-stream'); r.end(b);
  } catch { r.status(404).send('Not found'); }
}).listen(4173, '127.0.0.1', () => console.log('http://localhost:4173'));
