// The globe: the land as dots, drawn live, and the places of the page on it.
// Each <article data-lat data-lon data-place> is a place: the globe turns to
// the one that is being read, a name on the globe goes to its words, and a
// drag turns the globe by hand. Lines join the places as the canvas's
// data-lines says: "hub" (from the first to each of the others, and what is
// drawn with none given), "route" (each to the next) or "none".
//
// The colours are the page's: --dot for the land and --pin for the lines
// (site.css). It is drawn with WebGL; where there is none, or it fails, or
// the browser takes it away, the same globe is drawn on a plain canvas, a
// little less finely. Once the globe is whole, the script looks for what it
// drew: a browser may say yes to all of it and draw nothing. If nothing is
// there either way, it stops. The class "live" on <html> is this script's,
// for as long as it draws: without it the page has its words, its pictures
// and a still picture of the globe (.globe-still, site.css).
import { STEP, LAND } from "./land.js";

const root = document.documentElement;
let canvas = document.querySelector("canvas.globe");
const chips = document.querySelector(".chips");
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
    float round = 1.0 - smoothstep(0.36, 0.5, length(gl_PointCoord - 0.5));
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

const clamp = (v) => Math.min(1, Math.max(0, v));
const smooth = (a, b, v) => { const t = clamp((v - a) / (b - a)); return t * t * (3 - 2 * t); };
const still = matchMedia("(prefers-reduced-motion: reduce)"), small = matchMedia("(max-width: 760px)");
const colour = (name) => { const c = getComputedStyle(root).getPropertyValue(name).trim().match(/^#(..)(..)(..)$/); return c ? c.slice(1).map((h) => parseInt(h, 16)) : [153, 179, 255]; };

// ---- what is drawn, for either way of drawing it
// The dots, five numbers each: where (x, y, z), whether on land, and when it
// comes, from 0 to 1. Rings from the south, as land.mjs laid them.
function dotted() {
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
  return new Float32Array(d);
}
// The lines, five numbers a point: where, how far along (0 to 1), and the
// line's own number. From a place to another over the shortest way, higher
// the further it is; and last a ring round all of it. spans: [first, points].
function lined() {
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
  return { points: new Float32Array(l), spans, arcs };
}

// The square at the globe's middle, half as wide as the globe, in the
// canvas's own pixels: [left, top, side].
const middle = (view, ratio) => { const s = Math.max(8, Math.round(view.r * ratio)); return [Math.round(view.x * ratio - s / 2), Math.round(view.y * ratio - s / 2), s]; };

// ---- drawn with WebGL. A way of drawing is { size(w, h, ratio), draw(view,
// shown, time), any(view) }: view is where the globe's middle is, how large it is, and
// the longitude and latitude that face who looks.
function fine(dotList, lineList, dot, pin) {
  const gl = canvas.getContext("webgl", { alpha: true, antialias: true, premultipliedAlpha: true }) || canvas.getContext("experimental-webgl");
  if (!gl) throw new Error("no WebGL");
  const program = ([vs, fs]) => {
    const p = gl.createProgram();
    for (const [type, text] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]]) {
      const s = gl.createShader(type);
      gl.shaderSource(s, text.replace(/NEAR/g, NEAR.toFixed(2)));
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) || "a shader did not compile");
      gl.attachShader(p, s);
    }
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p) || "a program did not link");
    const at = {};
    for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); i++) { const u = gl.getActiveUniform(p, i); at[u.name] = gl.getUniformLocation(p, u.name); }
    for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_ATTRIBUTES); i++) { const a = gl.getActiveAttrib(p, i); at[a.name] = gl.getAttribLocation(p, a.name); }
    return { p, at };
  };
  const buffer = (list) => { const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, list, gl.STATIC_DRAW); return b; };
  const dots = program(DOTS), lines = program(LINES);
  const dotBuffer = buffer(dotList), lineBuffer = buffer(lineList.points);
  // (A dot is a point, and some drivers draw no point larger than a pixel or two.)
  const most = gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE)?.[1] ?? 1;
  if (most < 24) throw new Error(`points of ${most} pixels at most`);
  const rgb = (c) => c.map((v) => v / 255);
  let w = 1, h = 1, ratio = 1;
  return {
    size(cw, ch, r) { w = cw; h = ch; ratio = r; gl.viewport(0, 0, canvas.width, canvas.height); },
    draw(view, shown, time) {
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
      gl.uniform3fv(dots.at.colour, rgb(dot));
      gl.uniform1f(dots.at.size, Math.max(1.6, view.r * STEP * RAD * 0.62) * ratio);
      feed(dots, dotBuffer, [["at", 3], ["kind", 2]], 5);
      gl.drawArrays(gl.POINTS, 0, dotList.length / 5);
      common(lines);
      gl.uniform1f(lines.at.time, time);
      feed(lines, lineBuffer, [["at", 4], ["seed", 1]], 5);
      lineList.spans.forEach(([first, n], i) => {
        gl.uniform1f(lines.at.plain, i < lineList.arcs ? 0 : 1);
        gl.uniform3fv(lines.at.colour, rgb(i < lineList.arcs ? pin : dot));
        gl.drawArrays(gl.LINE_STRIP, first, n);
      });
    },
    // Whether anything is there, in the square at the globe's middle. (Asked
    // straight after draw: WebGL keeps what it drew for one frame.)
    any(view) {
      const [x, y, s] = middle(view, ratio), px = new Uint8Array(s * s * 4);
      gl.readPixels(x, canvas.height - y - s, s, s, gl.RGBA, gl.UNSIGNED_BYTE, px);
      return px.some((v, i) => i % 4 === 3 && v > 0);
    },
  };
}

