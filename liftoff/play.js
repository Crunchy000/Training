// The animations: each [data-lottie] is a Lottie file drawn in its place, by
// lottie-web.js (the player, as its authors build it). The file is the one
// at data-src, a record's; or with none, Google's animated drawing of the
// emoji in data-emoji, from Google's own server. Each is played as it was
// made, at its own speed: none is moved by the scroll. If one cannot be
// fetched, the emoji itself is there, as text (as it is with no script).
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
  const a = lottie.loadAnimation({ container: el, renderer: "svg", loop: plays === "loop", autoplay: false, animationData: structuredClone(data) });
  Object.assign(el, { player: a, plays });
  // (Whether any of it is ever far outside its square, seen or not.)
  const all = "soft" in el.dataset && el.querySelector("svg > g");
  for (let q = 0; all && q < 5 && !el.classList.contains("through"); q++) {
    a.goToAndStop(Math.floor((a.totalFrames * q) / 5), true);
    const b = all.getBBox();
    if (b.width && Math.max(-b.x, -b.y, b.x + b.width - data.w, b.y + b.height - data.h) > data.w * 0.06) el.classList.add("through");
  }
  if (all) a.goToAndStop(0, true);
  el.classList.add("drawn");
  if (still) return a.goToAndStop(Math.round(a.totalFrames / 2), true);
  if (plays === "step") return el.dispatchEvent(new Event("drawn", { bubbles: true }));
  if (plays === "hover") {
    el.closest("li, a, section")?.addEventListener("pointerenter", () => { a.loop = true; a.play(); });
    el.closest("li, a, section")?.addEventListener("pointerleave", () => { a.loop = false; });
  }
  shown.observe(el);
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
