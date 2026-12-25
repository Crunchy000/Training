// What every part of the page draws with.

export const $ = (id) => document.getElementById(id);

export function say(node, text, kind = "") {
  node.textContent = text;
  node.className = `msg ${kind}`;
}

export function errText(e) {
  let s = e.message ?? String(e);
  if (e.hint) s += ` (${e.hint})`;
  if (e.code) s += ` [${e.code}]`;
  return s;
}

/// An element: attributes (class, on*, the rest set as given; false and
/// null left out) and children.
export function el(tag, attrs = {}, ...kids) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") n.className = v;
    else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
    else if (v !== undefined && v !== null && v !== false) n.setAttribute(k, v === true ? "" : v);
  }
  for (const c of kids) if (c !== null && c !== undefined && c !== false) n.append(c);
  return n;
}

// ------------------------------------------------------------ popovers

let open = null;

/// A small panel under `anchor` (a button, a cell), closed by a click
/// outside it or Escape; `onclose` then runs. One at a time.
export function popover(anchor, body, { onclose, cls = "", width } = {}) {
  closePopover();
  const p = el("div", { class: `pop ${cls}`, role: "dialog" }, body);
  document.body.append(p);
  if (width) p.style.width = `${width}px`;
  // Placed below its anchor, or above if there is no room below, and
  // placed again when it grows (a field's options shown, say), so that
  // all of it stays on the screen.
  let r = anchor.getBoundingClientRect();
  const place = () => {
    // An anchor drawn again since is gone: where it was will do.
    if (anchor.isConnected) r = anchor.getBoundingClientRect();
    const w = p.offsetWidth, h = p.offsetHeight;
    const left = Math.min(r.left, window.innerWidth - w - 8);
    let top = r.bottom + 4;
    if (top + h > window.innerHeight - 8) top = r.top - h - 4 > 8 ? r.top - h - 4 : window.innerHeight - h - 8;
    p.style.left = `${Math.max(8, left)}px`;
    p.style.top = `${Math.max(8, top)}px`;
  };
  place();
  const grew = new ResizeObserver(place);
  grew.observe(p);
  const away = (e) => {
    if (!p.contains(e.target) && !anchor.contains(e.target)) closePopover();
  };
  const esc = (e) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      closePopover();
      anchor.focus?.();
    }
  };
  // Listened for after this click is done; not at all if it closed first.
  let shut = false;
  setTimeout(() => shut || document.addEventListener("mousedown", away, true));
  p.addEventListener("keydown", esc);
  open = { p, done: () => {
    shut = true;
    grew.disconnect();
    document.removeEventListener("mousedown", away, true);
    p.remove();
    onclose?.();
  } };
  const f = p.querySelector("input,select,textarea,button");
  f?.focus();
  return p;
}

export function closePopover() {
  const o = open;
  open = null;
  o?.done();
}