// ---- drawn on a plain canvas: the same dots and lines, by the same sums as
// the shaders above, with the dots in a few strengths and not one each.
function plain(dotList, lineList, dot, pin) {
  const c = canvas.getContext("2d");
  if (!c) throw new Error("no canvas");
  const STRENGTHS = 7, paths = Array.from({ length: STRENGTHS }, () => []);
  let ratio = 1;
  return {
    size(cw, ch, r) { ratio = r; },
    draw(view, shown, time) {
      c.setTransform(ratio, 0, 0, ratio, 0, 0);
      c.clearRect(0, 0, canvas.width, canvas.height);
      const cl = Math.cos(view.lon), sl = Math.sin(view.lon), ca = Math.cos(view.lat), sa = Math.sin(view.lat);
      const turned = (x, y, z) => { const x1 = x * cl - z * sl, z1 = x * sl + z * cl, z2 = y * sa + z1 * ca, k = view.r / (1 - z2 * NEAR); return [view.x + x1 * k, view.y - (y * ca - z1 * sa) * k, z2]; };
      const size = Math.max(1.6, view.r * STEP * RAD * 0.62);
      for (const p of paths) p.length = 0;
      for (let i = 0; i < dotList.length; i += 5) {
        const land = dotList[i + 3], come = clamp((shown * 1.3 - dotList[i + 4]) / 0.3);
        if (!come) continue;
        const [x, y, z] = turned(dotList[i], dotList[i + 1], dotList[i + 2]);
        const a = (z > 0 ? 0.16 + 0.84 * smooth(0, 0.5, z) : 0.13 * (1 + z * 0.6)) * (0.12 + 0.88 * land) * come;
        const s = Math.max(1, size * (0.45 + 0.55 * land) * (z > 0 ? 1 : 0.72) * (0.45 + 0.55 * smooth(0, 0.55, Math.abs(z))) / (1 - z * NEAR)) * 0.42;
        paths[Math.min(STRENGTHS - 1, Math.floor(Math.sqrt(a) * STRENGTHS))].push(x, y, s);
      }
      c.fillStyle = `rgb(${dot})`;
      paths.forEach((p, k) => {
        if (!p.length) return;
        c.globalAlpha = ((k + 0.5) / STRENGTHS) ** 2;
        c.beginPath();
        for (let i = 0; i < p.length; i += 3) { c.moveTo(p[i] + p[i + 2], p[i + 1]); c.arc(p[i], p[i + 1], p[i + 2], 0, 6.2832); }
        c.fill();
      });
      // The lines: each in pieces, since something travels along it.
      const { points, spans, arcs } = lineList;
      c.lineWidth = 1;
      c.lineCap = "round";
      spans.forEach(([first, n], k) => {
        if (k >= arcs) {
          c.strokeStyle = `rgb(${dot})`; c.globalAlpha = 0.16;
          c.beginPath(); c.arc(view.x, view.y, view.r * 1.09, 0, 6.2832); c.stroke();
          return;
        }
        c.strokeStyle = `rgb(${pin})`;
        const seed = points[first * 5 + 4];
        let from = turned(points[first * 5], points[first * 5 + 1], points[first * 5 + 2]);
        for (let i = 1; i < n; i += 2) {
          const j = (first + Math.min(i + 1, n - 1)) * 5, along = points[(first + i) * 5 + 3], to = turned(points[j], points[j + 1], points[j + 2]);
          if (along <= shown * 1.6 - seed * 0.6) {
            const tail = (1 - ((((along - time * 0.16 - seed) % 1) + 1) % 1)) ** 5;
            c.globalAlpha = (0.34 + 0.66 * tail) * (to[2] > -0.05 ? 1 : 0.16);
            c.beginPath(); c.moveTo(from[0], from[1]); c.lineTo(to[0], to[1]); c.stroke();
          }
          from = to;
        }
      });
      c.globalAlpha = 1;
    },
    any(view) {
      const [x, y, s] = middle(view, ratio);
      return c.getImageData(x, y, s, s).data.some((v, i) => i % 4 === 3 && v > 0);
    },
  };
}

