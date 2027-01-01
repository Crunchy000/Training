// The globe: the land as dots, drawn live, and the places of the page on it.
// Each <article data-lat data-lon data-place> is a place: the globe turns to
// the one that is being read, a name on the globe goes to its words, and a
// drag turns the globe by hand. Lines join the places as the canvas's
// data-lines says: "hub" (from the first to each of the others, and what is
// drawn with none given), "route" (each to the next) or "none".
//
// The colours are the page's: --dot for the land and --pin for the lines
// (site.css). Without WebGL the page has its words and pictures and no
// globe (the class "live" on <html> is this script's).
import { STEP, LAND } from "./land.js";

const root = document.documentElement;
const canvas = document.querySelector("canvas.globe"), chips = document.querySelector(".chips");
const RAD = Math.PI / 180;
const places = [...document.querySelectorAll("[data-lat][data-lon]")]
  .map((e) => ({ e, name: e.dataset.place, lat: parseFloat(e.dataset.lat), lon: parseFloat(e.dataset.lon) }))
  .filter((p) => Math.abs(p.lat) <= 90 && Math.abs(p.lon) <= 180);

// ---- where a place is, as people write it: 38° 43′ N 9° 08′ W
const part = (v, plus, minus) => { const m = Math.round(Math.abs(v) * 60); return `${Math.floor(m / 60)}° ${String(m % 60).padStart(2, "0")}′ ${v < 0 ? minus : plus}`; };
for (const p of places) {
  const c = p.e.querySelector(".coords");
  if (c) c.textContent = `${part(p.lat, "N", "S")}  ${part(p.lon, "E", "W")}`;
}

// A point of the globe, 1 from its middle: x to the east of Greenwich's
// meridian, y to the north, z towards who looks at 0° N 0° E.
const point = (lat, lon, far = 1) => [Math.cos(lat * RAD) * Math.sin(lon * RAD) * far, Math.sin(lat * RAD) * far, Math.cos(lat * RAD) * Math.cos(lon * RAD) * far];

const TURN = `
  uniform vec2 turn, centre, scale;
  // The place at turn (its longitude and latitude) faces who looks; what is
  // nearer is a little larger.
  vec3 turned(vec3 p) {
    float cl = cos(turn.x), sl = sin(turn.x), ca = cos(turn.y), sa = sin(turn.y);
    p = vec3(p.x * cl - p.z * sl, p.y, p.x * sl + p.z * cl);
    return vec3(p.x, p.y * ca - p.z * sa, p.y * sa + p.z * ca);
  }
  vec4 seen(vec3 p) { return vec4(centre + p.xy * scale / (1.0 - p.z * NEAR), 0.0, 1.0); }`;
const NEAR = 0.16;
const DOTS = [`
  attribute vec3 at; attribute vec2 kind;
  uniform float size, shown; varying float face, land, come;
  ${TURN}
  void main() {
    vec3 p = turned(at);
    gl_Position = seen(p);
    face = p.z; land = kind.x;
    come = clamp((shown * 1.3 - kind.y) / 0.3, 0.0, 1.0);
    // (Smaller towards the edge, where they crowd.)
    gl_PointSize = max(1.0, size * (0.45 + 0.55 * kind.x) * (p.z > 0.0 ? 1.0 : 0.72) * (0.45 + 0.55 * smoothstep(0.0, 0.55, abs(p.z))) / (1.0 - p.z * NEAR));
  }`, `
  precision mediump float;
  uniform vec3 colour; varying float face, land, come;
  void main() {
    float round = smoothstep(0.5, 0.36, length(gl_PointCoord - 0.5));
    // The far side shows through, faintly; the sea more faintly still.
    float a = (face > 0.0 ? 0.16 + 0.84 * smoothstep(0.0, 0.5, face) : 0.13 * (1.0 + face * 0.6)) * (0.12 + 0.88 * land);
    gl_FragColor = vec4(colour, 1.0) * round * a * come;
  }`];
