// A table's fields: what kind each is (from its hint, a small part of JSON
// Schema, else from the values it holds), how a value of it is shown, the
// editor it gets, and CSV in and out. No DOM state here beyond the
// editors it makes.
import { el } from "./ui.js";

/// The kinds of field, each with its hint (the schema that says it).
export const KINDS = {
  text: { label: "Text", icon: "Aa", schema: () => ({ type: "string" }) },
  number: { label: "Number", icon: "#", schema: () => ({ type: "number" }) },
  checkbox: { label: "Checkbox", icon: "✓", schema: () => ({ type: "boolean" }) },
  date: { label: "Date", icon: "▦", schema: () => ({ type: "string", format: "date" }) },
  datetime: { label: "Date and time", icon: "◷", schema: () => ({ type: "string", format: "date-time" }) },
  select: { label: "Single select", icon: "◉", schema: (o) => ({ enum: o ?? [] }) },
  multi: { label: "Multiple select", icon: "☰", schema: (o) => ({ type: "array", items: o ? { enum: o } : { type: "string" } }) },
  email: { label: "Email", icon: "@", schema: () => ({ type: "string", format: "email" }) },
  url: { label: "URL", icon: "↗", schema: () => ({ type: "string", format: "uri" }) },
  link: { label: "Link to records", icon: "⇢", schema: () => null },
  lookup: { label: "Look up (through a link)", icon: "⤷", schema: () => null },
  formula: { label: "Formula", icon: "ƒ", schema: () => null },
  auto: { label: "Record detail (made, changed, by, number)", icon: "№", schema: () => null },
  files: { label: "Files", icon: "⎘", schema: () => ({ type: "array", items: { type: "object" } }) },
  json: { label: "JSON", icon: "{}", schema: () => ({}) },
};

const DATE = /^\d{4}-\d{2}-\d{2}$/;

/// Who made or changed a record, as the store names them: a function, a
/// signed key, or a person signed in to the console.
function who(v) {
  const [, kind, name] = /^(fn|key|account):(.*)$/.exec(v) ?? [];
  if (kind === "fn") return el("span", { title: v }, `${name} (a function)`);
  if (kind === "key") return el("span", { title: v }, `${name} (a key)`);
  if (kind === "account") return el("span", { title: v }, `a person (${name.slice(0, 6)})`);
  return v;
}
const DATETIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:?\d{2})$/;
const URL_RE = /^https?:\/\/\S+$/i;
const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

/// A hint as a kind ({kind, options}), or null for one this page does
/// not draw (it is then judged by its values).
export function kindOfSchema(s) {
  if (!s || typeof s !== "object" || Array.isArray(s)) return null;
  if (Array.isArray(s.enum)) return { kind: "select", options: s.enum.map(String) };
  if (s.type === "array" && s.items?.type === "object") return { kind: "files" };
  if (s.type === "array") return { kind: "multi", options: Array.isArray(s.items?.enum) ? s.items.enum.map(String) : null };
  if (s.type === "boolean") return { kind: "checkbox" };
  if (s.type === "number" || s.type === "integer") return { kind: "number", integer: s.type === "integer" };
  if (s.type === "string") return { kind: { date: "date", "date-time": "datetime", email: "email", uri: "url", url: "url" }[s.format] ?? "text" };
  if (s.type === "object") return { kind: "json" };
  return null;
}

/// A field's kind from the values it holds: { kind, options, inferred }.
export function inferKind(values) {
  const vs = values.filter((v) => v !== undefined && v !== null);
  const k = (kind, extra = {}) => ({ kind, inferred: true, ...extra });
  if (!vs.length) return k("text");
  if (vs.every((v) => typeof v === "boolean")) return k("checkbox");
  if (vs.every((v) => typeof v === "number")) return k("number");
  if (vs.every((v) => typeof v === "string")) {
    if (vs.every((v) => DATE.test(v))) return k("date");
    if (vs.every((v) => DATETIME.test(v))) return k("datetime");
    if (vs.every((v) => URL_RE.test(v))) return k("url");
    if (vs.every((v) => EMAIL.test(v))) return k("email");
    // Values said again: offered as you type (a datalist), not imposed.
    const distinct = [...new Set(vs)];
    return k("text", distinct.length <= 40 && distinct.length < vs.length ? { suggest: distinct.sort() } : {});
  }
  if (vs.every(isFiles)) return k("files");
  if (vs.every((v) => Array.isArray(v) && v.every((e) => typeof e === "string"))) return k("multi", { options: [...new Set(vs.flat())].sort() });
  return k("json");
}

/// A field's attachments: [{id: "att...", filename, size, type}].
export const isFiles = (v) => Array.isArray(v) && v.length > 0 && v.every((a) => a && typeof a === "object" && typeof a.id === "string" && a.id.startsWith("att"));

