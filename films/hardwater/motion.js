// What moves, for all of these sites (each has its own copy, so that it is
// whole: sites/motion.js is the original). A page says what it wants with
// attributes, and does the rest in CSS:
//
//   data-film           a <video>: plays while it is on the screen, and not at
//                       all for who asks for less motion or to save data
//   data-film-toggle    a button that stops and starts every film on the page
//   data-scroll         --p goes from 0 to 1 as the element crosses the screen;
//   data-scroll="pin"   ...as what is sticky in it stays put
//   data-count="A B"    its text counts from A to B with the --p it is in
//   data-words          each word a <span> with --i, its place from 0 to 1
//   data-each           each child has --i, its place from 0 to 1
//   data-fit            one line of text, as large as its box is wide
//   data-in             gets the class "in" once it is on the screen
//   data-pointer        --x and --y follow the pointer over it, -1 to 1
//
// <html> has the class "js" while this runs, and "still" for who asks for
// less motion: with neither the page is whole, and nothing is hidden.
const root = document.documentElement;
const still = matchMedia("(prefers-reduced-motion: reduce)");
const all = (q) => [...document.querySelectorAll(q)];
root.classList.add("js");
root.classList.toggle("still", still.matches);
still.addEventListener("change", () => location.reload());

// ---- films
const films = all("[data-film]");
let stopped = still.matches || navigator.connection?.saveData === true;
const seen = new Set();
const play = (v) => {
  if (stopped || !seen.has(v) || v.dataset.film === "held") return v.pause();
  v.muted = true;
  v.play().catch(() => {});
};
const watch = new IntersectionObserver((es) => {
  for (const e of es) {
    seen[e.isIntersecting ? "add" : "delete"](e.target);
    play(e.target);
  }
}, { rootMargin: "10%" });
for (const v of films) {
  v.addEventListener("playing", () => v.classList.add("playing"));
  watch.observe(v);
}
for (const b of all("[data-film-toggle]")) {
  const say = () => {
    b.setAttribute("aria-pressed", String(stopped));
    b.setAttribute("aria-label", stopped ? "Play the films" : "Pause the films");
  };
  b.addEventListener("click", () => { stopped = !stopped; films.forEach(play); say(); });
  say();
}

// ---- words
for (const el of all("[data-words]")) {
  const words = el.textContent.trim().split(/\s+/);
  el.replaceChildren(...words.flatMap((w, i) => {
    const s = document.createElement("span");
    s.textContent = w;
    s.style.setProperty("--i", (i / words.length).toFixed(3));
    return [s, " "];
  }));
}

for (const el of all("[data-each]")) [...el.children].forEach((c, i, { length }) => c.style.setProperty("--i", (i / Math.max(1, length - 1)).toFixed(3)));

// ---- a line as wide as its box
const fits = all("[data-fit]");
const fit = () => {
  for (const el of fits) {
    el.style.fontSize = "100px";
    const range = document.createRange();
    range.selectNodeContents(el);
    el.style.fontSize = `${(100 * el.clientWidth) / range.getBoundingClientRect().width * 0.995}px`;
  }
};
if (fits.length) {
  fit();
  document.fonts.ready.then(fit);
  let wide = innerWidth;
  addEventListener("resize", () => { if (innerWidth !== wide) { wide = innerWidth; fit(); } });
}

// ---- scroll
const clamp = (v) => Math.min(1, Math.max(0, v));
const scrolled = all("[data-scroll]").map((el) => ({ el, pin: el.dataset.scroll === "pin", last: -1, counts: [...el.querySelectorAll("[data-count]")].map((c) => [c, ...c.dataset.count.split(" ").map(Number)]) }));
const number = new Intl.NumberFormat(root.lang || "en");
function scroll() {
  waiting = false;
  const h = innerHeight;
  for (const s of scrolled) {
    const r = s.el.getBoundingClientRect();
    if (r.bottom < -h || r.top > 2 * h) continue;
    const p = still.matches ? 1 : clamp(s.pin ? -r.top / Math.max(1, r.height - h) : (h - r.top) / (h + r.height));
    if (Math.abs(p - s.last) < 0.0005) continue;
    s.last = p;
    s.el.style.setProperty("--p", p.toFixed(4));
    for (const [c, a, b] of s.counts) c.textContent = number.format(Math.round(a + (b - a) * clamp((p - 0.25) / 0.6)));
  }
}
let waiting = false;
const soon = () => { if (!waiting) { waiting = true; requestAnimationFrame(scroll); } };
addEventListener("scroll", soon, { passive: true });
addEventListener("resize", soon);
scroll();

// ---- what comes in
const inward = new IntersectionObserver((es) => {
  for (const e of es) if (e.isIntersecting) { e.target.classList.add("in"); inward.unobserve(e.target); }
}, { rootMargin: "0px 0px -12% 0px" });
all("[data-in]").forEach((el) => inward.observe(el));

// ---- the pointer
if (!still.matches && matchMedia("(hover: hover)").matches) {
  for (const el of all("[data-pointer]")) {
    let x = 0, y = 0, tx = 0, ty = 0, on = false;
    const step = () => {
      x += (tx - x) * 0.09;
      y += (ty - y) * 0.09;
      el.style.setProperty("--x", x.toFixed(4));
      el.style.setProperty("--y", y.toFixed(4));
      on = Math.abs(tx - x) + Math.abs(ty - y) > 0.001;
      if (on) requestAnimationFrame(step);
    };
    const go = (a, b) => { tx = a; ty = b; if (!on) { on = true; requestAnimationFrame(step); } };
    el.addEventListener("pointermove", (e) => {
      const r = el.getBoundingClientRect();
      go(((e.clientX - r.left) / r.width) * 2 - 1, ((e.clientY - r.top) / r.height) * 2 - 1);
    });
    el.addEventListener("pointerleave", () => go(0, 0));
  }
}
root.classList.add("ready");
