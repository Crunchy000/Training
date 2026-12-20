// The lab's shell commands, in JavaScript: the usual coreutils (and a
// ripgrep-style `rg`, also as `grep`) over a disk (vfs.js). They behave
// like the GNU ones for the options listed in HELP; anything else is an
// error that says so.
//
//   runApplet(argv, { stdin, disk, env }) -> { code, stdout, stderr, disk }
//
// Relative paths are from env.PWD (or /).
import { Fs, norm, baseOf, E } from "./vfs.js";

const enc = new TextEncoder(), dec = new TextDecoder();

export const APPLETS = "base64 basename cat comm cp cut date dirname echo env expr factor false fold grep head ls mkdir mv nl od paste printf pwd rg rm rmdir seq sleep sort tac tail tee touch tr true uname uniq wc yes".split(" ");

const ERRS = { [E.NOENT]: "No such file or directory", [E.NOTDIR]: "Not a directory", [E.ISDIR]: "Is a directory", [E.EXIST]: "File exists", [E.NOSPC]: "No space left on device", [E.FBIG]: "File too large", [E.NOTEMPTY]: "Directory not empty", [E.INVAL]: "Invalid argument" };
class Fail extends Error { constructor(msg, code = 1) { super(msg); this.code = code; } }

// Split argv into flags and operands. `spec` lists the options that take a
// value ("n", "d", ...); clustered short flags (-rf) are split. A number
// alone (-5) is given as { num }.
function opts(args, spec = "", { numeric = false } = {}) {
  const f = {}, rest = [];
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === "--") { rest.push(...args.slice(i + 1)); break; }
    if (a.startsWith("--") && a.length > 2) {
      const [k, v] = a.slice(2).split(/=(.*)/s);
      f[k] = v ?? (spec.includes(`[${k}]`) ? args[++i] : true);
      continue;
    }
    if (a.startsWith("-") && a.length > 1) {
      if (numeric && /^-\d+$/.test(a)) { f.num = a.slice(1); continue; }
      for (let j = 1; j < a.length; j++) {
        const c = a[j];
        if (spec.includes(c)) { f[c] = a.slice(j + 1) || args[++i]; break; }
        f[c] = true;
      }
      continue;
    }
    rest.push(a);
  }
  return [f, rest];
}
const lines = (t) => { const l = t.split("\n"); if (l[l.length - 1] === "") l.pop(); return l; };
const unlines = (l) => (l.length ? l.join("\n") + "\n" : "");

// printf-style formatting, shared by printf and echo -e.
function escapes(s, { octal0 = false } = {}) {
  return s.replace(/\\(0[0-7]{0,3}|[0-7]{1,3}|x[0-9a-fA-F]{1,2}|.)/gs, (m, c) => {
    if (/^x/.test(c)) return String.fromCharCode(parseInt(c.slice(1), 16));
    if (/^[0-7]/.test(c)) { if (octal0 && c[0] !== "0") return m; return String.fromCharCode(parseInt(c, 8)); }
    return { n: "\n", t: "\t", r: "\r", "\\": "\\", a: "\x07", b: "\b", f: "\f", v: "\v", e: "\x1b", c: "\0STOP" }[c] ?? m;
  });
}
function printf(fmt, args) {
  let out = "", i = 0;
  const one = () => fmt.replace(/%([-+ #0]*)(\d+|\*)?(?:\.(\d+))?([sdiouxXfeEgGcb%])/g, (m, fl, w, p, t) => {
    if (t === "%") return "%";
    if (w === "*") w = args[i++];
    let a = args[i++] ?? "", s;
    if (t === "s") s = p != null ? String(a).slice(0, +p) : String(a);
    else if (t === "b") s = escapes(String(a));
    else if (t === "c") s = String(a)[0] ?? "";
    else if ("diouxX".includes(t)) {
      const n = Number.parseInt(a === "" ? "0" : a, /^0x/i.test(a) ? 16 : 10) || 0;
      s = t === "o" ? n.toString(8) : t === "x" ? n.toString(16) : t === "X" ? n.toString(16).toUpperCase() : String(Math.trunc(n));
      if (fl.includes("+") && n >= 0 && "di".includes(t)) s = "+" + s;
    } else {
      const n = Number(a || 0), d = p != null ? +p : 6;
      s = t === "f" ? n.toFixed(d) : t.toLowerCase() === "e" ? n.toExponential(d) : String(+n.toPrecision(d || 1));
      if (t === "E" || t === "G") s = s.toUpperCase();
    }
    if (w && s.length < +w) s = fl.includes("-") ? s.padEnd(+w) : s.padStart(+w, fl.includes("0") && !"sc".includes(t) ? "0" : " ");
    return s;
  });
  do { out += escapes(one()); } while (i > 0 && i < args.length);
  const stop = out.indexOf("\0STOP");
  return stop >= 0 ? out.slice(0, stop) : out;
}

function strftime(fmt, d, utc) {
  const g = (k) => d[`get${utc ? "UTC" : ""}${k}`]();
  const p = (n, w = 2) => String(n).padStart(w, "0");
  const days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"], mons = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  return fmt.replace(/%([a-zA-Z%])/g, (m, c) => ({
    Y: g("FullYear"), m: p(g("Month") + 1), d: p(g("Date")), e: String(g("Date")).padStart(2), H: p(g("Hours")), M: p(g("Minutes")), S: p(g("Seconds")),
    a: days[g("Day")], b: mons[g("Month")], h: mons[g("Month")], y: p(g("FullYear") % 100), j: p(Math.floor((d - new Date(d.getFullYear(), 0, 0)) / 864e5), 3),
    s: Math.floor(d / 1000), Z: utc ? "UTC" : "", z: "+0000", F: `${g("FullYear")}-${p(g("Month") + 1)}-${p(g("Date"))}`, T: `${p(g("Hours"))}:${p(g("Minutes"))}:${p(g("Seconds"))}`,
    n: "\n", t: "\t", "%": "%", N: p(g("Milliseconds") * 1e6, 9),
  })[c] ?? m);
}