/// A file's size, as people say it.
export const bytes = (n) => (n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${Math.round(n / 1024)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`);

/// The field's kind: its hint's, else its values'.
export function fieldKind(hint, values) {
  const h = kindOfSchema(hint);
  if (h) {
    if (h.kind === "multi" && !h.options) h.options = [...new Set(values.filter(Array.isArray).flat().map(String))].sort();
    return h;
  }
  return inferKind(values);
}

// --------------------------------------------------------------- show

/// A chip's hue from its text: the same value always the same colour.
export function hue(s) {
  let h = 0;
  for (const c of String(s)) h = (h * 31 + c.codePointAt(0)) >>> 0;
  return h % 360;
}
export const chip = (s) => el("span", { class: "chip", style: `--h:${hue(s)}` }, String(s));

const dateFmt = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
const timeFmt = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

export function showDate(v) {
  return DATE.test(v) ? dateFmt.format(new Date(`${v}T00:00:00Z`)) : String(v);
}

/// What a cell shows of value `v` of a field of kind `k`.
export function display(v, k) {
  if (k.kind === "checkbox" && (v === undefined || v === null || typeof v === "boolean")) return el("span", { class: `tick ${v === true ? "on" : ""}`, role: "img", "aria-label": v === true ? "checked" : "not checked" }, v === true ? "✓" : "");
  if (v === undefined || v === null) return "";
  switch (k.kind) {
    case "date":
      return typeof v === "string" ? showDate(v) : JSON.stringify(v);
    case "datetime": {
      const d = typeof v === "string" ? new Date(v) : null;
      return d && !Number.isNaN(d.getTime()) ? timeFmt.format(d) : JSON.stringify(v);
    }
    case "select":
      return typeof v === "string" ? chip(v) : JSON.stringify(v);
    case "multi":
      return Array.isArray(v) ? el("span", { class: "chips-in" }, ...v.map(chip)) : JSON.stringify(v);
    case "auto":
      if (typeof v === "string" && /By$/.test(k.auto)) return who(v);
    // falls through
    case "lookup":
    case "formula":
      return display(v, k.of ?? fieldKind(null, Array.isArray(v) ? v : [v]));
    case "link": {
      const ids = Array.isArray(v) ? v : [v];
      return el("span", { class: "chips-in" }, ...ids.map((id) => el("span", { class: "chip link", title: String(id) }, `⇢ ${k.labels?.get(id) ?? id}`)));
    }
    case "files":
      return Array.isArray(v) ? el("span", { class: "chips-in" }, ...v.map((a) => el("span", { class: "chip file", title: a?.size ? `${a.filename} · ${bytes(a.size)}` : null }, `⎘ ${a?.filename ?? "file"}`))) : JSON.stringify(v);
    case "url":
      return typeof v === "string" && URL_RE.test(v) ? el("a", { href: v, target: "_blank", rel: "noopener noreferrer", onclick: (e) => e.stopPropagation() }, v) : String(v);
    default:
      if (typeof v === "string") return v.length > 300 ? `${v.slice(0, 300)}…` : v.split("\n")[0] + (v.includes("\n") ? " …" : "");
      if (typeof v === "number" || typeof v === "boolean") return String(v);
      return short(JSON.stringify(v));
  }
}

const short = (s) => (s.length > 200 ? `${s.slice(0, 200)}…` : s);

/// A value as one line of text (copy, CSV, search).
export function asText(v) {
  if (v === undefined || v === null) return "";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  if (Array.isArray(v) && v.every((e) => typeof e === "string" || typeof e === "number")) return v.join(", ");
  if (isFiles(v)) return v.map((a) => a.filename).join(", ");
  return JSON.stringify(v);
}

/// Text typed or pasted as a value of kind `k` (null: emptied). Throws
/// with what is wrong.
export function parseText(s, k) {
  const t = String(s ?? "");
  if (t.trim() === "") return null;
  switch (k.kind) {
    case "number": {
      const n = Number(t.trim().replace(/[,\s](?=\d{3}\b)/g, ""));
      if (!Number.isFinite(n)) throw new Error(`${JSON.stringify(t)} is not a number`);
      if (k.integer && !Number.isInteger(n)) throw new Error(`${t} is not a whole number`);
      return n;
    }
    case "checkbox": {
      const b = truthy(t);
      if (b === null) throw new Error(`${JSON.stringify(t)} is not checked or unchecked (true, false, yes, no)`);
      return b;
    }
    case "date": {
      const d = toDate(t);
      if (!d) throw new Error(`${JSON.stringify(t)} is not a date (2026-12-31)`);
      return d;
    }
    case "datetime": {
      const d = new Date(t.trim());
      if (Number.isNaN(d.getTime())) throw new Error(`${JSON.stringify(t)} is not a date and time`);
      return d.toISOString();
    }
    case "files":
      throw new Error("a file is added from its cell, or the record's form");
    case "link": {
      const ids = t.split(/\s*[,;\n]\s*/).map((x) => x.trim()).filter(Boolean);
      return ids.length === 1 ? ids[0] : ids;
    }
    case "multi":
      return t.split(/\s*[,;\n]\s*/).map((x) => x.trim()).filter(Boolean);
    case "select":
      if (k.options?.length && !k.options.includes(t.trim())) throw new Error(`${JSON.stringify(t.trim())} is not one of ${k.options.join(", ")}`);
      return t.trim();
    case "json":
      try {
        return JSON.parse(t);
      } catch {
        return t;
      }
    default:
      return t;
  }
}

export function truthy(t) {
  const s = String(t).trim().toLowerCase();
  if (["true", "yes", "y", "1", "x", "checked", "✓", "on"].includes(s)) return true;
  if (["false", "no", "n", "0", "", "unchecked", "off"].includes(s)) return false;
  return null;
}

/// A date as YYYY-MM-DD: given so, or as a date the browser reads
/// unambiguously (2026-12-31T..., "Dec 31 2026").
function toDate(t) {
  const s = t.trim();
  if (DATE.test(s)) return s;
  if (/^\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4}$/.test(s)) return null; // 12/01/2026: which is the month?
  const d = new Date(s);
  if (Number.isNaN(d.getTime())) return null;
  return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 10);
}

// ------------------------------------------------------------- editors

/// An editor for a value of kind `k`: { node, get(), focus() }. `get`
/// gives the value (null: emptied) or throws. `big`: in the record's
/// form, where text gets more room. `commit` (in a cell) is called when
/// a choice made is the edit (a dropdown).
export function editor(k, v, { big = false, commit, id, fixed = false } = {}) {
  const input = (attrs) => el("input", { id, spellcheck: "false", ...attrs });
  switch (k.kind) {
    case "checkbox": {
      const c = input({ type: "checkbox" });
      c.checked = v === true;
      return { node: c, get: () => c.checked, focus: () => c.focus() };
    }
    case "number": {
      const n = input({ type: "text", inputmode: "decimal", value: v ?? "" });
      return { node: n, get: () => parseText(n.value, k), focus: () => n.focus() };
    }
    case "date": {
      const d = input({ type: "date", value: typeof v === "string" ? v : "" });
      return { node: d, get: () => (d.value ? d.value : null), focus: () => d.focus() };
    }
    case "datetime": {
      const local = (s) => {
        const t = new Date(s);
        return Number.isNaN(t.getTime()) ? "" : new Date(t.getTime() - t.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
      };
      const d = input({ type: "datetime-local", value: typeof v === "string" ? local(v) : "" });
      return { node: d, get: () => (d.value ? new Date(d.value).toISOString() : null), focus: () => d.focus() };
    }
    case "select": {
      const opts = [...(k.options ?? [])];
      if (typeof v === "string" && v && !opts.includes(v)) opts.push(v);
      const s = el("select", { id }, el("option", { value: "" }, "—"), ...opts.map((o) => el("option", { value: o, selected: o === v }, o)));
      if (commit) s.addEventListener("change", () => commit());
      return { node: s, get: () => s.value || null, focus: () => s.focus() };
    }
    case "multi": {
      const have = new Set(Array.isArray(v) ? v.map(String) : []);
      const opts = [...new Set([...(k.options ?? []), ...have])];
      const box = el("div", { class: "multi", id });
      const list = el("div", { class: "multi-opts" });
      const add = (o, on) => list.append(el("label", { class: "small opt" }, Object.assign(el("input", { type: "checkbox", value: o }), { checked: on }), chip(o)));
      for (const o of opts) add(o, have.has(o));
      const more = input({ type: "text", placeholder: "add an option, Enter", class: "small" });
      more.addEventListener("keydown", (e) => {
        if (e.key === "Enter" && more.value.trim()) {
          e.preventDefault();
          e.stopPropagation();
          add(more.value.trim(), true);
          more.value = "";
        }
      });
      box.append(list);
      if (!fixed) box.append(more);
      return {
        node: box,
        get: () => {
          const out = [...list.querySelectorAll("input:checked")].map((c) => c.value);
          if (more.value.trim()) out.push(more.value.trim());
          return out.length ? out : null;
        },
        focus: () => (list.querySelector("input") ?? more).focus(),
        multiline: true,
      };
    }
    case "json": {
      const t = el("textarea", { id, rows: big ? 6 : 4, spellcheck: "false" });
      t.value = v === undefined || v === null ? "" : typeof v === "string" ? v : JSON.stringify(v, null, 2);
      return { node: t, get: () => parseText(t.value, k), focus: () => t.focus(), multiline: true };
    }
    default: {
      const long = big || (typeof v === "string" && v.includes("\n"));
      const attrs = { type: k.kind === "email" ? "email" : "text", value: typeof v === "string" ? v : asText(v) };
      let n;
      if (long) {
        const lines = String(v ?? "").split("\n").length + Math.floor(String(v ?? "").length / 90);
        n = el("textarea", { id, rows: big ? Math.min(8, Math.max(1, lines)) : 4 });
        n.value = attrs.value;
      } else n = input(attrs);
      let list = null;
      if (k.suggest?.length) {
        list = el("datalist", { id: `dl-${Math.random().toString(36).slice(2)}` }, ...k.suggest.map((s) => el("option", { value: s })));
        n.setAttribute("list", list.id);
      }
      const node = list ? el("span", { class: "with-list" }, n, list) : n;
      return { node, get: () => (n.value === "" ? null : n.value), focus: () => n.focus(), field: n, multiline: long };
    }
  }
}

// ----------------------------------------------------------------- CSV

/// CSV (or TSV: the separator is guessed from the first line) as rows of
/// cells. Quotes as RFC 4180 has them; a BOM dropped.
export function parseCSV(text, sep) {
  const s = text.replace(/^\uFEFF/, "");
  if (!sep) {
    const first = s.slice(0, s.search(/\r?\n|$/));
    const count = (c) => first.split(c).length;
    sep = [",", "\t", ";"].sort((a, b) => count(b) - count(a))[0];
  }
  const rows = [];
  let row = [], cell = "", q = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (q) {
      if (c === '"') {
        if (s[i + 1] === '"') {
          cell += '"';
          i++;
        } else q = false;
      } else cell += c;
    } else if (c === '"' && cell === "") q = true;
    else if (c === sep) {
      row.push(cell);
      cell = "";
    } else if (c === "\n" || c === "\r") {
      if (c === "\r" && s[i + 1] === "\n") i++;
      row.push(cell);
      rows.push(row);
      row = [];
      cell = "";
    } else cell += c;
  }
  if (cell !== "" || row.length) {
    row.push(cell);
    rows.push(row);
  }
  return rows.filter((r) => r.some((c) => c !== ""));
}

const quote = (c) => (/[",\r\n]/.test(c) || /^\s|\s$/.test(c) ? `"${c.replace(/"/g, '""')}"` : c);
export const toCSV = (rows) => rows.map((r) => r.map((c) => quote(String(c))).join(",")).join("\r\n") + "\r\n";

