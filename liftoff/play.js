// The animations: each [data-lottie] is a Lottie file drawn in its place, on
// a canvas, by lottie-canvas.js (the player, as its authors build it). The
// file is the one at data-src, a record's; or with none, Google's animated
// drawing of the emoji in data-emoji, from Google's own server. Each is
// played as it was made, at its own speed: none is moved by the scroll. If
// one cannot be fetched, the emoji itself is there, as text (as it is with
// no script).
//
//   data-plays="loop"    plays while it is on the screen
//   data-plays="once"    plays through each time it comes onto the screen
//   data-plays="hover"   plays through once, and again under the pointer
//   data-plays="step"    plays while its step is the one that is on: see
//                        "the steps", below
//   data-boost           a click makes it hurry for a second
//   data-soft            one that passes the edge of its square (a dragon,
//                        which flies through it) fades there, and is not cut
//
// <html data-shaded>: each is in shades of one colour, from the theme's
// --shade to its --shine, and so is an emoji that is text.
//
// For who asks for less motion each is one still frame, from its middle.
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
const touch = matchMedia("(hover: none)").matches;
const GOOGLE = "https://fonts.gstatic.com/s/e/notoemoji/latest/";
const clamp = (v) => Math.min(1, Math.max(0, v));
const code = (s) => [...s].map((c) => c.codePointAt(0).toString(16)).join("_");

const files = new Map();
const file = (url) => files.get(url) ?? files.set(url, fetch(url).then((r) => (r.ok ? r.json() : null), () => null)).get(url);
async function film(el) {
  if (el.dataset.src) return file(el.dataset.src);
  const bare = (el.dataset.emoji ?? "").trim().replace(/\ufe0f/g, "");
  if (!bare) return null;
  // (Google names some with the mark that says "as a picture", some without.)
  for (const name of [code(bare), `${code(bare)}_fe0f`]) {
    const data = await file(`${GOOGLE}${name}/lottie.json`);
    if (data) return data;
  }
  return null;
}

const shown = new IntersectionObserver((seen) => {
  for (const e of seen) {
    const el = e.target, a = el.player, plays = el.plays;
    if (plays === "loop") e.isIntersecting ? a.play() : a.pause();
    else if (e.isIntersecting && !el.was) a.goToAndPlay(0, true);
    el.was = e.isIntersecting;
  }
}, { threshold: 0.35 });

async function draw(el) {
  const data = await film(el);
  if (!data || !window.lottie) return el.classList.add("plain");
  const name = el.textContent.trim();
  el.textContent = "";
  if (name && !el.closest("[aria-hidden]")) { el.setAttribute("role", "img"); el.setAttribute("aria-label", name); }
  let plays = el.dataset.plays || "loop";
  if (plays === "hover" && touch) plays = "loop";
  // (The player writes in what it is given: each gets its own.)
  const a = lottie.loadAnimation({ container: el, renderer: "canvas", loop: plays === "loop", autoplay: false, animationData: structuredClone(data), rendererSettings: { clearCanvas: true, dpr: Math.min(devicePixelRatio || 1, 2) } });
  Object.assign(el, { player: a, plays });
  const canvas = el.querySelector("canvas"), x = canvas?.getContext("2d");
  if ("soft" in el.dataset && x) soften(el, a, canvas, x);
  // Drawn again when its place changes size.
  let wide = el.offsetWidth;
  new ResizeObserver(() => {
    if (el.offsetWidth === wide || !el.offsetWidth) return;
    wide = el.offsetWidth;
    a.resize();
    a.renderer.renderFrame(a.currentFrame + a.firstFrame, true);
    el.edge?.(true);
  }).observe(el);
  el.classList.add("drawn");
  if (still) return a.goToAndStop(Math.round(a.totalFrames / 2), true);
  if (plays === "step") return el.dispatchEvent(new Event("drawn", { bubbles: true }));
  if (plays === "hover") {
    el.closest("li, a, section")?.addEventListener("pointerenter", () => { a.loop = true; a.play(); });
    el.closest("li, a, section")?.addEventListener("pointerleave", () => { a.loop = false; });
  }
  shown.observe(el);
}
// Does any of it reach the edge of its square? Then what is drawn fades there.
function soften(el, a, canvas, x) {
  const at = (q) => { a.goToAndStop(Math.floor((a.totalFrames * q) / 5), true); };
  const reaches = () => {
    const w = canvas.width, h = canvas.height;
    if (!w || !h) return false;
    for (const [l, t, ww, hh] of [[0, 0, w, 2], [0, h - 2, w, 2], [0, 0, 2, h], [w - 2, 0, 2, h]]) {
      const d = x.getImageData(l, t, ww, hh).data;
      for (let k = 3; k < d.length; k += 4) if (d[k] > 8) return true;
    }
    return false;
  };
  let through = false;
  for (let q = 0; q < 5 && !through; q++) { at(q); through = reaches(); }
  at(0);
  if (!through) return;
  let mask = null, done = -1;
  el.edge = (again) => {
    const w = canvas.width, h = canvas.height;
    if (!w || !h || (!again && a.currentFrame === done)) return;
    done = a.currentFrame;
    if (mask?.width !== w || mask.height !== h) {
      mask = document.createElement("canvas");
      mask.width = w; mask.height = h;
      const m = mask.getContext("2d");
      for (const [p, q] of [[w, 0], [0, h]]) {
        const g = m.createLinearGradient(0, 0, p, q);
        g.addColorStop(0, "rgba(0,0,0,0)"); g.addColorStop(0.1, "#000"); g.addColorStop(0.9, "#000"); g.addColorStop(1, "rgba(0,0,0,0)");
        m.fillStyle = g; m.fillRect(0, 0, w, h);
        m.globalCompositeOperation = "destination-in";
      }
    }
    x.save(); x.setTransform(1, 0, 0, 1, 0, 0); x.globalCompositeOperation = "destination-in"; x.drawImage(mask, 0, 0); x.restore();
  };
  a.addEventListener("drawnFrame", () => el.edge());
  el.edge(true);
}

