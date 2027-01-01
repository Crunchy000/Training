// How the page moves: the wheel scrolls it smoothly, and the edges of what
// slides over the light (.wave: the page over the first screen, and off the
// last one) are waves, higher the faster the page goes. Nothing here is
// needed: with no script the page scrolls as any other, and the waves are
// still curves.
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;

// ---- the wheel. (Keys, the scroll bar, a finger and a link to a place in the
// page are the browser's own, and are left to it.)
let to = scrollY, at = scrollY, set = -1, rolling = false, speed = 0;
const step = (then) => (now) => {
  const dt = Math.min(0.05, (now - then) / 1000), was = at;
  at += (to - at) * (1 - Math.exp(-dt * 8));
  if (Math.abs(to - at) < 0.4) at = to;
  set = at;
  scrollTo({ top: at, behavior: "instant" });
  speed = (at - was) / dt;
  if (at === to) { rolling = false; return; }
  requestAnimationFrame(step(now));
};
if (!still) {
  addEventListener("wheel", (e) => {
    if (e.ctrlKey || e.shiftKey || e.defaultPrevented || Math.abs(e.deltaX) > Math.abs(e.deltaY) || e.target.closest?.(".chooser")) return;
    e.preventDefault();
    const by = e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * innerHeight : e.deltaY;
    to = Math.max(0, Math.min(document.documentElement.scrollHeight - innerHeight, to + by));
    if (!rolling) { rolling = true; at = scrollY; requestAnimationFrame(step(performance.now())); }
  }, { passive: false });
  // (Scrolled by something else: go on from where that left it.)
  addEventListener("scroll", () => { if (Math.abs(scrollY - set) > 2) { to = at = scrollY; } }, { passive: true });
}

// ---- the waves
const waves = [...document.querySelectorAll(".wave path")].map((path, i) => ({ path, i, on: false }));
if (waves.length && !still) {
  const seen = new IntersectionObserver((list) => { for (const e of list) waves.find((w) => w.path.parentElement === e.target).on = e.isIntersecting; });
  for (const w of waves) seen.observe(w.path.parentElement);
  let last = performance.now(), y = scrollY, high = 0.5, phase = 0;
  const frame = (now) => {
    requestAnimationFrame(frame);
    const dt = Math.min(0.05, (now - last) / 1000); last = now;
    const v = rolling ? speed : (scrollY - y) / Math.max(dt, 0.001); y = scrollY;
    high += (Math.min(1, 0.45 + Math.abs(v) / 2600) - high) * Math.min(1, dt * 4);
    phase += dt * 0.5 + (v * dt) / 520;
    for (const w of waves) {
      if (!w.on) continue;
      let d = "M0 100";
      for (let k = 0; k <= 40; k++) {
        const x = k / 40, h = 50 - 50 * high * (0.68 * Math.sin(x * 5.4 + phase + w.i * 2) + 0.32 * Math.sin(x * 12.5 - phase * 1.4));
        d += `L${k * 25} ${h.toFixed(1)}`;
      }
      w.path.setAttribute("d", d + "L1000 100Z");
    }
  };
  requestAnimationFrame(frame);
}