function start() {
  const dotList = dotted(), lineList = lined(), dot = colour("--dot"), pin = colour("--pin");
  // A canvas that WebGL has had gives no other way of drawing: a new one, then.
  const anew = () => { const fresh = canvas.cloneNode(false); canvas.replaceWith(fresh); canvas = fresh; w = h = 0; };
  let w = 0, h = 0, ratio = 1, painter, rough = false;
  const simply = (why) => { console.warn(`globe: ${why}; drawn on a plain canvas`); anew(); rough = true; painter = plain(dotList, lineList, dot, pin); };
  try {
    painter = fine(dotList, lineList, dot, pin);
    canvas.addEventListener("webglcontextlost", (e) => { e.preventDefault(); simply("WebGL was taken away"); });
  } catch (e) {
    simply(e.message);
  }

  // ---- the names, over the globe
  for (const p of places) {
    p.at = point(p.lat, p.lon);
    p.chip = Object.assign(document.createElement("a"), { className: "chip far", href: `#${p.e.id}`, tabIndex: -1 });
    p.chip.append(Object.assign(document.createElement("span"), { textContent: p.name }));
    chips.append(p.chip);
  }

  const size = () => {
    const r = Math.min(devicePixelRatio || 1, rough ? 1.5 : 2);
    if (w === canvas.clientWidth && h === canvas.clientHeight && r === ratio) return;
    w = canvas.clientWidth; h = canvas.clientHeight; ratio = r;
    canvas.width = Math.round(w * r); canvas.height = Math.round(h * r);
    painter.size(w, h, r);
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
  let last = 0, shown = 0, now = -1, odd = false, sure = false, over = false, since = 0;
  // Nothing can be drawn here: the still picture has the place again.
  const stop = (why) => { over = true; root.classList.remove("live", "drawn"); console.warn(`globe: ${why}; the still picture is shown`); };
  function frame(time) {
    if (over) return;
    requestAnimationFrame(frame);
    since ||= time;
    // (A canvas with no size, a frame that never comes whole: long enough.)
    if (!sure && time - since > 8000) return stop("nothing was drawn in eight seconds");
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

    // (On a plain canvas every other frame is enough, and kinder.)
    odd = !odd;
    if (!rough || odd || !root.classList.contains("drawn")) {
      try {
        painter.draw(view, shown, still.matches ? 0 : time / 1000);
        if (!sure && shown >= 1 && !(sure = painter.any(view))) throw new Error("nothing came of drawing it");
      } catch (e) {
        if (rough) return stop(e.message);
        simply(e.message);
        return;
      }
    }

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
