// The clock of the night, which runs with the page as it is scrolled, and the
// plans' monthly and yearly prices.
const night = document.querySelector(".night");
const clock = night?.querySelector("[data-clock]");
const events = [...(night?.querySelectorAll("[data-time]") ?? [])];
// Minutes since noon, so that one in the morning comes after eleven at night.
const minutes = (t) => { const [h, m] = t.split(":").map(Number); return ((h + 12) % 24) * 60 + m; };
const at = events.map((e) => minutes(e.dataset.time));
if (at.length > 1) {
  let last = "";
  const tick = () => {
    const p = Number(night.style.getPropertyValue("--p")) * (at.length - 1);
    const i = Math.min(at.length - 2, Math.floor(p));
    const t = Math.round(at[i] + (at[i + 1] - at[i]) * (p - i)) + 720;
    const now = `${String(Math.floor(t / 60) % 24).padStart(2, "0")}:${String(t % 60).padStart(2, "0")}`;
    if (now === last) return;
    clock.textContent = last = now;
    events.forEach((e, k) => e.classList.toggle("now", k === Math.round(p)));
  };
  new MutationObserver(tick).observe(night, { attributes: true, attributeFilter: ["style"] });
  tick();
}

const plans = document.querySelector("[data-plans]");
for (const b of plans?.querySelectorAll("[data-per]") ?? []) {
  b.addEventListener("click", () => {
    for (const o of plans.querySelectorAll("[data-per]")) o.setAttribute("aria-pressed", String(o === b));
    for (const s of plans.querySelectorAll("[data-month]")) s.textContent = s.dataset[b.dataset.per];
  });
}
