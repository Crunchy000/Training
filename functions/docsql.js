// SQL over documents: read-only SELECTs on one collection, made into
// SQLite SQL over the collection's table (_id, doc), as Atlas SQL makes
// them into an aggregation pipeline. A PROTOTYPE of the API Lab is
// building ("env.DOCS.sql" / "lab_db.docs_sql"): its names may change.
//
//   SELECT title, author.name, rating FROM books WHERE year >= ? ORDER BY rating DESC LIMIT 5
//   SELECT author, COUNT(*) AS n, AVG(rating) FROM books GROUP BY author HAVING n > 1
//   SELECT tag, COUNT(*) FROM books, UNNEST(tags) AS tag GROUP BY tag
//   DESCRIBE books          (the columns a sample of its documents has)
//   SHOW COLLECTIONS
//
// Columns are field paths (address.city, tags[0], "odd key"); `*` is the
// whole document. WHERE, GROUP BY with COUNT, SUM, AVG, MIN and MAX,
// HAVING, ORDER BY, LIMIT and OFFSET; UNNEST(path) gives a row for each of
// an array's elements ($unwind). No joins, and no writes: those go through
// the document API.

export class DocSqlError extends Error {
  constructor(message) { super(message); this.code = "LAB_DOC_SQL"; }
}
const fail = (m) => { throw new DocSqlError(m); };

const KEYWORDS = new Set("select distinct from where group by having order asc desc limit offset as and or not in is null like between true false unnest cross join describe show collections on inner left right full outer union insert update delete drop create alter replace with".split(" "));
const AGG = new Set(["count", "sum", "avg", "min", "max"]);
const FUNCS = { lower: "lower", upper: "upper", length: "length", abs: "abs", round: "round", coalesce: "coalesce", ifnull: "ifnull", substr: "substr", size: "json_array_length", typeof: "json_type" };

function tokens(src) {
  const out = [];
  const re = /\s+|--[^\n]*|(\d+\.?\d*(?:e[+-]?\d+)?)|('(?:[^']|'')*')|("(?:[^"]|"")*"|`[^`]*`)|([A-Za-z_][A-Za-z0-9_$]*)|(<=|>=|<>|!=|==|\|\||[-+*/%=<>(),.?\[\];])/gy;
  let m;
  while (re.lastIndex < src.length) {
    const at = re.lastIndex;
    if (!(m = re.exec(src))) fail(`can't read the SQL at "${src.slice(at, at + 12)}"`);
    if (m[1]) out.push({ t: "num", v: m[1] });
    else if (m[2]) out.push({ t: "str", v: m[2].slice(1, -1).replace(/''/g, "'") });
    else if (m[3]) out.push({ t: "id", v: m[3][0] === "`" ? m[3].slice(1, -1) : m[3].slice(1, -1).replace(/""/g, '"'), q: true });
    else if (m[4]) out.push(KEYWORDS.has(m[4].toLowerCase()) ? { t: "kw", v: m[4].toLowerCase() } : { t: "id", v: m[4] });
    else if (m[5]) out.push({ t: "op", v: m[5] });
  }
  while (out.length && out[out.length - 1].v === ";") out.pop();
  return out;
}

const q = (s) => `"${String(s).replace(/"/g, '""')}"`;
const jsonPath = (segs) => "'$" + segs.map((s) => (typeof s === "number" ? `[${s}]` : /^[A-Za-z_][A-Za-z0-9_]*$/.test(s) ? `.${s}` : `."${s.replace(/"/g, '\\"').replace(/'/g, "''")}"`)).join("") + "'";

