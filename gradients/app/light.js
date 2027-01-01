// The light: every element with data-light has a gradient drawn in it, live,
// from the custom properties --a (its edge), --b (its body), --c (its hottest
// place) and --m (the page), in the form its data-form, or <html>'s, names:
//
//   glow      a dome of light from under the foot of the page
//   halo      a ring of light round something dark
//   reeded    a glow seen through ribbed glass
//   silk      folds of cloth, slowly moving
//   curtain   northern lights
//
// data-light="hero"  follows the pointer, and sinks as the page comes over it
//           "end"    is what the page leaves behind it (flow.js, site.css)
//           "card"   is still, and moves under the pointer
//
// One WebGL context draws them all, each copied to a canvas of its own. With
// no WebGL, or no script, each is the gradient CSS gives it (site.css).
const root = document.documentElement;
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
export const FORMS = ["glow", "halo", "reeded", "silk", "curtain"];

const VERT = "attribute vec2 p; void main() { gl_Position = vec4(p, 0., 1.); }";
const FRAG = `
precision highp float;
uniform vec2 size, hot, ends; uniform float time, form, rise, heat, day, seed; uniform vec3 a, b, c, n; uniform vec4 keep;
float hash(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float noise(vec2 p) { vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y); }
float soft(vec2 p) { return noise(p) * .6 + noise(p * 2.1 + 7.3) * .28 + noise(p * 4.3 + 1.7) * .12; }
// (How much light there is at u, from 0 to 1, and how much of it is the hottest.)
vec2 glow(vec2 u, float wide) {
  float w = (soft(vec2(u.x * 1.4 + seed, time * .09)) - .5) * .28;
  vec2 d = vec2((u.x - .5) * .78, (u.y + .34 + (1. - rise) * .75) * .92 + w);
  float t = 1. - smoothstep(.28, 1.18, length(d) * 1.02);
  vec2 h = (u - hot) * vec2(wide, 1.);
  return vec2(t, exp(-dot(h, h) * 7.5) * smoothstep(.05, .6, t + .25));
}
vec3 tone(vec2 l) {
  // Dark, edge, body; then the hottest place over them.
  vec3 col = mix(n, a, smoothstep(0., .42, l.x));
  col = mix(col, b, smoothstep(.3, .92, l.x));
  return mix(col, c, clamp(l.y * heat, 0., 1.));
}
void main() {
  vec2 u = gl_FragCoord.xy / size; float wide = size.x / size.y; vec2 l; float shade = 1.;
  if (form < .5) l = glow(u, wide);
  else if (form < 1.5) {
    vec2 at = vec2(wide > 1. ? .68 : .5, mix(-.35, wide > 1. ? .56 : .66, rise)), d = (u - at) * vec2(wide, 1.) / min(1., wide * 1.15);
    float r = length(d), R = .31, turn = atan(d.y, d.x), lit = .5 + .5 * cos(turn - atan(hot.y - at.y, (hot.x - at.x) * wide));
    float edge = r - R + (soft(vec2(turn * 1.2 + seed, time * .12)) - .5) * .012;
    float out1 = exp(-max(edge, 0.) * mix(8., 3.3, lit)) * smoothstep(-.012, .006, edge), in1 = exp(min(edge, 0.) * 26.) * .8;
    l = vec2(max(out1, in1) * mix(.62, 1., lit), exp(-abs(edge) * mix(60., 17., lit)) * mix(.1, 1., lit * lit));
  } else if (form < 2.5) {
    float ribs = floor(clamp(size.x / 62., 7., 26.)), f = fract(u.x * ribs), i = floor(u.x * ribs) / ribs;
    vec2 v = vec2(i + (f * f * .9 - .2) * .34, u.y + (f - .5) * .06);
    l = glow(v, wide); float band = soft(vec2(v.x * 3. + seed * 2., v.y * 1.6 - time * .07));
    l.x = clamp(l.x * (.55 + band * .95), 0., 1.); l.y *= .9; shade = mix(mix(.72, .84, day), 1.06 - day * .06, smoothstep(0., .9, f)) + smoothstep(.93, 1., f) * .1;
    shade = mix(1., shade, mix(smoothstep(0., .25, l.x), .5, day));
  } else if (form < 3.5) {
    vec2 v = vec2(u.x * wide, u.y) * 1.05 + seed; float s = time * .08;
    for (int k = 1; k < 5; k++) { float q = float(k); v += vec2(sin(v.y * 1.7 * q * .7 + s * 2. + q) / q, cos(v.x * 1.3 * q * .7 - s * 1.5 + q * 2.) / q) * .42; }
    float fold = .5 + .5 * sin(v.x * 2.1 + v.y * 2.9), low = smoothstep(1.25, .1, u.y + (1. - rise) * .9);
    vec2 h = (u - hot) * vec2(wide, 1.);
    l = vec2(clamp(fold * .8 + .22, 0., 1.) * low, pow(fold, 5.) * (.35 + .65 * exp(-dot(h, h) * 4.)) * low);
    shade = mix(1., .78 + .3 * fold, low);
  } else {
    float x = u.x * wide * .9 + seed, s = time * .1, bend = (soft(vec2(x * .8, s)) - .5) * .7;
    float ray = soft(vec2(x * 5. + bend * 3., s * 1.6)) * .6 + soft(vec2(x * 15., s * 2.2)) * .4, foot = .3 + bend * .55 - (1. - rise) * .9, up = u.y - foot;
    float t = smoothstep(-.1, .03, up) * exp(-max(up, 0.) * mix(4.6, 1.15, ray)) * smoothstep(.12, .62, ray + .16);
    vec2 h = (u - hot) * vec2(wide, 1.);
    l = vec2(clamp(t * 1.25, 0., 1.), t * exp(-max(up, 0.) * 7.) * (.35 + .75 * exp(-dot(h, h) * 3.)));
  }
  // Where the words are, no hotter than they can be read on.
  vec2 far = max(max(keep.xy - u, u - keep.zw), 0.) * vec2(wide, 1.);
  l.y *= mix(1., smoothstep(0., .3, length(far)), step(.001, keep.z));
  // It fades into the page below it, or the one above.
  l *= mix(1., smoothstep(0., .6, u.y), ends.x) * mix(1., smoothstep(1., .5, u.y), ends.y);
  vec3 col = tone(l) * shade;
  // A little grain: a wide gradient in 8 bits has steps without it.
  col += (hash(gl_FragCoord.xy + fract(time) * 61.) - .5) * mix(.035, .02, day);
  gl_FragColor = vec4(col, 1.);
}`;

