// SQL over documents: read-only SELECTs on one collection, in the shape
// of Lemmas's (Lemmas PR 396, a PREVIEW: its bindings aren't wired yet):
//
//   env.DOCS.sql('SELECT city, COUNT(*) AS n FROM users WHERE age > ? GROUP BY city ORDER BY n DESC LIMIT 10', [30], { scan: false })
//     -> { columns, rows, plan }
//
// Nested fields are written in double quotes: "address.city". There are
// = != < <= > >= IN, IS NULL, AND, OR and NOT; COUNT, SUM, AVG, MIN and
// MAX with GROUP BY; ORDER BY, LIMIT and OFFSET. No joins, no writes. A
// query no index can answer fails with the code "scan" unless it passes
// scan: true (a plain LIMIT with no WHERE, ORDER BY or GROUP BY is not a
// scan; OR is not served by an index yet). `plan` says how it ran:
// IXSCAN(year), RANGE(_id) or COLLSCAN.
//
// Here each query is made into SQLite over the collection's table (_id,
// doc), using the indexes create_index made, and SQLite's own plan says
// whether an index answers it.

export class DocSqlError extends Error {
  constructor(message, code = "invalid") { super(message); this.code = code; }
}
const fail = (m) => { throw new DocSqlError(m); };
const notHere = (what) => fail(`${what} is not in SQL over documents (yet)`);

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
    else if (m[3]) out.push({ t: "id", v: m[3][0] === "`" ? m[3].slice(1, -1) : m[3].slice(1, -1).replace(/""/g, '"'), q: true });  // "address.city": a path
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
  if (first.t === "kw" && (first.v === "describe" || first.v === "show")) notHere(first.v.toUpperCase());
  if (first.t === "kw" && ["insert", "update", "delete", "drop", "create", "alter", "replace"].includes(first.v)) fail(`SQL over documents reads: ${first.v.toUpperCase()} is not here. Write through the document API (insert_one, update_one, ...).`);
  if (first.t === "kw" && first.v === "with") fail("WITH is not here: one SELECT on one collection");
  take("select");
  if (is("distinct")) notHere("DISTINCT");
  const distinct = false;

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
    if (is("like")) notHere("LIKE");
    if (is("between")) notHere("BETWEEN");
    return a;
  }
  const add = () => { const a = unary(); const t = peek(); if (t && t.t === "op" && ["+", "-", "||", "*", "/", "%"].includes(t.v) && !(t.v === "*" && is(")", 1))) notHere("Arithmetic"); return a; };
  const unary = () => (maybe("-") ? (peek()?.t === "num" ? { k: "lit", v: -Number(ts[i++].v) } : notHere("Arithmetic")) : primary());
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
        if (is("distinct")) notHere("DISTINCT");
        const d = false;
        const a = expr(); take(")");
        return { k: "agg", f: name, a, d };
      }
      fail(`${t.v}() is not here: the functions are ${[...AGG].map((x) => x.toUpperCase()).join(", ")}`);
      const args = [];
      if (!is(")")) { args.push(expr()); while (maybe(",")) args.push(expr()); }
      take(")");
      return { k: "fn", f: name, args };
    }
    if (t.t === "id") return path();
    fail(`unexpected "${t.v}"`);
  }
  function path() {
    const t0 = peek();
    const segs = t0.q ? (i++, t0.v.split(".")) : [ident("a field")];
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
    if (is("unnest")) notHere("UNNEST");
    take("unnest"); take("("); const p = path(); take(")");
    maybe("as");
    unnests.push({ p, as: ident("a name for UNNEST's elements") });
  }
  const where = maybe("where") ? expr() : null;
  let group = [];
  if (maybe("group")) { take("by"); group = [expr()]; while (maybe(",")) group.push(expr()); }
  if (is("having")) notHere("HAVING");
  const having = null;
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
  const hasOr = (n) => !!n && ((n.k === "bin" && n.op === "OR") || ["a", "b"].some((k) => hasOr(n[k])));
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
  return { sql, params: sqlParams, json, names, coll, plain: !where && !order.length && !group.length, or: hasOr(where) };
}

// Answer a SQL-over-documents call on a sql.js database `db`, with
// `run(db, sql, params)` -> { columns, rows }: { columns, rows, plan }.
// `made` gets the SQL it ran.
export function runDocSql(db, src, params, scan, run, made) {
  if (!Array.isArray(params)) fail("the values are a list: sql(text, [values], { scan })");
  const t = translate(src, params);
  const there = db.exec(`SELECT count(*) FROM pragma_table_info('${t.coll.replace(/'/g, "''")}') WHERE name IN ('_id', 'doc')`)[0].values[0][0] === 2;
  if (!there) fail(`there is no collection ${t.coll} in this database (a collection is made by its first document)`);
  // How SQLite would run it: an index (or _id) answers it, or every
  // document is read.
  const steps = db.exec(`EXPLAIN QUERY PLAN ${t.sql}`, t.params.map((v) => (v === true ? 1 : v === false ? 0 : v)))[0]?.values.map((r) => String(r[3])) ?? [];
  const ix = steps.map((d) => /USING (?:COVERING )?INDEX "?[^.\s"]+\.([^\s"]+)"?/.exec(d)).find(Boolean);
  const byId = steps.some((d) => /USING (?:INTEGER )?PRIMARY KEY|sqlite_autoindex/.test(d));
  const plan = ix ? `IXSCAN(${ix[1].replace(/_-?1(?=_|$)/g, "").replace(/_/g, ", ")})` : byId ? "RANGE(_id)" : "COLLSCAN";
  if (plan === "COLLSCAN" && !t.plain && !scan) {
    throw new DocSqlError(`no index answers this query, so it would read every document of ${t.coll}: make an index (create_index) for the fields it filters or sorts on, or pass scan: true${t.or ? ". OR is not served by an index yet: for one field, use IN" : ""}`, "scan");
  }
  made.push([t.sql, t.params]);
  const r = run(db, t.sql, t.params);
  const rows = r.rows.map((row) => row.map((v, k) => (t.json.includes(k) && typeof v === "string" ? JSON.parse(v) : v)));
  return { columns: t.names, rows, plan };
}