// Parse `src`: { sql, params, json: [columns to decode] } for SQLite, or a
// { describe } / { show } for the platform to answer itself.
export function translate(src, params = []) {
  const ts = tokens(src);
  let i = 0;
  const peek = (o = 0) => ts[i + o];
  const is = (v, o = 0) => peek(o) && (peek(o).t === "kw" || peek(o).t === "op") && peek(o).v === v;
  const take = (v) => { if (!is(v)) fail(`expected ${v.toUpperCase()}${peek() ? ` at "${peek().v}"` : " at the end"}`); return ts[i++]; };
  const maybe = (v) => (is(v) ? ts[i++] : null);
  const ident = (what) => { const t = ts[i]; if (!t || t.t !== "id") fail(`expected ${what}${t ? ` at "${t.v}"` : " at the end"}`); i++; return t.v; };

  if (!ts.length) fail("no SQL");
  const first = peek();
  if (first.t === "kw" && first.v === "describe") { i++; const c = ident("a collection's name"); if (i < ts.length) fail("DESCRIBE takes one collection"); return { describe: c }; }
  if (first.t === "kw" && first.v === "show") { i++; take("collections"); return { show: true }; }
  if (first.t === "kw" && ["insert", "update", "delete", "drop", "create", "alter", "replace"].includes(first.v)) fail(`SQL over documents reads: ${first.v.toUpperCase()} is not here. Write through the document API (insert_one, update_one, ...).`);
  if (first.t === "kw" && first.v === "with") fail("WITH is not here: one SELECT on one collection");
  take("select");
  const distinct = !!maybe("distinct");

  // ---- expressions, parsed to trees and compiled once FROM is known --------
  const expr = () => or();
  const or = () => { let a = and(); while (maybe("or")) a = { k: "bin", op: "OR", a, b: and() }; return a; };
  const and = () => { let a = not(); while (maybe("and")) a = { k: "bin", op: "AND", a, b: not() }; return a; };
  const not = () => (maybe("not") ? { k: "not", a: not() } : cmp());
  function cmp() {
    const a = add();
    const t = peek();
    if (t && t.t === "op" && ["=", "==", "!=", "<>", "<", "<=", ">", ">="].includes(t.v)) { i++; return { k: "bin", op: t.v === "==" ? "=" : t.v === "!=" ? "<>" : t.v, a, b: add() }; }
    if (maybe("is")) { const n = !!maybe("not"); take("null"); return { k: "isnull", a, n }; }
    const n = is("not") && (is("in", 1) || is("like", 1) || is("between", 1)) ? !!i++ : false;
    if (maybe("in")) { take("("); const list = [expr()]; while (maybe(",")) list.push(expr()); take(")"); return { k: "in", a, list, n }; }
    if (maybe("like")) return { k: "like", a, b: add(), n };
    if (maybe("between")) { const lo = add(); take("and"); return { k: "between", a, lo, hi: add(), n }; }
    return a;
  }
  const add = () => { let a = mul(); for (let t; (t = peek()) && t.t === "op" && ["+", "-", "||"].includes(t.v);) { i++; a = { k: "bin", op: t.v, a, b: mul() }; } return a; };
  const mul = () => { let a = unary(); for (let t; (t = peek()) && t.t === "op" && ["*", "/", "%"].includes(t.v) && !(t.v === "*" && is(")", 1));) { i++; a = { k: "bin", op: t.v, a, b: unary() }; } return a; };
  const unary = () => (maybe("-") ? { k: "neg", a: unary() } : primary());
  let nparam = 0;
  function primary() {
    const t = peek();
    if (!t) fail("the SQL ends too soon");
    if (t.t === "num") { i++; return { k: "lit", v: Number(t.v) }; }
    if (t.t === "str") { i++; return { k: "lit", v: t.v }; }
    if (is("?")) { i++; return { k: "param", n: nparam++ }; }
    if (is("true") || is("false")) { i++; return { k: "lit", v: t.v === "true" }; }
    if (is("null")) { i++; return { k: "lit", v: null }; }
    if (is("(")) { i++; if (is("select")) fail("a subquery is not here: one SELECT on one collection"); const e = expr(); take(")"); return e; }
    if (t.t === "id" && !t.q && is("(", 1)) {
      const name = t.v.toLowerCase();
      i += 2;
      if (AGG.has(name)) {
        if (name === "count" && maybe("*")) { take(")"); return { k: "agg", f: "count", star: true }; }
        const d = !!maybe("distinct");
        const a = expr(); take(")");
        return { k: "agg", f: name, a, d };
      }
      if (!FUNCS[name]) fail(`${t.v}() is not a function here (there are ${[...AGG, ...Object.keys(FUNCS)].join(", ")})`);
      const args = [];
      if (!is(")")) { args.push(expr()); while (maybe(",")) args.push(expr()); }
      take(")");
      return { k: "fn", f: name, args };
    }
    if (t.t === "id") return path();
    fail(`unexpected "${t.v}"`);
  }
  function path() {
    const segs = [ident("a field")];
    for (;;) {
      if (is(".")) { i++; segs.push(ident("a field after the dot")); continue; }
      if (is("[")) { i++; const n = peek(); if (!n || n.t !== "num" || !/^\d+$/.test(n.v)) fail("an array index is a whole number, as in tags[0]"); i++; take("]"); segs.push(Number(n.v)); continue; }
      return { k: "path", segs };
    }
  }

  // SELECT list
  const items = [];
  if (maybe("*")) items.push({ star: true });
  else do { const e = expr(); let as = null; if (maybe("as")) as = ident("a name after AS"); else if (peek()?.t === "id") as = ident("a name"); items.push({ e, as }); } while (maybe(","));

  // FROM
  take("from");
  if (is("(")) fail("a subquery is not here: one SELECT on one collection");
  const coll = ident("a collection's name");
  let alias = coll;
  if (maybe("as")) alias = ident("a name after AS"); else if (peek()?.t === "id") alias = ident("a name");
  const unnests = [];
  for (;;) {
    if (maybe(",")) { /* UNNEST next */ } else if (is("cross") && is("join", 1)) { i += 2; } else if (is("join") || is("inner") || is("left") || is("right") || is("full")) fail("joins are not here: SQL over documents reads one collection (keep related data in the same document, or use a SQLite database)");
    else break;
    take("unnest"); take("("); const p = path(); take(")");
    maybe("as");
    unnests.push({ p, as: ident("a name for UNNEST's elements") });
  }
  const where = maybe("where") ? expr() : null;
  let group = [];
  if (maybe("group")) { take("by"); group = [expr()]; while (maybe(",")) group.push(expr()); }
  const having = maybe("having") ? expr() : null;
  const order = [];
  if (maybe("order")) { take("by"); do { const e = expr(); const d = maybe("desc") ? "DESC" : (maybe("asc"), "ASC"); order.push({ e, d }); } while (maybe(",")); }
  let limit = null, offset = null;
  if (maybe("limit")) { limit = expr(); if (maybe("offset")) offset = expr(); else if (maybe(",")) { offset = limit; limit = expr(); } }
  if (i < ts.length) { const t = peek(); if (t.v === "union") fail("UNION is not here: one SELECT on one collection"); fail(`unexpected "${t.v}"`); }
  if (nparam !== params.length) fail(`the SQL has ${nparam} ? and ${params.length} value${params.length === 1 ? "" : "s"} were bound`);

  // ---- compile ----------------------------------------------------------------
  const T = q(alias), outNames = new Set(items.filter((x) => x.as).map((x) => x.as));
  const unnestOf = new Map();
  const base = (segs, inOrderBy) => {
    // A path's root: the collection (by name or alias), an UNNEST's
    // element, an output column's name (ORDER BY, HAVING), or the document.
    if (segs.length > 1 && (segs[0] === alias || segs[0] === coll) && !unnestOf.has(segs[0])) segs = segs.slice(1);
    if (unnestOf.has(segs[0])) { const u = q(segs[0]); return segs.length === 1 ? `${u}.value` : `json_extract(${u}.value, ${jsonPath(segs.slice(1))})`; }
    if (inOrderBy && segs.length === 1 && outNames.has(segs[0])) return q(segs[0]);
    if (segs.length === 1 && segs[0] === "_id") return `${T}._id`;
    return `json_extract(${T}.doc, ${jsonPath(segs)})`;
  };
  const sqlParams = [];
  const c = (n, ob = false) => {
    switch (n.k) {
      case "lit": return n.v === null ? "NULL" : typeof n.v === "boolean" ? (n.v ? "1" : "0") : typeof n.v === "number" ? String(n.v) : `'${n.v.replace(/'/g, "''")}'`;
      case "param": sqlParams.push(params[n.n]); return "?";
      case "path": return base(n.segs, ob);
      case "bin": return `(${c(n.a, ob)} ${n.op} ${c(n.b, ob)})`;
      case "not": return `(NOT ${c(n.a, ob)})`;
      case "neg": return `(-${c(n.a, ob)})`;
      case "isnull": return `(${c(n.a, ob)} IS ${n.n ? "NOT " : ""}NULL)`;
      case "in": return `(${c(n.a, ob)} ${n.n ? "NOT " : ""}IN (${n.list.map((x) => c(x, ob)).join(", ")}))`;
      case "like": return `(${c(n.a, ob)} ${n.n ? "NOT " : ""}LIKE ${c(n.b, ob)})`;
      case "between": return `(${c(n.a, ob)} ${n.n ? "NOT " : ""}BETWEEN ${c(n.lo, ob)} AND ${c(n.hi, ob)})`;
      case "agg": return n.star ? "count(*)" : `${n.f}(${n.d ? "DISTINCT " : ""}${c(n.a, ob)})`;
      case "fn": return `${FUNCS[n.f]}(${n.args.map((x) => c(x, ob)).join(", ")})`;
    }
  };
  const label = (n) => {
    switch (n.k) {
      case "path": return n.segs.map((s, k) => (typeof s === "number" ? `[${s}]` : k ? `.${s}` : s)).join("");
      case "agg": return n.star ? "COUNT(*)" : `${n.f.toUpperCase()}(${n.d ? "DISTINCT " : ""}${label(n.a)})`;
      case "fn": return `${n.f.toUpperCase()}(${n.args.map(label).join(", ")})`;
      case "lit": return JSON.stringify(n.v);
      default: return "?column?";
    }
  };
  const hasAgg = (n) => n && (n.k === "agg" || ["a", "b", "lo", "hi"].some((k) => hasAgg(n[k])) || (n.list ?? n.args ?? []).some(hasAgg));
  if (where && hasAgg(where)) fail("an aggregate (COUNT, SUM, ...) is not allowed in WHERE: use HAVING");

  let from = `${q(coll)} AS ${T}`;
  for (const u of unnests) {
    const segs = u.p.segs;
    let src;
    if (unnestOf.has(segs[0])) src = `${q(segs[0])}.value${segs.length > 1 ? `, ${jsonPath(segs.slice(1))}` : ""}`;
    else src = `${T}.doc, ${jsonPath(segs[0] === alias || segs[0] === coll ? segs.slice(1) : segs)}`;
    from += `, json_each(${src}) AS ${q(u.as)}`;
    unnestOf.set(u.as, true);
  }
  const json = [], names = [];
  const select = items.map((it, k) => {
    if (it.star) { json.push(k); names.push("*"); return `json_patch(json_object('_id', ${T}._id), ${T}.doc) AS "*"`; }
    const name = it.as ?? label(it.e);
    names.push(name);
    // A field's value (string, number, object, list) comes back as JSON and
    // is decoded, so a document's lists and objects stay lists and objects.
    if (it.e.k === "path") { json.push(k); return `json_quote(${c(it.e)}) AS ${q(name)}`; }
    return `${c(it.e)} AS ${q(name)}`;
  });
  let sql = `SELECT ${distinct ? "DISTINCT " : ""}${select.join(", ")} FROM ${from}`;
  if (where) sql += ` WHERE ${c(where)}`;
  if (group.length) sql += ` GROUP BY ${group.map((g) => c(g)).join(", ")}`;
  if (having) sql += ` HAVING ${c(having, true)}`;
  if (order.length) sql += ` ORDER BY ${order.map((o) => `${c(o.e, true)} ${o.d}`).join(", ")}`;
  if (limit) sql += ` LIMIT ${c(limit)}`;
  if (offset) sql += ` OFFSET ${c(offset)}`;
  return { sql, params: sqlParams, json, names, coll };
}

