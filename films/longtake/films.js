// The list of films: the one that is pointed at plays behind all of them. With
// no pointer on it (a phone, or while the page is scrolled) it is the one
// nearest the middle of the screen.
const part = document.querySelector("[data-films]");
const rows = [...(part?.querySelectorAll("li") ?? [])];
const films = [...(part?.querySelectorAll("video") ?? [])];
if (films.length) {
  const still = document.documentElement.classList.contains("still");
  let now = -1, over = null;
  const show = (i) => {
    if (i === now) return;
    now = i;
    rows.forEach((r, k) => r.classList.toggle("now", k === i));
    films.forEach((v, k) => {
      v.classList.toggle("now", k === i);
      v.dataset.film = k === i ? "" : "held";
      if (k !== i) v.pause();
      // What is paused for every film on the page stays paused for this one.
      else if (!still && document.querySelector("[data-film-toggle]")?.getAttribute("aria-pressed") !== "true") v.play().catch(() => {});
    });
  };
  const middle = () => {
    const y = innerHeight / 2;
    const far = rows.map((r) => { const b = r.getBoundingClientRect(); return Math.abs((b.top + b.bottom) / 2 - y); });
    return far.indexOf(Math.min(...far));
  };
  rows.forEach((r, i) => {
    r.addEventListener("pointermove", (e) => { if (e.pointerType === "mouse") { over = i; show(i); } });
    r.addEventListener("pointerleave", () => { over = null; });
    r.addEventListener("focusin", () => show(i));
  });
  let soon = false;
  addEventListener("scroll", () => {
    if (soon) return;
    soon = true;
    requestAnimationFrame(() => {
      soon = false;
      const b = part.getBoundingClientRect();
      if (b.bottom < 0 || b.top > innerHeight) { if (now !== -1) { films[now].pause(); now = -1; } return; }
      const under = over === null ? -1 : rows.findIndex((r) => r.matches(":hover"));
      show(under < 0 ? middle() : under);
    });
  }, { passive: true });
  rows[0].classList.add("now");
  films[0].classList.add("now");
}