// In shades of one colour: a filter that every one of them is seen through.
if ("shaded" in document.documentElement.dataset) {
  const NS = "http://www.w3.org/2000/svg", make = (name, on, set) => { const e = on.appendChild(document.createElementNS(NS, name)); for (const k in set) e.setAttribute(k, set[k]); return e; };
  const rgb = (c) => { const p = document.createElement("canvas").getContext("2d"); p.fillStyle = c; p.fillRect(0, 0, 1, 1); return [...p.getImageData(0, 0, 1, 1).data].map((v) => v / 255); };
  const css = getComputedStyle(document.documentElement), shade = rgb(css.getPropertyValue("--shade")), shine = rgb(css.getPropertyValue("--shine"));
  const svg = make("svg", document.body, { width: 0, height: 0, "aria-hidden": "true" });
  svg.style.position = "absolute";
  const f = make("filter", svg, { id: "shaded", "color-interpolation-filters": "sRGB" });
  make("feColorMatrix", f, { type: "matrix", values: "0.3 0.59 0.11 0 0  0.3 0.59 0.11 0 0  0.3 0.59 0.11 0 0  0 0 0 1 0" });
  const t = make("feComponentTransfer", f, {});
  // (The darkest fifth of it is all shade, and the lightest all shine.)
  ["R", "G", "B"].forEach((n, i) => make("feFunc" + n, t, { type: "table", tableValues: [0, 0, 1 / 3, 2 / 3, 1, 1].map((u) => (shade[i] + (shine[i] - shade[i]) * u).toFixed(3)).join(" ") }));
  for (const el of document.querySelectorAll("[data-lottie]")) el.style.filter = "url(#shaded)";
}

// Each is fetched when the page has come near it.
const near = new IntersectionObserver((seen) => {
  for (const e of seen) if (e.isIntersecting) { near.unobserve(e.target); draw(e.target); }
}, { rootMargin: "300% 0px" });
for (const el of document.querySelectorAll("[data-lottie]")) near.observe(el);

addEventListener("click", (e) => {
  const el = e.target.closest?.("[data-boost]"), a = el?.player;
  if (!a || still || el.classList.contains("boost")) return;
  a.setSpeed(3.5);
  el.classList.add("boost");
  setTimeout(() => { a.setSpeed(1); el.classList.remove("boost"); }, 1200);
});

// ---- the steps: a section that stays put while the page is scrolled through
// it (site.css), one step after another. The animation of the step that is on
// plays, from its start; the others wait. --q is how far through all of them
// the page is, and data-at which one is on.
if (!still) for (const section of document.querySelectorAll("[data-steps]")) {
  const items = [...section.querySelectorAll(".steps > li")];
  const player = (li) => li?.querySelector("[data-lottie]")?.player;
  let at = -1, playing = null, waiting = false;
  const move = () => {
    waiting = false;
    const r = section.getBoundingClientRect();
    if (!items.length) return;
    const seen = r.bottom > 0 && r.top < innerHeight;
    const p = clamp(-r.top / Math.max(1, r.height - innerHeight)) * 0.9999, now = Math.floor(p * items.length);
    if (now !== at) {
      at = now;
      items.forEach((li, i) => { li.classList.toggle("on", i === at); li.classList.toggle("done", i < at); });
      section.dataset.at = at % 4;
    }
    section.style.setProperty("--q", p.toFixed(4));
    const a = seen ? player(items[at]) : null;
    if (a === playing) return;
    playing?.pause();
    playing = a ?? null;
    if (a) { a.loop = true; a.goToAndPlay(0, true); }
  };
  const ask = () => { if (!waiting) { waiting = true; requestAnimationFrame(move); } };
  addEventListener("scroll", ask, { passive: true });
  addEventListener("resize", ask);
  section.addEventListener("drawn", ask);
  ask();
}
