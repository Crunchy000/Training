// What these pages have beside motion.js:
//
//   data-reel           the page is scrolled through its film: the picture is
//                       the one at that place in it, and each of its .step is
//                       shown in its turn (the class "now"), over the film
//   data-letters="AB"   the page's colour with those letters cut out of it, so
//                       that the film behind is seen in them: one line of
//                       them, and a line for each word on a narrow screen
//
// With no script, and for who asks for less motion, a reel is its still and
// all of its steps, and the name is written over the film.
const root = document.documentElement;
const clamp = (v) => Math.min(1, Math.max(0, v));

for (const el of document.querySelectorAll("[data-reel]")) {
  const film = el.querySelector("video"), steps = [...el.querySelectorAll(".step")];
  el.style.setProperty("--steps", steps.length);
  if (root.classList.contains("still")) continue;
  root.classList.add("reeling");
  let at = 0;
  const frame = () => {
    requestAnimationFrame(frame);
    const r = el.getBoundingClientRect();
    if (r.bottom < 0 || r.top > innerHeight) return;
    const p = clamp(-r.top / Math.max(1, r.height - innerHeight));
    const now = Math.min(steps.length - 1, Math.floor(p * steps.length));
    steps.forEach((s, i) => { s.classList.toggle("now", i === now); s.classList.toggle("past", i < now); });
    // (A little behind the page, so that a turn of the wheel is no jump; and
    // one picture is asked for at a time.)
    at += (p - at) * 0.16;
    if (Math.abs(p - at) < 0.0004) at = p;
    el.style.setProperty("--p", at.toFixed(4));
    const t = Math.max(0.03, at * ((film.duration || 0) - 0.08));
    if (film.readyState > 0 && !film.seeking && Math.abs(film.currentTime - t) > 0.02) film.currentTime = t;
  };
  // (Its still is from the middle of it: the film is shown from its first
  // picture on.)
  film.addEventListener("seeked", () => film.classList.add("shown"), { once: true });
  film.addEventListener("error", () => film.classList.add("shown"), { once: true });
  requestAnimationFrame(frame);
  // (A phone gives no picture of a film that was never started.)
  addEventListener("touchstart", () => film.play().then(() => film.pause()).catch(() => {}), { once: true, passive: true });
}

const NS = "http://www.w3.org/2000/svg";
const make = (tag, set, ...inner) => { const e = document.createElementNS(NS, tag); for (const [k, v] of Object.entries(set)) e.setAttribute(k, v); e.append(...inner); return e; };
for (const el of document.querySelectorAll("[data-letters]")) {
  const name = el.dataset.letters.trim();
  let wide = 0;
  const cut = () => {
    if (innerWidth === wide && el.firstChild) return;
    wide = innerWidth;
    const w = el.clientWidth, h = el.clientHeight, gut = Math.max(14, w * 0.025), lines = w < h ? name.split(/\s+/) : [name];
    const texts = lines.map((l) => make("text", { "font-size": 100, fill: "#000" }, l));
    const mask = make("mask", { id: "cut", maskUnits: "userSpaceOnUse", x: 0, y: 0, width: w, height: h }, make("rect", { width: w, height: h, fill: "#fff" }), ...texts);
    el.replaceChildren(make("svg", { viewBox: `0 0 ${w} ${h}`, width: w, height: h }, mask, make("rect", { width: w, height: h, fill: "currentColor", mask: "url(#cut)" })));
    // Each line as wide as the page, and drawn up to fill the height there is
    // over the words below it, by no more than 1.6 times.
    const pen = document.createElement("canvas").getContext("2d"), style = getComputedStyle(texts[0]);
    pen.font = `${style.fontWeight} 100px ${style.fontFamily}`;
    const caps = pen.measureText("H").actualBoundingBoxAscent / 100, top = 78, gap = h * 0.02, n = lines.length;
    const most = (h * (n > 1 ? 0.76 : 0.77) - top - gap * (n - 1)) / n;
    let y = top;
    for (const t of texts) {
      const size = (100 * (w - 2 * gut)) / t.getComputedTextLength(), up = Math.min(1.6, most / (size * caps));
      y += size * caps * up;
      t.setAttribute("transform", `translate(${gut} ${y}) scale(${size / 100} ${(size / 100) * up})`);
      y += gap;
    }
    root.classList.add("cut");
  };
  document.fonts.load("900 100px Archivo", name).catch(() => {}).then(() => document.fonts.ready).then(() => { wide = 0; cut(); });
  addEventListener("resize", cut);
}