// tr's sets: ranges (a-z), escapes, and [:classes:].
function trSet(s) {
  s = escapes(s).replace(/\[:(\w+):\]/g, (m, c) => ({ lower: "a-z", upper: "A-Z", digit: "0-9", alpha: "a-zA-Z", alnum: "a-zA-Z0-9", space: " \t\n\r\f\v", blank: " \t", punct: "!-/:-@[-`{-~" })[c] ?? m);
  const out = [];
  for (let i = 0; i < s.length; i++) {
    if (s[i + 1] === "-" && i + 2 < s.length) { for (let c = s.charCodeAt(i); c <= s.charCodeAt(i + 2); c++) out.push(String.fromCharCode(c)); i += 2; }
    else out.push(s[i]);
  }
  return out;
}

// The commands. Each gets (args, ctx) and returns stdout as a string or
// bytes; ctx.err(msg) adds a line to stderr and sets the exit code to 1.
const CMDS = {
  true: () => "",
  false: (a, c) => { c.code = 1; return ""; },
  pwd: (a, c) => c.cwd + "\n",
  echo(a) {
    let n = false, e = false, i = 0;
    for (; i < a.length && /^-[neE]+$/.test(a[i]); i++) { if (a[i].includes("n")) n = true; if (a[i].includes("e")) e = true; if (a[i].includes("E")) e = false; }
    let s = a.slice(i).join(" ");
    if (e) { s = escapes(s, { octal0: true }); const k = s.indexOf("\0STOP"); if (k >= 0) return s.slice(0, k); }
    return n ? s : s + "\n";
  },
  printf(a) { if (!a.length) throw new Fail("printf: missing operand"); return printf(a[0], a.slice(1)); },
  yes(a) { const l = (a.length ? a.join(" ") : "y") + "\n"; return l.repeat(Math.ceil(65536 / l.length)); },
  env: (a, c) => Object.entries(c.env).map(([k, v]) => `${k}=${v}\n`).join(""),
  basename(a) {
    const [f, r] = opts(a, "s");
    if (!r.length) throw new Fail("basename: missing operand");
    let b = r[0].replace(/\/+$/, "").split("/").pop() || "/";
    const suf = f.s ?? r[1];
    if (suf && b !== suf && b.endsWith(suf)) b = b.slice(0, -suf.length);
    return b + "\n";
  },
  dirname(a) {
    if (!a.length) throw new Fail("dirname: missing operand");
    return a.map((p) => { const s = p.replace(/\/+$/, ""); const i = s.lastIndexOf("/"); return (i < 0 ? "." : s.slice(0, i).replace(/\/+$/, "") || "/") + "\n"; }).join("");
  },
  uname(a) {
    const [f] = opts(a);
    const v = { s: "Linux", n: "lab", r: "6.12.0-lab", v: "#1 SMP lab", m: "wasm32", o: "GNU/Linux" };
    if (f.a) return `${v.s} ${v.n} ${v.r} ${v.v} ${v.m} ${v.o}\n`;
    const keys = "snrvmo".split("").filter((k) => f[k]);
    return (keys.length ? keys.map((k) => v[k]) : [v.s]).join(" ") + "\n";
  },
  date(a) {
    const [f, r] = opts(a, "d");
    const d = f.d ? new Date(f.d) : new Date();
    if (Number.isNaN(+d)) throw new Fail(`date: invalid date '${f.d}'`);
    const fmt = r.find((x) => x.startsWith("+"));
    return strftime(fmt ? fmt.slice(1) : "%a %b %e %H:%M:%S UTC %Y", d, true) + "\n";
  },
  async sleep(a) {
    const s = a.reduce((t, x) => { const m = /^(\d*\.?\d+)([smhd]?)$/.exec(x); if (!m) throw new Fail(`sleep: invalid time interval '${x}'`); return t + +m[1] * { "": 1, s: 1, m: 60, h: 3600, d: 86400 }[m[2]]; }, 0);
    if (!a.length) throw new Fail("sleep: missing operand");
    await new Promise((r) => setTimeout(r, s * 1000));
    return "";
  },
  seq(a) {
    const n = a.filter((x) => !/^-[^\d.]/.test(x)).map(Number);
    const sep = (() => { const i = a.indexOf("-s"); return i >= 0 ? escapes(a[i + 1]) : "\n"; })();
    const nums = a.indexOf("-s") >= 0 ? a.filter((x, i) => i !== a.indexOf("-s") && i !== a.indexOf("-s") + 1).map(Number) : n;
    if (!nums.length || nums.some(Number.isNaN)) throw new Fail("seq: missing operand");
    const [first, inc, last] = nums.length === 1 ? [1, 1, nums[0]] : nums.length === 2 ? [nums[0], 1, nums[1]] : nums;
    if (!inc) throw new Fail("seq: invalid Zero increment value: '0'");
    const out = [];
    for (let x = first; inc > 0 ? x <= last : x >= last; x += inc) { out.push(String(+x.toFixed(10))); if (out.length > 1e6) break; }
    return out.length ? out.join(sep) + "\n" : "";
  },
  expr(a) {
    if (!a.length) throw new Fail("expr: missing operand", 2);
    const t = [...a];
    const num = (x) => { if (!/^-?\d+$/.test(x)) throw new Fail("expr: non-integer argument", 2); return BigInt(x); };
    for (const ops of [["*", "/", "%"], ["+", "-"], ["<", "<=", "=", "==", "!=", ">=", ">"], ["&"], ["|"]]) {
      for (let i = 1; i < t.length - 1; i++) {
        if (!ops.includes(t[i])) continue;
        const [x, o, y] = [t[i - 1], t[i], t[i + 1]];
        let v;
        if (o === "*") v = num(x) * num(y); else if (o === "/") { if (num(y) === 0n) throw new Fail("expr: division by zero", 2); v = num(x) / num(y); } else if (o === "%") v = num(x) % num(y);
        else if (o === "+") v = num(x) + num(y); else if (o === "-") v = num(x) - num(y);
        else if (o === "&") v = x !== "" && x !== "0" && y !== "" && y !== "0" ? x : 0;
        else if (o === "|") v = x !== "" && x !== "0" ? x : y !== "" && y !== "0" ? y : 0;
        else { const both = /^-?\d+$/.test(x) && /^-?\d+$/.test(y); const c = both ? (BigInt(x) < BigInt(y) ? -1 : BigInt(x) > BigInt(y) ? 1 : 0) : x < y ? -1 : x > y ? 1 : 0; v = { "<": c < 0, "<=": c <= 0, "=": c === 0, "==": c === 0, "!=": c !== 0, ">=": c >= 0, ">": c > 0 }[o] ? 1 : 0; }
        t.splice(i - 1, 3, String(v)); i--;
      }
    }
    const r = t.join(" ");
    return { out: r + "\n", code: r === "0" || r === "" ? 1 : 0 };
  },
  factor(a, c) {
    const nums = a.length ? a : lines(c.text()).join(" ").split(/\s+/).filter(Boolean);
    return nums.map((x) => {
      if (!/^\d+$/.test(x)) { c.err(`factor: '${x}' is not a valid positive integer`); return ""; }
      let n = BigInt(x); const f = [];
      for (let p = 2n; p * p <= n; p += p === 2n ? 1n : 2n) while (n % p === 0n) { f.push(p); n /= p; }
      if (n > 1n) f.push(n);
      return `${x}:${f.map((p) => " " + p).join("")}\n`;
    }).join("");
  },
  cat(a, c) {
    const [f, r] = opts(a);
    let t = r.length ? r.map((p) => c.input(p)) : [c.stdin];
    let out = c.concat(t.filter(Boolean));
    if (f.n) { let k = 0; out = enc.encode(lines(dec.decode(out)).map((l) => `${String(++k).padStart(6)}\t${l}\n`).join("")); }
    return out;
  },
  tac: (a, c) => unlines(lines(c.texts(a)).reverse()),
  nl: (a, c) => { let k = 0; return unlines(lines(c.texts(a)).map((l) => (l.trim() ? `${String(++k).padStart(6)}\t${l}` : l))); },
  head(a, c) {
    const [f, r] = opts(a, "nc", { numeric: true });
    if (f.c) return c.bytes(r).subarray(0, +f.c);
    const n = +(f.n ?? f.num ?? 10);
    const l = lines(c.texts(r));
    return unlines(n < 0 ? l.slice(0, n) : l.slice(0, n));
  },
  tail(a, c) {
    const [f, r] = opts(a, "nc", { numeric: true });
    if (f.c) return c.bytes(r).slice(-f.c);
    const spec = String(f.n ?? f.num ?? 10), l = lines(c.texts(r));
    return unlines(spec.startsWith("+") ? l.slice(+spec.slice(1) - 1) : l.slice(-Math.abs(+spec) || l.length));
  },
  wc(a, c) {
    const [f, r] = opts(a);
    const any = f.l || f.w || f.c || f.m;
    const count = (b) => { const t = dec.decode(b); return [f.l || !any ? (t.match(/\n/g) ?? []).length : null, f.w || !any ? t.split(/\s+/).filter(Boolean).length : null, f.c || f.m || !any ? (f.m ? [...t].length : b.length) : null].filter((x) => x !== null); };
    if (!r.length) { const v = count(c.stdin); return (v.length === 1 ? String(v[0]) : v.map((x) => String(x).padStart(7)).join(" ")) + "\n"; }
    const rows = [], tot = [];
    for (const p of r) { const b = c.input(p); if (!b) continue; const v = count(b); v.forEach((x, i) => (tot[i] = (tot[i] ?? 0) + x)); rows.push([v, p]); }
    if (rows.length > 1) rows.push([tot, "total"]);
    const w = Math.max(1, ...rows.flatMap(([v]) => v.map((x) => String(x).length)));
    return rows.map(([v, p]) => `${v.map((x) => String(x).padStart(w)).join(" ")} ${p}\n`).join("");
  },
  sort(a, c) {
    const [f, r] = opts(a, "tk");
    let l = lines(c.texts(r));
    const key = (s) => { if (!f.k) return s; const k = parseInt(f.k, 10) - 1; const parts = f.t ? s.split(f.t) : s.trim().split(/\s+/); return parts.slice(k).join(f.t ?? " "); };
    const cmp = f.n ? (x, y) => (parseFloat(key(x)) || 0) - (parseFloat(key(y)) || 0) || (x < y ? -1 : x > y ? 1 : 0) : (x, y) => { const p = f.f ? key(x).toLowerCase() : key(x), q = f.f ? key(y).toLowerCase() : key(y); return p < q ? -1 : p > q ? 1 : 0; };
    l.sort(cmp);
    if (f.r) l.reverse();
    if (f.u) l = l.filter((x, i) => i === 0 || cmp(x, l[i - 1]) !== 0);
    return unlines(l);
  },
  uniq(a, c) {
    const [f, r] = opts(a);
    const l = lines(c.texts(r.slice(0, 1))), groups = [];
    for (const x of l) { const k = f.i ? x.toLowerCase() : x; if (groups.length && groups[groups.length - 1].k === k) groups[groups.length - 1].n++; else groups.push({ k, x, n: 1 }); }
    return unlines(groups.filter((g) => (f.d ? g.n > 1 : f.u ? g.n === 1 : true)).map((g) => (f.c ? `${String(g.n).padStart(7)} ${g.x}` : g.x)));
  },
  tr(a, c) {
    const [f, r] = opts(a);
    const t = dec.decode(c.stdin);
    let s1 = trSet(r[0] ?? "");
    if (f.c) { const set = new Set(s1); return [...t].map((ch) => (set.has(ch) ? ch : f.d ? "" : (trSet(r[1] ?? "").pop() ?? ch))).join(""); }
    if (f.d) { const set = new Set(s1); let o = [...t].filter((ch) => !set.has(ch)).join(""); if (f.s && r[1]) { const sq = new Set(trSet(r[1])); o = o.replace(/(.)\1+/gs, (m, ch) => (sq.has(ch) ? ch : m)); } return o; }
    if (f.s && r.length === 1) { const set = new Set(s1); return t.replace(/(.)\1+/gs, (m, ch) => (set.has(ch) ? ch : m)); }
    const s2 = trSet(r[1] ?? "");
    if (!s2.length) throw new Fail("tr: missing operand after set 1");
    const map = new Map(s1.map((ch, i) => [ch, s2[Math.min(i, s2.length - 1)]]));
    let o = [...t].map((ch) => map.get(ch) ?? ch).join("");
    if (f.s) { const sq = new Set(s2); o = o.replace(/(.)\1+/gs, (m, ch) => (sq.has(ch) ? ch : m)); }
    return o;
  },
  cut(a, c) {
    const [f, r] = opts(a, "dfcb");
    const ranges = (spec) => spec.split(",").map((p) => { const [x, y] = p.includes("-") ? p.split("-") : [p, p]; return [x ? +x : 1, y === "" ? Infinity : +y]; });
    const pick = (n, rs) => rs.some(([x, y]) => n >= x && n <= y);
    const l = lines(c.texts(r));
    if (f.f) { const d = f.d ?? "\t", rs = ranges(f.f); return unlines(l.map((x) => (x.includes(d) ? x.split(d).filter((_, i) => pick(i + 1, rs)).join(d) : f.s ? null : x)).filter((x) => x !== null)); }
    if (f.c || f.b) { const rs = ranges(f.c ?? f.b); return unlines(l.map((x) => [...x].filter((_, i) => pick(i + 1, rs)).join(""))); }
    throw new Fail("cut: you must specify a list of bytes, characters, or fields");
  },
  fold(a, c) {
    const [f, r] = opts(a, "w");
    const w = +(f.w ?? 80);
    return lines(c.texts(r)).map((l) => { const out = []; for (let i = 0; i < l.length || i === 0; i += w) out.push(l.slice(i, i + w)); return out.join("\n") + "\n"; }).join("");
  },
  paste(a, c) {
    const [f, r] = opts(a, "d");
    const d = escapes(f.d ?? "\t");
    const cols = r.map((p) => lines(p === "-" ? dec.decode(c.stdin) : dec.decode(c.input(p) ?? new Uint8Array())));
    if (f.s) return cols.map((l) => l.join(d) + "\n").join("");
    const n = Math.max(0, ...cols.map((l) => l.length));
    return Array.from({ length: n }, (_, i) => cols.map((l) => l[i] ?? "").join(d) + "\n").join("");
  },
  comm(a, c) {
    const [f, r] = opts(a);
    if (r.length !== 2) throw new Fail("comm: missing operand");
    const [x, y] = r.map((p) => lines(dec.decode(c.input(p) ?? new Uint8Array())));
    const out = []; let i = 0, j = 0;
    const col = (k, s) => { if (f[k]) return; const lead = ["1", "2", "3"].slice(0, +k - 1).filter((q) => !f[q]).length; out.push("\t".repeat(lead) + s); };
    while (i < x.length || j < y.length) {
      if (j >= y.length || (i < x.length && x[i] < y[j])) col("1", x[i++]);
      else if (i >= x.length || y[j] < x[i]) col("2", y[j++]);
      else { col("3", x[i]); i++; j++; }
    }
    return unlines(out);
  },
  base64(a, c) {
    const [f, r] = opts(a, "w");
    const b = c.bytes(r);
    if (f.d) { try { const s = atob(dec.decode(b).replace(/\s+/g, "")); return Uint8Array.from(s, (ch) => ch.charCodeAt(0)); } catch { throw new Fail("base64: invalid input"); } }
    let s = ""; for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
    const e = btoa(s), w = f.w === undefined ? 76 : +f.w;
    return (w ? e.match(new RegExp(`.{1,${w}}`, "g")) ?? [""] : [e]).join("\n") + "\n";
  },
  od(a, c) {
    const [f, r] = opts(a, "At");
    const b = c.bytes(r);
    const hex = f.x || /x/.test(f.t ?? ""), chr = f.c || f.t === "c";
    const base = f.A === "x" ? 16 : f.A === "d" ? 10 : 8, addr = (n) => (f.A === "n" ? "" : n.toString(base).padStart(7, "0"));
    const out = [];
    for (let o = 0; o < b.length; o += 16) {
      const row = [...b.subarray(o, o + 16)];
      const cells = chr ? row.map((x) => ({ 0: "\\0", 7: "\\a", 8: "\\b", 9: "\\t", 10: "\\n", 11: "\\v", 12: "\\f", 13: "\\r" })[x] ?? (x >= 32 && x < 127 ? String.fromCharCode(x) : x.toString(8).padStart(3, "0"))).map((s) => s.padStart(4))
        : hex ? row.map((x) => " " + x.toString(16).padStart(2, "0")) : (() => { const w = []; for (let i = 0; i < row.length; i += 2) w.push(" " + ((row[i + 1] ?? 0) * 256 + row[i]).toString(8).padStart(6, "0")); return w; })();
      out.push(addr(o) + cells.join(""));
    }
    if (f.A !== "n") out.push(addr(b.length));
    return unlines(out);
  },
  tee(a, c) {
    const [f, r] = opts(a);
    for (const p of r) c.writeFile(p, c.stdin, f.a);
    return c.stdin;
  },
  touch(a, c) {
    const [, r] = opts(a, "dtr");
    if (!r.length) throw new Fail("touch: missing file operand");
    for (const p of r) { const n = c.path(p); if (!c.fs.get(n)) c.writeFile(p, new Uint8Array(), false, "touch: cannot touch"); }
    return "";
  },
  mkdir(a, c) {
    const [f, r] = opts(a, "m");
    if (!r.length) throw new Fail("mkdir: missing operand");
    for (const p of r) { const e = c.fs.mkdir(c.path(p), !!(f.p || f.parents)); if (e) c.err(`mkdir: cannot create directory '${p}': ${ERRS[e]}`); }
    return "";
  },
  rmdir(a, c) {
    const [f, r] = opts(a);
    for (const p of r) {
      const n = c.path(p);
      if (!c.fs.isDir(n)) { c.err(`rmdir: failed to remove '${p}': ${c.fs.get(n) ? "Not a directory" : "No such file or directory"}`); continue; }
      const e = c.fs.remove(n, { dir: true });
      if (e) c.err(`rmdir: failed to remove '${p}': ${ERRS[e]}`);
      if (!e && f.p) for (let d = n; d.includes("/");) { d = d.slice(0, d.lastIndexOf("/")); if (c.fs.remove(d, { dir: true })) break; }
    }
    return "";
  },
  rm(a, c) {
    const [f, r] = opts(a);
    const rec = f.r || f.R || f.recursive, force = f.f || f.force;
    if (!r.length && !force) throw new Fail("rm: missing operand");
    for (const p of r) {
      const n = c.path(p), e = c.fs.get(n);
      if (!n) { c.err("rm: it is dangerous to operate recursively on '/'"); continue; }
      if (!e) { if (!force) c.err(`rm: cannot remove '${p}': No such file or directory`); continue; }
      if (e.dir && !rec && !f.d) { c.err(`rm: cannot remove '${p}': Is a directory`); continue; }
      const err = c.fs.remove(n, { recursive: !!rec, dir: !!f.d });
      if (err) c.err(`rm: cannot remove '${p}': ${ERRS[err]}`);
    }
    return "";
  },
  cp(a, c) { return copyMove(a, c, false); },
  mv(a, c) { return copyMove(a, c, true); },
  ls(a, c) {
    const [f, r] = opts(a);
    const all = f.a, almost = f.A, long = f.l, slash = f.p || f.F, rec = f.R, dirOnly = f.d;
    const show = (n) => (all ? [".", "..", ...c.fs.list(n)] : c.fs.list(n).filter((x) => almost || !x.startsWith(".")));
    const decorate = (name, full) => name + (slash && c.fs.isDir(full) ? "/" : "");
    const longRow = (name, full) => { const e = c.fs.get(full) ?? { dir: true }; return `${e.dir ? "drwxr-xr-x" : "-rw-r--r--"} 1 root root ${String(e.dir ? 4096 : e.data.length).padStart(8)} Jan  1 00:00 ${decorate(name, full)}`; };
    const row = (name, full) => (long ? longRow(name, full) : decorate(name, full));
    const join = (d, x) => (x === "." ? d : x === ".." ? d.split("/").slice(0, -1).join("/") : d ? `${d}/${x}` : x);
    const targets = r.length ? r : ["."];
    const files = [], dirs = [];
    for (const p of targets) {
      const n = c.path(p), e = c.fs.get(n);
      if (!e) { c.err(`ls: cannot access '${p}': No such file or directory`); c.code = 2; continue; }
      if (e.dir && !dirOnly) dirs.push([p, n]); else files.push(row(p, n));
    }
    const out = [...files];
    const many = targets.length > 1 || rec;
    const section = (label, n) => {
      if (out.length) out.push("");
      if (many) out.push(`${label}:`);
      const kids = show(n);
      if (long) out.push(`total ${kids.length * 4}`);
      for (const k of kids) out.push(row(k, join(n, k)));
      if (rec) for (const k of kids) if (k !== "." && k !== ".." && c.fs.isDir(join(n, k))) section(label === "/" ? `/${k}` : `${label.replace(/\/$/, "")}/${k}`, join(n, k));
    };
    for (const [p, n] of dirs) section(p, n);
    return unlines(out);
  },
  grep: (a, c) => search(a, c, "grep"),
  rg: (a, c) => search(a, c, "rg"),
};

