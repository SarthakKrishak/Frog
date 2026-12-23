// The hopping frog, seen from the side, as SVG markup for any moment of one hop.
// The app's loader frames, the installer and the website all draw from this.
const mix = (a, b, t) => a + (b - a) * t;
const ease = t => t * t * (3 - 2 * t);

/** `t` runs 0..1 over one hop: crouch, push off, fly, land, settle. Drawn in a 200 x 150 box, ground at y = 132. */
export function frog(t, { body = '#17A864', far = '#0E7F54', belly = '#D9F5C9', eye = '#0B2E20' } = {}) {
  // Height of the body, how far the hind leg is stretched, and the tilt, by phase.
  let lift = 0, stretch = 0, tilt = 0, squash = 0;
  if (t < 0.16) { squash = ease(t / 0.16); }
  else if (t < 0.28) { const k = ease((t - 0.16) / 0.12); squash = 1 - k * 1.3; stretch = k; tilt = -20 * k; lift = 16 * k; }
  else if (t < 0.72) {
    const k = (t - 0.28) / 0.44;
    lift = 16 * (1 - k) + 58 * 4 * k * (1 - k); tilt = mix(-20, 15, k); squash = -0.3 * (1 - k);
    stretch = k < 0.3 ? 1 : 1 - ease((k - 0.3) / 0.7);
  } else if (t < 0.86) { const k = (t - 0.72) / 0.14; squash = Math.sin(k * Math.PI) * 0.9; tilt = mix(15, 0, ease(k)); }
  const cx = 104, cy = 100 - lift + squash * 9;
  const rad = tilt * Math.PI / 180;
  const at = (x, y) => [cx + x * Math.cos(rad) - y * Math.sin(rad), cy + x * Math.sin(rad) + y * Math.cos(rad)];
  const f = n => n.toFixed(1);
  // Hind leg: hip to foot with the knee found by two-bone geometry.
  const hip = at(-22, 8);
  const airborne = lift > 1;
  const foot = airborne ? [hip[0] - 14 - 46 * stretch, Math.min(127, hip[1] + 20 + 22 * stretch - Math.max(0, lift - 40) * 0.25)] : [hip[0] - 4, 127];
  const bone = 36, dx = foot[0] - hip[0], dy = foot[1] - hip[1], d = Math.min(Math.hypot(dx, dy), bone * 2 - 0.5);
  const up = Math.sqrt(bone * bone - d * d / 4), len = Math.hypot(dx, dy) || 1;
  const knee = [hip[0] + dx / 2 + (dy / len) * up * 0.9, hip[1] + dy / 2 - (dx / len) * up * 0.9];
  const kneeSafe = [knee[0], Math.min(knee[1], 124)];
  const toe = airborne ? [foot[0] - 15, foot[1] + 5 + 4 * stretch] : [foot[0] + 24, 128];
  const shoulder = at(24, 14);
  const hand = airborne ? [shoulder[0] + 20 - 6 * stretch, shoulder[1] + 16 + (1 - stretch) * 6] : [shoulder[0] + 9, 128];
  const leg = (c, w, pts) => `<path d="M${pts.map(p => p.map(f).join(' ')).join('L')}" fill="none" stroke="${c}" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round"/>`;
  const sx = 1 + squash * 0.09, sy = 1 - squash * 0.14;
  const off = (pts, x, y) => pts.map(p => [p[0] + x, p[1] + y]);
  const shadow = 1 - Math.min(lift, 60) / 95;
  return `<ellipse cx="104" cy="134" rx="${f(52 * shadow)}" ry="${f(4.5 * shadow)}" fill="#000" opacity="${(0.16 * shadow).toFixed(3)}"/>
${leg(far, 11, off([hip, kneeSafe, foot, toe], 9, -3))}${leg(far, 9, off([shoulder, hand], -9, -2))}
<g transform="translate(${f(cx)} ${f(cy)}) rotate(${f(tilt)}) scale(${sx.toFixed(3)} ${sy.toFixed(3)})">
<path d="M-46 12C-44 -8 -22 -26 6 -30C10 -44 34 -46 39 -30C54 -26 62 -14 58 -4C54 12 30 26 -6 26C-30 26 -48 24 -46 12Z" fill="${body}"/>
<path d="M57 -1C52 14 30 26 -2 26C14 22 34 14 40 2C46 2 52 1 57 -1Z" fill="${belly}"/>
<circle cx="25" cy="-28" r="9.5" fill="#fff"/><circle cx="28" cy="-28" r="5.4" fill="${eye}"/><circle cx="30" cy="-30.4" r="1.7" fill="#fff"/></g>
${leg(body, 15, [hip, kneeSafe])}${leg(body, 11, [kneeSafe, foot, toe])}${leg(body, 9.5, [shoulder, hand])}`;
}