let gl, u, canvas;
function begin() {
  canvas = document.createElement("canvas");
  gl = canvas.getContext("webgl", { alpha: false, antialias: false, preserveDrawingBuffer: true });
  if (!gl) return false;
  const make = (type, src) => { const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s); return s; };
  const prog = gl.createProgram();
  gl.attachShader(prog, make(gl.VERTEX_SHADER, VERT));
  gl.attachShader(prog, make(gl.FRAGMENT_SHADER, FRAG));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) { console.warn(gl.getProgramInfoLog(prog)); return false; }
  gl.useProgram(prog);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(gl.getAttribLocation(prog, "p"), 2, gl.FLOAT, false, 0, 0);
  u = Object.fromEntries(["size", "hot", "ends", "time", "form", "rise", "heat", "day", "seed", "a", "b", "c", "n", "keep"].map((n) => [n, gl.getUniformLocation(prog, n)]));
  return true;
}

const three = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
const lights = [];
/// What an element is to be lit with, read again after <html>'s class changes.
function look(s) {
  const css = getComputedStyle(s.el);
  s.want = ["a", "b", "c", "m"].flatMap((k) => three(css.getPropertyValue(`--${k}`).trim()));
  s.now ??= s.want;
  s.form = Math.max(0, FORMS.indexOf(s.el.dataset.form || root.dataset.form));
  s.dirty = true;
}
export const relight = () => lights.forEach(look);

function size(s) {
  const r = s.el.getBoundingClientRect();
  // (A gradient is soft: it is drawn at half size, but for the glass, whose
  // ribs have edges.)
  const k = s.form === 2 || s.form === 1 ? Math.min(1, 1500 / r.width) : Math.min(0.6, 900 / r.width);
  const w = Math.max(2, Math.round(r.width * k)), h = Math.max(2, Math.round(r.height * k));
  if (s.cv.width !== w || s.cv.height !== h) { s.cv.width = w; s.cv.height = h; s.dirty = true; }
  return r;
}

