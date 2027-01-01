// The gradient chooser: a button in the corner, and a panel with every
// gradient of gradients.js, the five forms of light.js, a dark page or a light
// one, and two or three colours of one's own. It is there if the Home record
// has VisitorsMayChoose ticked; what it writes, chosen.js reads.
import gradients from "./gradients.js";
import { palette } from "./colour.js";
import { FORMS } from "./light.js";

const root = document.documentElement;
if (root.dataset.choose === "all") {
  const el = (tag, set = {}, ...inner) => { const e = document.createElement(tag); for (const [k, v] of Object.entries(set)) k === "onclick" ? (e.onclick = v) : e.setAttribute(k, v); e.append(...inner); return e; };
  const [firstClass, firstForm] = root.dataset.first.split("|"), of = (c) => /(?:^| )g-([^ ]+)/.exec(c)?.[1];
  const names = new Map(gradients.map(([name, slug]) => [slug, name])), title = (s) => s[0].toUpperCase() + s.slice(1);
  let own = root.dataset.own?.split(",").map((c) => "#" + c) ?? null;

  const ground = () => (root.classList.contains("light") ? "light" : "dark");
  const words = () => new URLSearchParams({ g: own ? own.map((c) => c.slice(1)).join(",") : of(root.className), form: root.dataset.form, ground: ground() }).toString().replaceAll("%2C", ",");
  const keep = () => {
    history.replaceState(null, "", "#" + words());
    try { localStorage.setItem("gradient:" + root.dataset.name, words()); } catch {}
    show();
  };
  const paint = () => {
    for (const k of [...root.style]) if (k.startsWith("--")) root.style.removeProperty(k);
    if (!own) return;
    for (const [k, v] of Object.entries(palette(own))) root.style.setProperty(`--${k}`, v);
    root.style.setProperty("--g", `linear-gradient(120deg, ${own.join(", ")})`);
  };
  const take = (slug) => { own = null; paint(); root.className = root.className.replace(/(^| )g-[^ ]+/, " g-" + slug).trim(); keep(); };

  // ---- the panel
  const swatches = gradients.map(([name, slug, family]) => { const b = el("button", { type: "button", class: `swatch g-${slug}`, "data-family": family }, el("i"), el("span", {}, name)); b.onclick = () => take(slug); b.slug = slug; return b; });
  const grid = el("div", { class: "swatches" }, ...swatches), none = el("p", { class: "none", hidden: "" }, "No gradient has that name.");
  const find = el("input", { type: "search", placeholder: "Find by name", "aria-label": "Find a gradient by name" });
  const families = ["All", ...new Set(["Pink", "Red", "Yellow", "Green", "Blue", "Violet", "Grey"])].map((f) => { const b = el("button", { type: "button", "aria-pressed": String(f === "All"), "data-tint": f }, f); b.onclick = () => { families.forEach((x) => x.setAttribute("aria-pressed", String(x === b))); sift(); }; return b; });
  const sift = () => {
    const f = families.find((b) => b.getAttribute("aria-pressed") === "true").textContent, q = find.value.trim().toLowerCase(); let n = 0;
    for (const s of swatches) { s.hidden = (f !== "All" && s.dataset.family !== f) || !s.textContent.toLowerCase().includes(q); n += !s.hidden; }
    none.hidden = n > 0;
  };
  find.oninput = sift;
  const forms = FORMS.map((f) => { const b = el("button", { type: "button", "data-of": f }, title(f)); b.onclick = () => { root.dataset.form = f; keep(); }; return b; });
  const grounds = ["dark", "light"].map((g) => { const b = el("button", { type: "button", "data-of": g }, title(g)); b.onclick = () => { root.classList.remove("dark", "light"); root.classList.add(g); keep(); }; return b; });
  const inputs = [0, 1, 2].map((i) => { const c = el("input", { type: "color", "aria-label": `Colour ${i + 1}` }); c.oninput = () => { own = inputs.map((x) => x.value); paint(); keep(); }; return c; });
  const said = el("p", { class: "said", role: "status" });
  const copy = async (text, what) => { try { await navigator.clipboard.writeText(text); said.textContent = `${what} copied`; } catch { said.textContent = text; } };
  const act = (label, run) => el("button", { type: "button", onclick: run }, label);
  const css = () => getComputedStyle(root).getPropertyValue("--g").trim();
  const shut = el("button", { type: "button", class: "shut", "aria-label": "Close" });
  const panel = el("div", { class: "chooser", id: "chooser", role: "dialog", "aria-label": "Choose a gradient", hidden: "" },
    el("div", { class: "bar" }, el("h2", {}, "Gradient"), el("div", { class: "pick", role: "group", "aria-label": "Page" }, ...grounds), shut),
    el("div", { class: "pick", role: "group", "aria-label": "Form" }, ...forms),
    el("div", { class: "tints", role: "group", "aria-label": "Colour" }, ...families), find,
    el("div", { class: "scroll", tabindex: "-1" }, grid, none),
    el("div", { class: "own" }, el("span", {}, "Your own"), ...inputs),
    el("div", { class: "acts" }, act("Shuffle", () => take(swatches[Math.floor(Math.random() * swatches.length)].slug)), act("Copy link", () => copy(location.href.split("#")[0] + "#" + words(), "Link")), act("Copy CSS", () => copy(`background: ${css()};`, "CSS")), act("Reset", () => { own = null; paint(); root.className = firstClass + (root.classList.contains("js") ? " js" : "") + (root.classList.contains("still") ? " still" : ""); root.dataset.form = firstForm; keep(); history.replaceState(null, "", location.pathname); try { localStorage.removeItem("gradient:" + root.dataset.name); } catch {} })), said);
  const name = el("span"), open = el("button", { type: "button", class: "choose", "aria-expanded": "false", "aria-controls": "chooser" }, el("i"), name);
  const toggle = (want) => { panel.hidden = !want; open.setAttribute("aria-expanded", String(want)); root.classList.toggle("choosing", want); if (want) { shut.focus({ preventScroll: true }); swatches.find((s) => s.getAttribute("aria-pressed") === "true")?.scrollIntoView({ block: "center" }); } else open.focus({ preventScroll: true }); };
  open.onclick = () => toggle(panel.hidden);
  shut.onclick = () => toggle(false);
  panel.addEventListener("keydown", (e) => { if (e.key === "Escape") toggle(false); });

  function show() {
    const slug = own ? null : of(root.className);
    name.textContent = own ? "Your own" : names.get(slug) ?? "Gradient";
    for (const s of swatches) s.setAttribute("aria-pressed", String(s.slug === slug));
    for (const b of forms) b.setAttribute("aria-pressed", String(b.dataset.of === root.dataset.form));
    for (const b of grounds) b.setAttribute("aria-pressed", String(b.dataset.of === ground()));
    const stops = own ?? css().match(/#[0-9a-f]{3,6}\b/gi) ?? ["#888888"], long = (c) => (c.length === 4 ? "#" + [...c.slice(1)].map((x) => x + x).join("") : c);
    const by = stops.map(long), pick = [by[0], by[by.length >> 1], by[by.length - 1]];
    inputs.forEach((x, i) => { if (document.activeElement !== x) x.value = pick[i]; });
    said.textContent = "";
  }
  if (own) paint();
  document.body.append(panel, open);
  show();
  addEventListener("hashchange", () => { if (location.hash.includes("g=")) location.reload(); });
}
