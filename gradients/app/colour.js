// From the stops of a gradient to the colours of a page lit by it. A gradient
// is made to be looked at, and much of it is too pale to glow on a dark page
// or to have white words on it: so its hues are kept, and how light each is
// is set here (in OKLCH, where the same number is as light in any hue).
//
// palette(["#f00", ...]) gives, as hex, for a dark page and for a light one:
//   da db dc   the light: its edge, its body, and its hottest place
//   dn di dx   the page, its words, and the colour of what stands out
//   la lb lc ln li lx   the same for a light page
const lin = (v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
const gam = (v) => (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055);
const rgb = (hex) => { const h = hex.replace("#", ""), f = h.length === 3 ? [...h].map((c) => c + c).join("") : h; return [0, 2, 4].map((i) => parseInt(f.slice(i, i + 2), 16) / 255); };

/// [lightness 0..1, chroma 0..0.37, hue in radians]
export function lch(hex) {
  const [r, g, b] = rgb(hex).map(lin);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b), m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b), s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const A = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, B = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, Math.hypot(A, B), Math.atan2(B, A)];
}
const raw = (L, C, h) => {
  const A = C * Math.cos(h), B = C * Math.sin(h);
  const l = (L + 0.3963377774 * A + 0.2158037573 * B) ** 3, m = (L - 0.1055613458 * A - 0.0638541728 * B) ** 3, s = (L - 0.0894841775 * A - 1.291485548 * B) ** 3;
  return [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s];
};
/// The hex of it, with as much of its chroma as a screen has.
export function hex(L, C, h) {
  let c = C;
  while (c > 0.002 && raw(L, c, h).some((v) => v < -0.0005 || v > 1.0005)) c *= 0.96;
  return "#" + raw(L, c, h).map((v) => Math.round(gam(Math.min(1, Math.max(0, v))) * 255).toString(16).padStart(2, "0")).join("");
}

export function palette(stops) {
  const all = stops.map(lch).sort((x, y) => x[0] - y[0]), low = all[0], high = all[all.length - 1];
  const strong = all.toSorted((x, y) => y[1] - x[1])[0];
  // (A stop with next to no colour has no hue worth the name: it takes that of
  // the strongest, unless the whole gradient is grey.)
  const grey = strong[1] < 0.022, hue = (s) => (s[1] < 0.03 ? strong[2] : s[2]), up = (s, k, least) => (grey ? s[1] : Math.max(s[1] * k, least));
  const mid = strong === low || strong === high ? (all.length > 2 ? all[all.length >> 1] : strong) : strong;
  return {
    da: hex(0.4, up(low, 1.5, 0.15), hue(low)), db: hex(0.525, up(mid, 1.6, 0.17), hue(mid)), dc: hex(0.86, up(high, 1.1, 0.08), hue(high)),
    dn: hex(0.15, grey ? 0.004 : 0.018, hue(low)), di: hex(0.96, grey ? 0.002 : 0.01, hue(high)), dx: hex(0.82, up(high, 1.3, 0.11), hue(high)),
    la: hex(0.9, up(high, 0.9, 0.05), hue(high)), lb: hex(0.8, up(mid, 1, 0.1), hue(mid)), lc: hex(0.7, up(low, 1.2, 0.15), hue(low)),
    ln: hex(0.975, grey ? 0.002 : 0.008, hue(high)), li: hex(0.22, grey ? 0.004 : 0.035, hue(low)), lx: hex(0.48, up(low, 1.3, 0.14), hue(low)),
  };
}
const FAMILIES = [["Red", 12, 48], ["Yellow", 48, 112], ["Green", 112, 185], ["Blue", 185, 282], ["Violet", 282, 325], ["Pink", 325, 372]];
export function family(stops) {
  const s = stops.map(lch).sort((x, y) => y[1] - x[1])[0];
  if (s[1] < 0.035) return "Grey";
  const d = ((s[2] * 180) / Math.PI + 360) % 360;
  return FAMILIES.find(([, from, to]) => (d >= from && d < to) || (d + 360 >= from && d + 360 < to))[0];
}