function draw(s, time) {
  const r = size(s), w = s.cv.width, h = s.cv.height, hero = s.kind !== "card";
  if (canvas.width < w || canvas.height < h) { canvas.width = Math.max(w, canvas.width); canvas.height = Math.max(h, canvas.height); }
  gl.viewport(0, 0, w, h);
  const day = root.classList.contains("light") ? 1 : 0;
  const across = still ? (s.kind === "end" ? 1 : 0) : hero ? Math.min(1, Math.max(0, parseFloat(getComputedStyle(s.el).getPropertyValue("--p")) || 0)) : 0;
  const rise = s.kind === "hero" ? 1 - across * 0.25 : s.kind === "end" ? Math.min(1, across * 1.9) : 1;
  let keep = [0, 0, 0, 0];
  if (s.words) { const q = s.words.getBoundingClientRect(); keep = [(q.left - r.left) / r.width, Math.min(-0.3, 1 - (q.bottom - r.top) / r.height), (q.right - r.left) / r.width, 1 - (q.top - r.top) / r.height]; }
  gl.uniform2f(u.size, w, h); gl.uniform2f(u.ends, 0, s.kind === "end" ? 1 : 0); gl.uniform2f(u.hot, s.hot[0], s.hot[1]); gl.uniform1f(u.time, time); gl.uniform1f(u.form, s.form);
  gl.uniform1f(u.rise, rise); gl.uniform1f(u.heat, 0.95); gl.uniform1f(u.day, day); gl.uniform1f(u.seed, s.seed); gl.uniform4f(u.keep, ...keep);
  ["a", "b", "c", "n"].forEach((n, i) => gl.uniform3f(u[n], ...s.now.slice(i * 3, i * 3 + 3)));
  gl.drawArrays(gl.TRIANGLES, 0, 3);
  s.ctx.drawImage(canvas, 0, canvas.height - h, w, h, 0, 0, w, h);
  s.el.classList.add("lit");
}

if (begin()) {
  const on = new Set(), seen = new IntersectionObserver((list) => { for (const e of list) { const s = lights.find((x) => x.el === e.target); if (e.isIntersecting) { on.add(s); s.dirty = true; } else on.delete(s); } }, { rootMargin: "80px" });
  [...document.querySelectorAll("[data-light]")].forEach((el, i) => {
    const cv = document.createElement("canvas"), kind = el.dataset.light;
    el.prepend(cv);
    const s = { el, cv, ctx: cv.getContext("2d", { alpha: false }), kind, seed: kind === "card" ? i * 1.37 : 0, rest: kind === "hero" ? [0.84, 0.6] : kind === "end" ? [0.7, 0.32] : [0.35 + ((i * 0.37) % 0.5), 0.55], words: el.parentElement.querySelector("[data-keep]") ?? el.querySelector("b"), over: 0, clock: i * 3.1 };
    s.hot = [...s.rest]; s.to = [...s.rest];
    lights.push(s); look(s); seen.observe(el);
    if (still) return;
    const box = kind === "card" ? el.closest("a") ?? el : el.parentElement;
    box.addEventListener("pointermove", (e) => { if (e.pointerType === "touch") return; const r = el.getBoundingClientRect(); s.to = [(e.clientX - r.left) / r.width, 1 - (e.clientY - r.top) / r.height]; s.over = 1; });
    box.addEventListener("pointerleave", () => { s.to = [...s.rest]; s.over = 0; });
  });
  new MutationObserver(relight).observe(root, { attributes: true, attributeFilter: ["class", "data-form", "style"] });
  addEventListener("resize", () => lights.forEach((s) => (s.dirty = true)));
  canvas.addEventListener("webglcontextlost", () => lights.forEach((s) => s.el.classList.remove("lit")));
  let last = performance.now();
  const over = document.querySelector(".over");
  const frame = (t) => {
    requestAnimationFrame(frame);
    const dt = Math.min(0.05, (t - last) / 1000); last = t;
    if (gl.isContextLost()) return;
    for (const s of on) {
      const turning = s.now.some((v, i) => Math.abs(v - s.want[i]) > 0.002), live = !still && (s.kind !== "card" || s.over);
      const moving = Math.abs(s.to[0] - s.hot[0]) + Math.abs(s.to[1] - s.hot[1]) > 0.003;
      if (!(live || turning || moving || s.dirty)) continue;
      // (The last screen is under the page until the page's end comes.)
      if (s.kind === "end" && over && over.getBoundingClientRect().bottom > innerHeight + 300) continue;
      s.dirty = false;
      if (turning) s.now = still ? s.want : s.now.map((v, i) => v + (s.want[i] - v) * Math.min(1, dt * 6));
      if (live) s.clock += dt;
      // (Left alone, the hottest place wanders a little.)
      const way = s.over || still ? s.to : [s.rest[0] + Math.sin(s.clock * 0.31) * 0.09, s.rest[1] + Math.sin(s.clock * 0.23 + 1) * 0.06];
      for (const i of [0, 1]) s.hot[i] += ((s.kind === "card" && !s.over ? s.to[i] : way[i]) - s.hot[i]) * Math.min(1, dt * 3.2);
      draw(s, s.clock);
    }
  };
  requestAnimationFrame(frame);
}

// The last words of the title, one after another, three times round.
const ends = [...document.querySelectorAll(".endings > span")];
if (ends.length > 1 && !still) {
  let at = 0;
  let left = ends.length * 3;
  const turn = setInterval(() => {
    if (document.hidden) return;
    if (!--left) clearInterval(turn);
    ends[at].className = "past";
    at = (at + 1) % ends.length;
    ends[at].className = "on";
  }, 2800);
}