function copyMove(a, c, move) {
  const name = move ? "mv" : "cp";
  const [f, r] = opts(a, "t");
  const rec = move || f.r || f.R || f.a || f.recursive;
  if (r.length < (f.t ? 1 : 2)) throw new Fail(`${name}: missing file operand`);
  const dest = f.t ?? r.pop(), srcs = r, dn = c.path(dest);
  const intoDir = c.fs.isDir(dn);
  if (srcs.length > 1 && !intoDir) throw new Fail(`${name}: target '${dest}' is not a directory`);
  for (const s of srcs) {
    const sn = c.path(s), e = c.fs.get(sn);
    if (!e) { c.err(`${name}: cannot stat '${s}': No such file or directory`); continue; }
    const to = intoDir ? (dn ? `${dn}/${baseOf(sn)}` : baseOf(sn)) : dn;
    if (to === sn) { c.err(`${name}: '${s}' and '${dest}' are the same file`); continue; }
    if (e.dir) {
      if (!rec) { c.err(`cp: -r not specified; omitting directory '${s}'`); continue; }
      if (to.startsWith(sn + "/")) { c.err(`${name}: cannot copy a directory, '${s}', into itself`); continue; }
      let err = c.fs.mkdir(to, true);
      for (const k of c.fs.walk(sn)) { if (err) break; const x = c.fs.get(`${sn}/${k}`); err = x.dir ? c.fs.mkdir(`${to}/${k}`, true) : c.fs.write(`${to}/${k}`, x.data); }
      if (err) { c.err(`${name}: cannot create '${dest}': ${ERRS[err]}`); continue; }
    } else {
      if (c.fs.isDir(to)) { c.err(`${name}: cannot overwrite directory '${dest}' with non-directory`); continue; }
      const err = c.fs.write(to, e.data);
      if (err) { c.err(`${name}: cannot create regular file '${dest}': ${ERRS[err]}`); continue; }
    }
    if (move) c.fs.remove(sn, { recursive: true });
  }
  return "";
}