const LINES = [`
  attribute vec4 at; attribute float seed;
  uniform mediump float plain; varying float face, along, which;
  ${TURN}
  void main() {
    vec3 p = plain > 0.5 ? at.xyz : turned(at.xyz);
    gl_Position = seen(p);
    face = plain > 0.5 ? 1.0 : p.z; along = at.w; which = seed;
  }`, `
  precision mediump float;
  uniform vec3 colour; uniform float time, shown, plain; varying float face, along, which;
  void main() {
    // Something travels along each line, and leaves a tail.
    float tail = pow(1.0 - fract(along - time * 0.16 - which), 5.0);
    float a = plain > 0.5 ? 0.16 : (0.34 + 0.66 * tail) * (face > -0.05 ? 1.0 : 0.16) * step(along, shown * 1.6 - which * 0.6);
    gl_FragColor = vec4(colour, 1.0) * a;
  }`];

function start() {
  const gl = canvas.getContext("webgl", { alpha: true, antialias: true, premultipliedAlpha: true });
  if (!gl) throw new Error("no WebGL");
  const program = ([vs, fs]) => {
    const p = gl.createProgram();
    for (const [type, text] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]]) {
      const s = gl.createShader(type);
      gl.shaderSource(s, text.replace(/NEAR/g, NEAR.toFixed(2)));
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
      gl.attachShader(p, s);
    }
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
    const at = {};
    for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); i++) { const u = gl.getActiveUniform(p, i); at[u.name] = gl.getUniformLocation(p, u.name); }
    for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_ATTRIBUTES); i++) { const a = gl.getActiveAttrib(p, i); at[a.name] = gl.getAttribLocation(p, a.name); }
    return { p, at };
  };
  const buffer = (list) => { const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(list), gl.STATIC_DRAW); return b; };
  const dots = program(DOTS), lines = program(LINES);

  // ---- the dots: rings from the south, as land.mjs laid them
  const land = Uint8Array.from(atob(LAND), (c) => c.charCodeAt(0)), rows = Math.round(180 / STEP), d = [];
  let count = 0;
  for (let r = 0; r < rows; r++) {
    const lat = -90 + (r + 0.5) * (180 / rows), n = Math.max(1, Math.round((360 * Math.cos(lat * RAD)) / STEP));
    for (let k = 0; k < n; k++, count++) {
      const on = (land[count >> 3] >> (count & 7)) & 1, lon = -180 + (k + 0.5) * (360 / n);
      // (The sea: one dot in three, so that the globe is round where it is empty.)
      if (!on && (r % 3 || k % 3)) continue;
      // Each comes when the first sweep from the west reaches it.
      d.push(...point(lat, lon), on, ((lon + 180) / 360) * 0.8 + Math.abs(Math.sin(count * 12.9898) * 43758.5453 % 1) * 0.2);
    }
  }
  const dotted = buffer(d), dotCount = d.length / 5;

  // ---- the lines: from a place to another over the shortest way, higher the
  // further it is; and a ring round all of it
  const l = [], spans = [];
  const span = (make, n, seed) => { spans.push([l.length / 5, n + 1]); for (let i = 0; i <= n; i++) l.push(...make(i / n), i / n, seed); };
  const mode = canvas.dataset.lines || "hub";
  const pairs = mode === "none" ? [] : mode === "route" ? places.slice(1).map((p, i) => [places[i], p]) : places.slice(1).map((p) => [places[0], p]);
  pairs.forEach(([a, b], k) => {
    const A = point(a.lat, a.lon), B = point(b.lat, b.lon), angle = Math.acos(Math.min(1, Math.max(-1, A[0] * B[0] + A[1] * B[1] + A[2] * B[2])));
    if (angle < 0.01 || angle > 3.13) return;
    span((t) => { const f = Math.sin((1 - t) * angle) / Math.sin(angle), g = Math.sin(t * angle) / Math.sin(angle), up = 1 + (0.04 + 0.2 * (angle / Math.PI)) * Math.sin(Math.PI * t); return [(A[0] * f + B[0] * g) * up, (A[1] * f + B[1] * g) * up, (A[2] * f + B[2] * g) * up]; }, 72, (k * 0.381966) % 1);
  });
  const arcs = spans.length;
  span((t) => [Math.cos(t * Math.PI * 2) * 1.09, Math.sin(t * Math.PI * 2) * 1.09, 0], 160, 0);
  const lined = buffer(l);

  // ---- the names, over the globe
  for (const p of places) {
    p.at = point(p.lat, p.lon);
    p.chip = Object.assign(document.createElement("a"), { className: "chip far", href: `#${p.e.id}`, tabIndex: -1 });
    p.chip.append(Object.assign(document.createElement("span"), { textContent: p.name }));
    chips.append(p.chip);
  }

  const colour = (name) => { const c = getComputedStyle(root).getPropertyValue(name).trim().match(/^#(..)(..)(..)$/); return c ? c.slice(1).map((h) => parseInt(h, 16) / 255) : [0.6, 0.7, 1]; };
  const dot = colour("--dot"), pin = colour("--pin");
  const still = matchMedia("(prefers-reduced-motion: reduce)"), small = matchMedia("(max-width: 760px)");
  let w = 0, h = 0, ratio = 1;
  const size = () => {
    const r = Math.min(devicePixelRatio || 1, 2);
    if (w === canvas.clientWidth && h === canvas.clientHeight && r === ratio) return;
    w = canvas.clientWidth; h = canvas.clientHeight; ratio = r;
    canvas.width = Math.round(w * r); canvas.height = Math.round(h * r);
    gl.viewport(0, 0, canvas.width, canvas.height);
  };

  // ---- a drag turns it; the page still scrolls up and down under a finger
  const drag = { on: false, x: 0, y: 0, lon: 0, lat: 0 };
  addEventListener("pointerdown", (e) => {
    if (e.button || e.target.closest("a, button, input, .card, .close")) return;
    Object.assign(drag, { on: true, x: e.clientX, y: e.clientY });
  });
  addEventListener("pointermove", (e) => {
    if (!drag.on) return;
    drag.lon -= ((e.clientX - drag.x) / Math.max(1, view.r)) * 1.1;
    if (e.pointerType === "mouse") drag.lat += ((e.clientY - drag.y) / Math.max(1, view.r)) * 1.1;
    Object.assign(drag, { x: e.clientX, y: e.clientY });
  }, { passive: true });
  for (const up of ["pointerup", "pointercancel"]) addEventListener(up, () => { drag.on = false; });

  // Where the globe is and which way it faces, now; each follows where it
  // should be, and gets there slowly.
  const view = { lon: -0.4, lat: 0.3, x: 0, y: 0, r: 0, free: 0, set: false };
  const wrap = (a) => a - Math.PI * 2 * Math.round(a / (Math.PI * 2));
  let last = 0, shown = 0, now = -1;
  function frame(time) {
    requestAnimationFrame(frame);
    const dt = Math.min(0.05, (time - last) / 1000 || 0);
    last = time;
    size();
    if (!w || !h) return;
    // Which place is being read: the one that has the middle of the screen.
    let cur = -1;
    places.forEach((p, i) => { const r = p.e.getBoundingClientRect(); if (r.top <= h * 0.5 && r.bottom > h * 0.5) cur = i; });
    const phone = small.matches, place = places[cur];
    const to = place
      ? { x: phone ? w * 0.5 : w * 0.69, y: phone ? h * 0.25 : h * 0.5, r: phone ? Math.min(w * 0.4, h * 0.2) : Math.min(w * 0.27, h * 0.4) }
      : { x: w * 0.5, y: phone ? h * 0.5 : h * 0.55, r: phone ? Math.min(w * 0.45, h * 0.3) : Math.min(w * 0.36, h * 0.4) };
    const ease = still.matches || !view.set ? 1 : 1 - Math.exp(-dt * 3.2);
    for (const k of ["x", "y", "r"]) view[k] += (to[k] - view[k]) * ease;
    if (cur !== now) { now = cur; drag.lon = drag.lat = 0; for (const p of places) p.chip.classList.toggle("now", p === place); }
    if (place) {
      if (!drag.on) { drag.lon *= 1 - ease * 0.5; drag.lat *= 1 - ease * 0.5; }
      view.lon += wrap(place.lon * RAD + drag.lon - view.lon) * ease;
      view.lat += (Math.max(-1.1, Math.min(1.1, place.lat * RAD * 0.92 + drag.lat)) - view.lat) * ease;
    } else {
      // With no place in hand it turns by itself, and by hand.
      view.lon = wrap(view.lon + (still.matches ? 0 : dt * 0.11) + drag.lon);
      view.lat += (Math.max(-1.1, Math.min(1.1, 0.32 + drag.lat)) - view.lat) * ease;
      drag.lon = 0;
    }
    view.set = true;
    shown = still.matches ? 1 : Math.min(1, shown + dt * 0.55);

    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    const common = (g) => {
      gl.useProgram(g.p);
      gl.uniform2f(g.at.turn, view.lon, view.lat);
      gl.uniform2f(g.at.centre, (view.x / w) * 2 - 1, 1 - (view.y / h) * 2);
      gl.uniform2f(g.at.scale, (view.r / w) * 2, (view.r / h) * 2);
      gl.uniform1f(g.at.shown, shown);
    };
    const feed = (g, b, fields, stride) => {
      gl.bindBuffer(gl.ARRAY_BUFFER, b);
      let off = 0;
      for (const [name, n] of fields) { if (g.at[name] >= 0) { gl.enableVertexAttribArray(g.at[name]); gl.vertexAttribPointer(g.at[name], n, gl.FLOAT, false, stride * 4, off * 4); } off += n; }
    };
    common(dots);
    gl.uniform3fv(dots.at.colour, dot);
    gl.uniform1f(dots.at.size, Math.max(1.6, view.r * STEP * RAD * 0.62) * ratio);
    feed(dots, dotted, [["at", 3], ["kind", 2]], 5);
    gl.drawArrays(gl.POINTS, 0, dotCount);
    common(lines);
    gl.uniform1f(lines.at.time, still.matches ? 0 : time / 1000);
    feed(lines, lined, [["at", 4], ["seed", 1]], 5);
    spans.forEach(([first, n], i) => {
      gl.uniform1f(lines.at.plain, i < arcs ? 0 : 1);
      gl.uniform3fv(lines.at.colour, i < arcs ? pin : dot);
      gl.drawArrays(gl.LINE_STRIP, first, n);
    });

    // The names go with their places, and are gone behind the globe.
    const cl = Math.cos(view.lon), sl = Math.sin(view.lon), ca = Math.cos(view.lat), sa = Math.sin(view.lat);
    for (const p of places) {
      const [x, y, z] = p.at, x1 = x * cl - z * sl, z1 = x * sl + z * cl, y2 = y * ca - z1 * sa, z2 = y * sa + z1 * ca, k = view.r / (1 - z2 * NEAR);
      p.chip.classList.toggle("far", z2 < 0.12 || shown < 0.6);
      p.chip.style.transform = `translate(${(view.x + x1 * k).toFixed(1)}px, ${(view.y - y2 * k).toFixed(1)}px) translate(calc(-0.5em - 4.5px), -50%)`;
    }
    root.classList.add("drawn");
  }
  requestAnimationFrame(frame);
}

if (canvas && chips) {
  try { start(); root.classList.add("live"); } catch (e) { console.error(`globe: ${e.message}`); }
}