// Answer a SQL-over-documents call on a sql.js database `db`, with
// `run(db, sql, params)` -> { columns, rows }. `made` gets the SQL it ran.
export function runDocSql(db, src, params, run, made) {
  const isColl = (c) => db.exec(`SELECT count(*) FROM pragma_table_info('${c.replace(/'/g, "''")}') WHERE name IN ('_id', 'doc')`)[0].values[0][0] === 2;
  const t = translate(src, params);
  if (t.show) {
    const sql = "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name";
    made.push([sql, []]);
    const names = (db.exec(sql)[0]?.values ?? []).map((r) => r[0]).filter(isColl);
    return { columns: ["collection"], rows: names.map((n) => [n]), changes: 0, last_row_id: 0 };
  }
  const coll = t.describe ?? t.coll;
  if (!isColl(coll)) fail(`there is no collection ${coll} in this database (a collection is made by its first document)`);
  if (t.describe) {
    // Atlas infers a collection's schema by sampling it: so here, from the
    // first 100 documents, each field path's JSON types and how many have it.
    const sql = `SELECT doc FROM ${q(coll)} LIMIT 100`;
    made.push([sql, []]);
    const docs = (db.exec(sql)[0]?.values ?? []).map((r) => JSON.parse(r[0]));
    const seen = new Map([["_id", { types: new Set(["id"]), n: docs.length }]]);
    const typeOf = (v) => (v === null ? "null" : Array.isArray(v) ? "array" : typeof v === "number" ? (Number.isInteger(v) ? "integer" : "real") : typeof v === "boolean" ? "boolean" : typeof v === "string" ? "text" : "object");
    const walk = (o, pre) => { for (const [k, v] of Object.entries(o)) { const p = pre ? `${pre}.${k}` : k; const s = seen.get(p) ?? { types: new Set(), n: 0 }; s.types.add(typeOf(v)); s.n++; seen.set(p, s); if (typeOf(v) === "object") walk(v, p); } };
    for (const d of docs) walk(d, "");
    return { columns: ["column", "types", "in"], rows: [...seen].map(([p, s]) => [p, [...s.types].join(" | "), `${s.n} of ${docs.length}`]), changes: 0, last_row_id: 0 };
  }
  made.push([t.sql, t.params]);
  const r = run(db, t.sql, t.params);
  const rows = r.rows.map((row) => row.map((v, k) => (t.json.includes(k) && typeof v === "string" ? JSON.parse(v) : v)));
  return { columns: t.names, rows, changes: 0, last_row_id: 0 };
}