/// A cell of text for a CSV that a spreadsheet will open: one that begins
/// as a formula does (=, +, -, @, a tab or a line's end) gets a ' before
/// it, so it opens as the text it is. What a form's visitor typed into a
/// record (=HYPERLINK(...), =cmd|...) is then never run on the desk of
/// whoever opens the export. For text only: a number's minus is a
/// number's. `csvTextBack` takes that ' off again (an export read back).
export const csvText = (s) => (/^'*[=+\-@\t\r]/.test(s) ? `'${s}` : s);
export const csvTextBack = (s) => (/^'+[=+\-@\t\r]/.test(s) ? s.slice(1) : s);

/// A CSV column's kind from its text.
export function inferText(cells) {
  const vs = cells.map((c) => c.trim()).filter(Boolean);
  if (!vs.length) return "text";
  if (vs.every((v) => /^-?(\d{1,3}(,\d{3})+|\d+)(\.\d+)?$/.test(v) && !/^0\d/.test(v))) return "number";
  if (vs.every((v) => /^(true|false|yes|no|checked|unchecked)$/i.test(v))) return "checkbox";
  if (vs.every((v) => DATE.test(v))) return "date";
  if (vs.every((v) => DATETIME.test(v))) return "datetime";
  if (vs.every((v) => URL_RE.test(v))) return "url";
  if (vs.every((v) => EMAIL.test(v))) return "email";
  const distinct = new Set(vs);
  if (vs.length >= 6 && distinct.size <= Math.max(3, Math.min(12, vs.length / 2)) && [...distinct].every((v) => v.length <= 40)) return "select";
  return "text";
}

/// A CSV header as a field's name the store takes: no '.', not '$...',
/// not AND, OR or NOT, at most 255 bytes, and not one taken.
export function fieldName(h, i, taken) {
  let n = h.trim().replace(/\./g, "_").replace(/^\$+/, "").replace(/\0/g, "");
  if (["AND", "OR", "NOT"].includes(n)) n = `${n} field`;
  if (!n) n = `Field ${i + 1}`;
  while (new TextEncoder().encode(n).length > 255) n = n.slice(0, -1);
  let out = n, k = 2;
  while (taken.has(out)) out = `${n} ${k++}`;
  taken.add(out);
  return out;
}
