// Dotted globe that turns to face the chosen country. Draws only while moving.
import land from './land.js';
const R = Math.PI / 180, still = matchMedia('(prefers-reduced-motion:reduce)');
export function globe(cv) {
  const g = cv.getContext('2d'), n = land.length / 2, pts = new Float32Array(n * 3);
  for (let i = 0; i < n; i++) {
    const lo = land[2 * i] * R, la = land[2 * i + 1] * R;
    pts.set([Math.cos(la) * Math.sin(lo), Math.sin(la), Math.cos(la) * Math.cos(lo)], i * 3);
  }
  let lon = -4, lat = 30, to = [-4, 40], pin = [-4, 40], color = '#7cc4ff', raf = 0, w = 0, h = 0;
  const near = d => ((d + 540) % 360) - 180;
  function draw() {
    g.clearRect(0, 0, w, h);
    const r = Math.min(w * .46, h * .44), cx = w / 2, cy = h * .47;
    const sl = Math.sin(lon * R), cl = Math.cos(lon * R), sp = Math.sin(lat * R), cp = Math.cos(lat * R);
    const ball = g.createRadialGradient(cx - r * .4, cy - r * .5, r * .1, cx, cy, r);
    ball.addColorStop(0, '#8fc4ff3d'); ball.addColorStop(.55, '#4f8dff14'); ball.addColorStop(.92, '#7cc4ff1f'); ball.addColorStop(1, '#cfe8ff52');
    g.fillStyle = ball; g.beginPath(); g.arc(cx, cy, r, 0, 7); g.fill();
    const proj = (x, y, z) => { const x1 = x * cl - z * sl, z1 = x * sl + z * cl; return [x1, y * cp - z1 * sp, y * sp + z1 * cp]; };
    g.fillStyle = '#e8f3ff';
    for (let i = 0; i < n; i++) {
      const [x, y, z] = proj(pts[i * 3], pts[i * 3 + 1], pts[i * 3 + 2]);
      if (z <= .03) continue;
      const s = r * .0085 * (.5 + z * .6);
      g.globalAlpha = .12 + z * .68; g.fillRect(cx + x * r - s, cy - y * r - s, s * 2, s * 2);
    }
    const lo = pin[0] * R, la = pin[1] * R, [x, y, z] = proj(Math.cos(la) * Math.sin(lo), Math.sin(la), Math.cos(la) * Math.cos(lo));
    if (z > 0) {
      const px = cx + x * r, py = cy - y * r;
      g.fillStyle = color; g.globalAlpha = .2; g.beginPath(); g.arc(px, py, r * .1, 0, 7); g.fill();
      g.globalAlpha = 1; g.beginPath(); g.arc(px, py, r * .03, 0, 7); g.fill();
      g.strokeStyle = '#fff'; g.lineWidth = 2; g.stroke();
    }
    g.globalAlpha = 1;
  }
  function step() {
    const dx = near(to[0] - lon), dy = to[1] - lat;
    if (still.matches || Math.abs(dx) + Math.abs(dy) < .05) { [lon, lat] = to; raf = 0; return draw(); }
    lon += dx * .09; lat += dy * .09; draw(); raf = requestAnimationFrame(step);
  }
  const go = () => { raf ||= requestAnimationFrame(step); };
  const size = new ResizeObserver(() => {
    const d = Math.min(devicePixelRatio || 1, 2); w = cv.clientWidth; h = cv.clientHeight;
    cv.width = w * d; cv.height = h * d; g.setTransform(d, 0, 0, d, 0, 0); draw();
  });
  size.observe(cv);
  return { face(p) { pin = p; to = [p[0], p[1] * .6]; go(); }, tint(c) { color = c; raf || draw(); } };
}