// grep and rg: a regular expression over files (rg: directories too,
// recursively, and the current directory when stdin is empty).
function search(a, c, who) {
  const [f, r] = opts(a, "eAmt", {});
  const pat = f.e ?? r.shift();
  if (pat === undefined) throw new Fail(`${who}: no pattern given`, 2);
  let re;
  try { re = new RegExp(f.F ? pat.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") : who === "grep" && !f.E ? pat.replace(/\\([(){}|+?])/g, "$1") : pat, f.i ? "i" : ""); } catch (e) { throw new Fail(`${who}: invalid pattern: ${e.message}`, 2); }
  const word = f.w ? new RegExp(`(^|\\W)(?:${re.source})($|\\W)`, re.flags) : re;
  const test = (l) => word.test(l) !== !!f.v;
  let paths = r;
  const recurse = who === "rg" || f.r || f.R;
  if (!paths.length && who === "rg" && !c.stdin.length) paths = ["."];
  const sources = [];
  if (!paths.length) sources.push([null, c.stdin]);
  for (const p of paths) {
    const n = c.path(p), e = c.fs.get(n);
    if (!e) { c.err(`${who}: ${p}: No such file or directory`); c.code = 2; continue; }
    if (e.dir) {
      if (!recurse) { c.err(`grep: ${p}: Is a directory`); continue; }
      for (const k of c.fs.walk(n)) { const x = c.fs.get(n ? `${n}/${k}` : k); if (!x.dir && !(who === "rg" && k.split("/").some((s) => s.startsWith(".")))) sources.push([p === "." && who === "rg" ? k : `${p.replace(/\/$/, "")}/${k}`, x.data]); }
    } else sources.push([p, e.data]);
  }
  const multi = sources.length > 1 || (recurse && paths.some((p) => c.fs.isDir(c.path(p))));
  const out = [];
  let found = false;
  for (const [name, data] of sources) {
    if (data.includes(0) && who === "rg") continue;
    const l = lines(dec.decode(data));
    const hits = [];
    l.forEach((x, i) => { if (test(x)) hits.push([i + 1, x]); });
    if (hits.length) found = true;
    if (f.q) continue;
    if (f.l) { if (hits.length) out.push(name ?? "(standard input)"); continue; }
    if (f.c) { out.push(multi && name ? `${name}:${hits.length}` : String(hits.length)); continue; }
    const pre = (n) => (multi && name ? `${name}:` : "") + (f.n || (who === "rg" && multi) ? `${n}:` : "");
    for (const [n, x] of hits.slice(0, f.m ? +f.m : undefined)) out.push(f.o ? (x.match(new RegExp(re.source, re.flags + "g")) ?? []).map((m) => pre(n) + m).join("\n") : pre(n) + x);
  }
  if (!found && c.code === 0) c.code = 1;
  return unlines(out);
}

// Run one command. stdin: bytes. disk: a disk image. env: { PWD, ... }.
export async function runApplet(argv, { stdin = new Uint8Array(), disk = null, env = {} } = {}) {
  const name = String(argv[0]).split("/").pop();
  const fs = new Fs(disk);
  const cwd = env.PWD || "/";
  const errs = [];
  const c = {
    fs, env, cwd, stdin, code: 0,
    err(msg) { errs.push(msg); c.code = c.code || 1; },
    path: (p) => norm(p, cwd),
    // A file's bytes ("-" is stdin), or null after an error.
    input(p) {
      if (p === "-") return stdin;
      const n = norm(p, cwd), e = fs.get(n);
      if (!e) { c.err(`${name}: ${p}: No such file or directory`); return null; }
      if (e.dir) { c.err(`${name}: ${p}: Is a directory`); return null; }
      return e.data;
    },
    concat(bs) { const b = new Uint8Array(bs.reduce((s, x) => s + x.length, 0)); let o = 0; for (const x of bs) { b.set(x, o); o += x.length; } return b; },
    bytes: (ps) => (ps.length ? c.concat(ps.map((p) => c.input(p)).filter(Boolean)) : stdin),
    texts: (ps) => dec.decode(c.bytes(ps)),
    text: () => dec.decode(stdin),
    writeFile(p, data, append, what = `${name}`) { const e = fs.write(norm(p, cwd), data, append); if (e) c.err(`${what} '${p}': ${ERRS[e]}`); },
  };
  const cmd = CMDS[name];
  if (!cmd) return { code: 127, stdout: new Uint8Array(), stderr: enc.encode(`${name}: command not found\n`), disk };
  let out;
  try {
    out = await cmd(argv.slice(1).map(String), c);
    if (out && typeof out === "object" && !(out instanceof Uint8Array)) { c.code = c.code || out.code; out = out.out; }
  } catch (e) {
    if (!(e instanceof Fail)) throw e;
    errs.push(e.message); c.code = e.code;
    out = "";
  }
  const stdout = typeof out === "string" ? enc.encode(out) : out ?? new Uint8Array();
  const stderr = enc.encode(errs.map((m) => m + "\n").join(""));
  return { code: c.code, stdout, stderr, disk: fs.toDisk() };
}
