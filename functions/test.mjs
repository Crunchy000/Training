// The functions course's checks, on the staged site:
//  1. In Node, on the platform itself: every lesson's requests, in Python
//     and JavaScript, get the status they should, and the platform's rules
//     hold (call= and db are enforced, a transaction is all or nothing,
//     records come back from a save), and
//     tables of records and singletons (docstore.wasm, Lab's native store,
//     and the db task's REST calls) do what they say.
//     The example apps (../examples/) are run here too, though they are
//     not on the page.
//  2. In headless Chromium, on the page: each lesson's requests through the
//     browser, the course's parts, JSON pretty-printed, the log and the
//     Databases tab, data kept across a reload, and an endless loop stopped.
// Usage: node functions/test.mjs [_site]   (after ./site.sh; needs playwright)
import { createServer } from "node:http";
import { createReadStream, existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, extname, resolve, dirname } from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const site = resolve(process.argv[2] ?? "_site");
const require = createRequire(join(here, "../kubernetes/package.json"));
const { LESSONS: COURSE, PARTS } = await import(pathToFileURL(join(site, "functions/lessons.js")));
// The example apps (../examples/) are not on the page: they are checked here, in Node, from the repository.
const { EXAMPLES } = await import(pathToFileURL(join(here, "../examples/examples.js")));
const LESSONS = [...COURSE, ...EXAMPLES];
const VISIBLE = COURSE.filter((l) => !l.hidden);   // the page's lessons
const { makePlatform, STORE } = await import(pathToFileURL(join(site, "functions/platform.js")));
const enc = new TextEncoder(), dec = new TextDecoder();

let bad = 0;
const report = (ok, what, detail = "") => { console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : "\n" + String(detail).replace(/^/gm, "     ")}`); if (!ok) bad++; };

// What each lesson's tries should answer, in order.
const EXPECT = {
  hello: [200, 200], routes: [200, 200, 404, 404], bodies: [200, 201, 400], calls: [200, 200, 404],
  tables: [201, 201, 200, 404], queries: [201, 200, 200, 200], changes: [201, 200, 200, 200, 200], claims: [201, 200, 409],
  rules: [201, 422, 422, 422, 200], links: [201, 422, 200], lookups: [201, 200, 200], formulas: [201, 201, 200], attachments: [404, 201, 200],
  totals: [201, 201, 201, 200], automations: [201, 201, 200],
  singletons: [200, 200, 201, 201], limits: [200, 200, 200, 429, 200], singletons2: [200, 200, 200, 409], lobby: [200, 200, 200, 200], locks: [200, 409, 200, 200],
};
const KEY = { python: "py", javascript: "js" }, FILE = { python: "app.py", javascript: "app.js" };

// ---- 1. the platform, in Node ----------------------------------------------
const programs = { python: new WebAssembly.Module(readFileSync(join(site, "kubernetes/python.wasm"))), qjs: new WebAssembly.Module(readFileSync(join(site, "kubernetes/qjs.wasm"))), docstore: new WebAssembly.Module(readFileSync(join(site, "functions/docstore.wasm"))) };
const lib = Object.fromEntries(readdirSync(join(site, "functions/lib")).map((f) => [f, readFileSync(join(site, "functions/lib", f), "utf8")]));
const packagesOf = (path) => path ? JSON.parse(readFileSync(join(here, "../examples", path), "utf8")) : {};   // an example's vendored packages (examples/build.mjs)
const fnsOf = (L, lang) => L.fns.map((f) => ({ ...f, lang, files: { ...packagesOf(f[`${KEY[lang]}Packages`]), ...(f[`${KEY[lang]}Files`] ?? {}), [FILE[lang]]: f[KEY[lang]] } }));
const expectOf = (L) => EXPECT[L.id] ?? L.expect;   // an example's are in its example.json
const langsOf = (L) => L.langs ?? ["python", "javascript"];
const ask = (p, t) => p.request({ method: t.method ?? "GET", url: t.url, headers: t.body ? [["content-type", t.form ? "application/x-www-form-urlencoded" : "application/json"]] : [], body: enc.encode(t.body ?? "") });
const text = (r) => dec.decode(r.body);
let p = makePlatform({ programs, lib });
for (const lang of ["python", "javascript"]) {
  for (const L of LESSONS.filter((l) => expectOf(l) && langsOf(l).includes(lang))) {   // the set-aside lessons (SQL, documents) no longer run, as on Lab
    p.deploy(`${lang}-${L.id}`, fnsOf(L, lang));
    const got = L.tries.map((t) => ask(p, t));
    const want = expectOf(L);
    report(JSON.stringify(got.map((r) => r.status)) === JSON.stringify(want), `node ${lang}: ${L.title}`, got.map((r, i) => `${r.status} (want ${want[i]}) ${text(r).slice(0, 200)}\n${r.log.map((l) => l.text).join("\n")}`).join("\n"));
  }
}
{
  // The lessons' answers say what they should.
  p.deploy("check-js", fnsOf(LESSONS.find((l) => l.id === "calls"), "javascript"));
  const shop = JSON.parse(text(ask(p, { url: "http://shop.lab.test/?items=apple,pear,mango" })));
  report(shop.total_pence === 195 && shop.items.length === 3, "a call's answers come back to the caller", JSON.stringify(shop));
  const r = ask(p, { url: "http://shop.lab.test/?items=apple" });
  report(r.trace.some((t) => t.kind === "call" && t.to === "prices" && t.status === 200), "a call is traced", JSON.stringify(r.trace) + JSON.stringify(r.log));

  // call= and db are enforced.
  p.deploy("rules", [
    { name: "a", lang: "python", files: { "app.py": `from wasi_http import call\ndef handle(request):\n    return call("b", "/").json()\n` } },
    { name: "b", lang: "javascript", files: { "app.js": `export default { async fetch(r, env) { await env.TABLES.T.create({ a: 1 }); return Response.json({}); } };` } },
    { name: "c", lang: "python", db: true, files: { "app.py": `import lemmas_db as db\nimport wasi_http\ndef handle(request):\n    out = {}\n    try:\n        db.database("other").table("T").all()\n    except db.DbError as e:\n        out["other"] = e.kind\n    try:\n        db.table("T").find("nope")\n    except db.DbError as e:\n        out["bad_id"] = e.code\n    try:\n        db.table("T").create([{"n": i} for i in range(11)])\n    except db.DbError as e:\n        out["eleven"] = e.code\n    return out\n` } },
  ]);
  const a = ask(p, { url: "http://a.lab.test/" });
  report(a.status === 500 && a.log.some((l) => /b is not a function this one may call/.test(l.text)), "a call to a function not in call= is refused", a.log.map((l) => l.text).join("\n"));
  const b = ask(p, { url: "http://b.lab.test/" });
  report(b.status === 500 && b.log.some((l) => /this function has no database/.test(l.text)), "a function without db has no database", b.log.map((l) => l.text).join("\n"));
  const c = ask(p, { url: "http://c.lab.test/" });
  const cj = c.status === 200 ? JSON.parse(text(c)) : {};
  report(cj.other === "refused" && cj.bad_id === "LEMMAS_INVALID" && /LEMMAS_TOO_BIG|LEMMAS_INVALID/.test(cj.eleven), "a database not on the line is refused; a bad id is LEMMAS_INVALID; a write of 11 records is refused", text(c) + c.log.map((l) => l.text).join("\n"));
  const nf = ask(p, { url: "http://nobody.lab.test/" });
  report(nf.status === 404 && /no function/.test(text(nf)), "an address with no function is a 404", text(nf));

  {
    // Singletons (Lab PR 402): from both languages, on one shared database.
    p.deploy("singletons", [
      { name: "j", lang: "javascript", databases: ["shop"], files: { "app.js": `export default { async fetch(r, env) { const d = env.DATABASES.shop.singletons; const out = { seq: await d.sequence("s").next(), room: await d.room("r").merge({ a: 1, b: 2 }) }; try { await d.counter("c").add("x"); } catch (e) { out.bad = e.code; } await d.counter("c").setAlarm(1); out.c = await d.counter("c").get(); return Response.json(out); } };` } },
      { name: "y", lang: "python", databases: ["shop"], files: { "app.py": `import lemmas_db\ndef handle(request):\n    d = lemmas_db.database("shop")\n    g = d.singleton("k", "x")\n    return {"seq": d.singleton("sequence", "s").next(), "room": d.singleton("room", "r").merge({"a": None}), "obj": g.apply({"$set": {"n": 1}}, when={"n": {"$exists": False}}), "again": g.apply({"$set": {"n": 2}}, when={"n": {"$exists": False}})}\n` } },
      { name: "n", lang: "python", files: { "app.py": `import lemmas_db\ndef handle(request):\n    try:\n        lemmas_db.counter("c").add()\n    except lemmas_db.DbError as e:\n        return {"kind": e.kind}\n` } },
    ]);
    const j = JSON.parse(text(ask(p, { url: "http://j.lab.test/" })));
    const y = JSON.parse(text(ask(p, { url: "http://y.lab.test/" })));
    report(j.seq === 1 && y.seq === 2 && JSON.stringify(j.room) === '{"a":1,"b":2}' && JSON.stringify(y.room) === '{"b":2}' && j.bad === "LEMMAS_INVALID" && j.c.alarm === 1, "singletons: a sequence and a room shared by JavaScript and Python; a bad argument is refused; an alarm is kept", JSON.stringify([j, y]));
    report(y.obj.applied === true && y.obj.state.n === 1 && y.again.applied === false && y.again.state.n === 1, "apply changes the state only when `when` matches", JSON.stringify(y));
    report(JSON.parse(text(ask(p, { url: "http://n.lab.test/" }))).kind === "refused", "a function without a database has no singletons");
  }
  {
    // Tables over REST (Lab PR 402), from both languages: a transaction is
    // all or nothing, a page of a select goes on with its offset, a shared
    // database's table is another base.
    p.deploy("tables", [
      { name: "w", lang: "python", databases: ["shop"], files: { "app.py": `import lemmas_db\ndef handle(request):\n    t = lemmas_db.database("shop").table("Orders")\n    made = t.create([{"Sku": "pear", "N": i} for i in range(10)])\n    try:\n        lemmas_db.database("shop").transaction([{"table": "Orders", "create": [{"fields": {"Sku": "x"}}]}, {"table": "Orders", "find": "rec00000000000000"}])\n    except lemmas_db.DbError as e:\n        bad = [e.code, e.statement]\n    return {"made": len(made), "bad": bad, "n": len(t.all()), "pages": [len(p) for p in t.iterate(page_size=4)]}\n` } },
      { name: "r", lang: "javascript", databases: ["shop"], files: { "app.js": `export default { async fetch(r, env) { const t = env.DATABASES.shop.table("Orders"); const big = await t.select({ filter: { N: { ">=": 7 } }, sort: [{ field: "N", direction: "desc" }], fields: ["N"] }).all(); const one = await t.find(big[0].id); const u = await t.update(one.id, { N: null, Done: true }); const d = await t.destroy(one.id); let gone; try { await t.find(one.id); } catch (e) { gone = e.code; } return Response.json({ big: big.map((x) => x.fields.N), u: u.fields, d, gone }); } };` } },
    ]);
    const w = JSON.parse(text(ask(p, { url: "http://w.lab.test/" })));
    report(w.made === 10 && w.bad[0] === "LEMMAS_NOT_FOUND" && w.bad[1] === 2 && w.n === 10 && w.pages.join() === "4,4,2", "a transaction is all or nothing; select pages go on with their offset", JSON.stringify(w));
    const rr = JSON.parse(text(ask(p, { url: "http://r.lab.test/" })));
    report(rr.big.join() === "9,8,7" && JSON.stringify(rr.u) === '{"Done":true,"Sku":"pear"}' && rr.d.deleted === true && rr.gone === "LEMMAS_NOT_FOUND", "a shared table read and changed from JavaScript: filter, sort, update (null empties), destroy", JSON.stringify(rr));
    report(p.inspect()["shop"]?.tables?.Orders?.length === 9, "the Databases tab's view shows a table's records", JSON.stringify(p.inspect()).slice(0, 300));
  }
  {
    // The query builder (Lab's where, filter, order, limit), in both
    // languages: the same answers, and refusals where an index cannot serve.
    const js = `export default { async fetch(r, env) {
      const t = env.DATABASES.qb.table("Orders");
      if ((await t.select({ maxRecords: 1 }).firstPage()).length === 0) await t.create([...Array(10).keys()].map((i) => ({ Status: i % 2 ? "Open" : "Paid", Amount: i * 10 })));
      const amounts = (rs) => rs.map((x) => x.fields.Amount);
      const out = {
        paid: amounts(await t.where("Status", "=", "Paid").filter("Amount", ">", 10).order("desc").limit(3).all()),
        range: amounts(await t.where("Amount", ">=", 30, "<", 70).order("desc").all()),
        some: amounts(await t.where("Amount", "in", [50, 0, 20]).all()),
        either: amounts(await t.filter({ OR: [{ Amount: { "=": 10 } }, { Amount: { "=": 90 } }] }).all()),
        newest: (await t.order("desc").first()).fields.Amount,
      };
      try { t.where("Status", "!=", "Paid"); } catch (e) { out.notIndexed = e instanceof TypeError; }
      try { await t.select({ where: { Amount: { "=": 1 } }, sort: [{ field: "Amount" }] }).all(); } catch (e) { out.withSort = e.code; }
      return Response.json(out);
    } };`;
    const py = `import lemmas_db\ndef handle(request):\n    t = lemmas_db.database("qb").table("Orders")\n    a = lambda rs: [x["fields"]["Amount"] for x in rs]\n    out = {"paid": a(t.where("Status", "=", "Paid").filter("Amount", ">", 10).order("desc").limit(3).all()), "range": a(t.where("Amount", ">=", 30, "<", 70).order("desc").all()), "some": a(t.where("Amount", "in", [50, 0, 20]).all()), "either": a(t.filter({"OR": [{"Amount": {"=": 10}}, {"Amount": {"=": 90}}]}).all()), "newest": t.order("desc").first()["fields"]["Amount"]}\n    try:\n        t.where("Status", "!=", "Paid")\n    except TypeError:\n        out["notIndexed"] = True\n    try:\n        lemmas_db.database("qb").transaction([{"table": "Orders", "select": {"where": {"Amount": {"=": 1}}, "sort": [{"field": "Amount"}]}}])\n    except lemmas_db.DbError as e:\n        out["withSort"] = e.code\n    return out\n`;
    p.deploy("builder", [
      { name: "qj", lang: "javascript", databases: ["qb"], files: { "app.js": js } },
      { name: "qp", lang: "python", databases: ["qb"], files: { "app.py": py } },
    ]);
    const want = '{"paid":[80,60,40],"range":[60,50,40,30],"some":[0,20,50],"either":[10,90],"newest":90,"notIndexed":true,"withSort":"LEMMAS_INVALID"}';
    for (const f of ["qj", "qp"]) {
      const r = ask(p, { url: `http://${f}.lab.test/` });
      report(text(r) === want || JSON.stringify(JSON.parse(text(r))) === want, `${f === "qj" ? "javascript" : "python"}: the query builder: one where, filters, highest first, a limit; a where an index cannot serve refused`, text(r) + r.log.map((l) => l.text).join("\n"));
    }
  }
  {
    // The callee sees who called (Lab's x-lemmas-caller).
    p.deploy("caller", [
      { name: "a", lang: "javascript", calls: ["b"], files: { "app.js": `export default { async fetch() { return call("b", "/"); } };` } },
      { name: "b", lang: "python", files: { "app.py": "def handle(request):\n    return {'by': request.headers.get('x-lemmas-caller')}\n" } },
    ]);
    const by = text(ask(p, { url: "http://a.lab.test/" }));
    report(by === '{"by":"a"}', "the callee sees its caller", by);
  }
  // What the lessons' answers say, in both languages.
  for (const lang of ["python", "javascript"]) {
    const run = (id) => { const L = LESSONS.find((l) => l.id === id); p.deploy(`${id}-${lang}`, fnsOf(L, lang)); return L.tries.map((t) => { const r = ask(p, t); try { r.json = JSON.parse(text(r)); } catch { r.json = null; } return r; }); };
    const [q, c, cl, r, l, lo, f, a, s, au, li, lb] = ["queries", "changes", "claims", "rules", "links", "lookups", "formulas", "attachments", "totals", "automations", "limits", "lobby"].map(run);
    const titles = (x) => x.json.map((b) => b.Title).join();
    report(titles(q[1]) === "Dune,Klara and the Sun" && titles(q[2]) === "Klara and the Sun,Piranesi" && titles(q[3]) === "Klara and the Sun"
      && c[2].json.fields.Votes === 2 && c[3].json.fields.Done === true && c[3].json.fields.Votes === 2 && c[4].json.deleted === true
      && cl[1].json.fields.Holder === "Ada" && /taken/.test(text(cl[2]))
      && r[1].json.code === "LEMMAS_DUPLICATE" && r[2].json.code === "LEMMAS_RULE" && r[3].json.code === "LEMMAS_RULE" && r[4].json.length === 1
      && l[1].json.code === "LEMMAS_RULE" && l[2].json.length === 1 && l[2].json[0].linked.Customer[0].fields.Name === "Ada"
      && lo[0].json.fields.CustomerName[0] === "Ada" && lo[2].json[0].fields.CustomerName[0] === "Ada Lovelace"
      && f[0].json.fields.Total === 6 && f[2].json.length === 1 && f[2].json[0].fields.Item === "tea"
      && text(a[2]).startsWith("<svg") && a[2].headers.some(([k, v]) => k === "content-type" && v === "image/svg+xml")
      && JSON.stringify(s[3].json) === '[{"by":{"Item":"cake"},"count":1,"sum":{"Qty":1}},{"by":{"Item":"tea"},"count":2,"sum":{"Qty":4}}]'
      && au.slice(0, 2).every((x) => x.trace.some((t) => t.kind === "automation" && t.status === 204)) && JSON.stringify(au[2].json) === '[{"Text":"Welcome, Ada!","To":"Ada"},{"Text":"Welcome, Grace!","To":"Grace"}]'
      && li[3].status === 429 && li[4].status === 200 && JSON.stringify(lb[3].json) === '{"grace":"here"}',
      `${lang}: queries, changes, a change with a condition, field rules, a link, a lookup, a formula, an attachment, a rollup, an automation, a limiter for each caller, a room`,
      [q, c, cl, r, l, lo, f, a, s, au, li, lb].map((g) => g.map((x) => `${x.status} ${text(x).slice(0, 160)}`).join("\n")).join("\n--\n"));
  }
  {
    // The lessons use fixed data: none writes a request's body, or its query, into a table.
    const unsafe = COURSE.filter((x) => !x.hidden && x.part !== "functions").flatMap((x) => x.fns.flatMap((fn) => ["py", "js"].filter((k) => /request\.(json|query|body|bytes|text|form)|searchParams/.test(fn[k])).map((k) => `${x.id} (${k})`)));
    report(unsafe.length === 0 && COURSE.filter((x) => !x.hidden).every((x) => PARTS.some((p) => p.id === x.part) && x.tries.every((t) => t.say)), "the table and singleton lessons use fixed data; every lesson has a part, and every request says what it does", unsafe.join(", "));
  }
  {
    // An automation's function must have the database on its line; a
    // handler that fails leaves its event to be tried again; test() sends one now.
    p.deploy("autorules", [
      { name: "a", lang: "javascript", databases: ["d"], files: { "app.js": `export default { async fetch(r, env) { const au = env.DATABASES.d.automations; const out = {}; try { await au.set("x", { table: "T", on: "created", function: "b" }); } catch (e) { out.nodb = e.code; } await au.set("y", { table: "T", on: "created", function: "c" }); await au.set("z", { table: "T", on: "created", function: "a" }); if (new URL(r.url).pathname === "/test") out.test = await au.test("z"); else out.made = (await env.DATABASES.d.table("T").create({ n: 1 })).id; return Response.json(out); }, async automation(ev, env) { console.log("a got", ev.automation, ev.trigger); } };` } },
      { name: "b", lang: "javascript", files: { "app.js": `export default { async automation() {} };` } },
      { name: "c", lang: "python", databases: ["d"], files: { "app.py": `def automation(event):\n    raise RuntimeError("down for now")\n` } },
    ]);
    const r = ask(p, { url: "http://a.lab.test/" });
    const out = JSON.parse(text(r));
    const ev = r.trace.filter((x) => x.kind === "automation");
    const t = ask(p, { url: "http://a.lab.test/test" });
    report(out.nodb === "LEMMAS_FORBIDDEN" && ev.some((x) => x.fn === "c" && x.status === 500) && ev.some((x) => x.fn === "a" && x.status === 204) && r.log.some((l) => /down for now/.test(l.text))
      && /^evt/.test(JSON.parse(text(t)).test?.event ?? "") && t.trace.some((x) => x.kind === "automation" && x.fn === "a" && x.status === 204) && t.log.some((l) => /a got z test/.test(l.text)),
      "an automation's function must have the database; a handler that fails is a 500, to try again; test() sends an event now", JSON.stringify([out, ev, t.trace.filter((x) => x.kind === "automation"), t.log.map((l) => l.text)]));
  }

  // What the examples (examples/) promise, beyond their tries' statuses.
  for (const lang of ["python", "javascript"]) {
    const B = LESSONS.find((l) => l.id === "ex-ticket-booth");
    p.deploy(`booth-${lang}`, fnsOf(B, lang));
    B.tries.slice(0, 4).forEach((t) => ask(p, t));   // an event of 2 seats, both sold, a third refused
    const db = p.inspect()["booth (its own)"].tables;
    report(db.Tickets.length === 2 && db.Events[0].fields.Left === 0, `${lang} ticket booth: a sale refused when sold out writes no ticket`, JSON.stringify(db));
    const S = LESSONS.find((l) => l.id === "ex-link-shortener");
    p.deploy(`short-${lang}`, fnsOf(S, lang));
    const made = S.tries.slice(0, 2).map((t) => JSON.parse(text(ask(p, t))));
    ask(p, S.tries[4]);
    const after = JSON.parse(text(ask(p, { url: "http://short.lab.test/api/links/training" })));
    report(made[1].slug === "1" && after.clicks === 1 && ask(p, S.tries[4]).headers.some(([k, v]) => k === "location" && v === "https://crunchy000.github.io/Training/"), `${lang} link shortener: a made-up slug, a redirect to the link, a click counted`, JSON.stringify([made, after]));
  }
  for (const lang of ["python", "javascript"]) {
    // The paste bin: a paste's text read back, its info, a delete with its token only.
    const P = LESSONS.find((l) => l.id === "ex-paste-bin");
    p.deploy(`paste-${lang}`, fnsOf(P, lang));
    const made = JSON.parse(text(ask(p, { method: "POST", url: "http://paste.lab.test/api/pastes", body: JSON.stringify({ title: "t", text: "one\ntwo" }) })));
    const got = text(ask(p, { url: `http://paste.lab.test/${made.id}` }));
    const info = JSON.parse(text(ask(p, { url: `http://paste.lab.test/${made.id}/info` })));
    const bad = ask(p, { method: "DELETE", url: `http://paste.lab.test/${made.id}?token=nope` }).status;
    const del = ask(p, { method: "DELETE", url: `http://paste.lab.test/${made.id}?token=${made.deleteToken}` }).status;
    const after = ask(p, { url: `http://paste.lab.test/${made.id}` }).status;
    const objs = p.inspect()["object storage"] ?? {};
    report(got === "one\ntwo" && info.object.size === 7 && info.lines === 2 && bad === 403 && del === 204 && after === 404 && !Object.keys(objs).includes(`pastes/${made.id}`), `${lang} paste bin: the text back from object storage, its info, deleted only with its token`, JSON.stringify([made, got, info, bad, del, after, objs]));

    // The uptime checker: a check's chain, from status through probe and fetch to the tail and its webhook.
    const U = LESSONS.find((l) => l.id === "ex-uptime-checker");
    p.deploy(`uptime-${lang}`, fnsOf(U, lang));
    const r = ask(p, U.tries[0]);
    const kinds = r.trace.map((x) => `${x.kind}:${x.to ?? ""}`);
    const alerts = JSON.parse(text(ask(p, { url: "http://status.lab.test/alerts" })));
    report(kinds.includes("call:probe") && kinds.filter((k) => k === "fetch:site.lab.test").length >= 4 && r.trace.some((x) => x.kind === "fetch" && x.to === "example.com" && x.error) && kinds.includes("tail:alerts") && r.log.some((l) => l.fn === "site" && /webhook: http:\/\/site.lab.test\/down is down: 503/.test(l.text)) && alerts.length === 2,
      `${lang} uptime checker: status calls probe, probe fetches (a redirect followed; outside the lab refused), its log goes to its tail, the tail posts to the webhook`, JSON.stringify([kinds, alerts, r.log.map((l) => l.text)]));
  }
  {
    // The platform's rules for fetch, objects and tails, as Lab's.
    p.deploy("rules2", [
      { name: "f", lang: "javascript", files: { "app.js": `export default { async fetch(r, env) { const out = {}; try { await fetch("http://g.lab.test/"); } catch (e) { out.nofetch = e.code; } try { await env.OBJECTS.get("x"); } catch (e) { out.noobj = e.status; } return Response.json(out); } };` } },
      { name: "g", lang: "javascript", fetch: 2, obj: 3, files: { "app.js": `export default { async fetch(r, env) { const out = {}; out.a = (await fetch("http://h.lab.test/")).status; out.b = (await fetch("http://h.lab.test/")).status; try { await fetch("http://h.lab.test/"); } catch (e) { out.third = e.code; } out.put = !!(await env.OBJECTS.put("k/1", "v")); out.again = await env.OBJECTS.put("k/1", "w", { onlyIf: { etagDoesNotMatch: "*" } }); out.list = (await env.OBJECTS.list({ prefix: "k/" })).objects.map((o) => o.key); try { await env.OBJECTS.head("k/1"); } catch (e) { out.fourth = e.status; } return Response.json(out); } };` } },
      { name: "h", lang: "python", files: { "app.py": "def handle(request):\n    return 'h'\n" } },
    ]);
    const f = JSON.parse(text(ask(p, { url: "http://f.lab.test/" })));
    const g = JSON.parse(text(ask(p, { url: "http://g.lab.test/" })));
    report(f.nofetch === "HTTP-request-denied" && f.noobj === 403 && g.a === 200 && g.b === 200 && g.third === "HTTP-request-denied" && g.put === true && g.again === null && g.list.join() === "k/1" && g.fourth === 429, "fetch= and obj= are enforced, counted per request; a put with etagDoesNotMatch * never overwrites", JSON.stringify([f, g]));
    p.deploy("rules3", [{ name: "o", lang: "python", obj: 5, files: { "app.py": "import lemmas_objects as o\ndef handle(request):\n    return {'keys': [x.key for x in o.list().objects]}\n" } }]);
    report(JSON.parse(text(ask(p, { url: "http://o.lab.test/" }))).keys.length === 0, "another tenant sees none of a tenant's objects");
    let threw = 0;
    for (const bad of [[{ name: "a", tail: "b" }, { name: "b", tail: "a" }], [{ name: "a", tail: "a" }], [{ name: "a", tail: "b" }, { name: "b" }, { name: "c", calls: ["b"] }]]) {
      try { p.deploy("bad", bad.map((x) => ({ lang: "python", files: { "app.py": "" }, ...x }))); } catch { threw++; }
    }
    report(threw === 3, "a tail with a tail, a function its own tail, and a call= naming a tail are refused", String(threw));
  }
  {
    // A refund's transaction (the booth's): a delete of a ticket already gone fails it whole.
    p.deploy("refund", [{ name: "r", lang: "javascript", db: true, files: { "app.js": `export default { async fetch(q, env) { const e = await env.TABLES.Events.create({ Left: 0 }); const t = await env.TABLES.Tickets.create({ Buyer: "ada" }); const refund = () => env.DB.transaction([{ table: "Tickets", delete: [t.id] }, { table: "Events", update: [{ id: e.id, increment: { Left: 1 } }] }]); await refund(); let code; try { await refund(); } catch (x) { code = x.code; } return Response.json({ code, left: (await env.TABLES.Events.find(e.id)).fields.Left }); } };` } }]);
    const r = JSON.parse(text(ask(p, { url: "http://r.lab.test/" })));
    report(r.code === "LEMMAS_NOT_FOUND" && r.left === 1, "a refund done twice gives the seat back once", JSON.stringify(r));
  }

  {
    // The Hono blog's needs: crypto.subtle.digest (SHA-256), env vars, Basic credentials from the address.
    p.deploy("bits", [{ name: "d", lang: "javascript", vars: { GREETING: "hi" }, files: { "app.js": `export default { async fetch(r, env) { const h = [...new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode("abc")))].map((b) => b.toString(16).padStart(2, "0")).join(""); return Response.json({ h, g: env.GREETING, a: r.headers.get("authorization") }); } };` } }]);
    const d = JSON.parse(text(ask(p, { url: "http://u:p%40ss@d.lab.test/" })));
    report(d.h === "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" && d.g === "hi" && d.a === `Basic ${btoa("u:p@ss")}`, "crypto.subtle.digest is SHA-256; env= vars reach env; USER:PASSWORD@ is Basic auth", JSON.stringify(d));
  }

  {
    // The two blogs share one database (db=blog on both lines): a post
    // seeded by Hono is read and commented on through Flask, and Jinja
    // escapes the comment as Hono's html`` does.
    const of = (id, lang) => fnsOf(LESSONS.find((l) => l.id === id), lang)[0];
    const hono = { ...of("ex-blog-hono", "javascript"), db: false, databases: ["blog"] };
    const flask = { ...of("ex-blog-flask", "python"), name: "blog-py", db: false, databases: ["blog"] };
    p.deploy("blogs", [hono, flask]);
    const seeded = ask(p, { method: "POST", url: "http://admin:lab@blog.lab.test/admin/seed", body: "" });
    const said = ask(p, { method: "POST", url: "http://blog-py.lab.test/posts/hello-lab/comments", form: true, body: "author=ada&text=%3Cb%3Ehi%3C%2Fb%3E" });
    const onHono = text(ask(p, { url: "http://blog.lab.test/posts/hello-lab" })), onFlask = text(ask(p, { url: "http://blog-py.lab.test/posts/hello-lab" }));
    const views = JSON.parse(text(ask(p, { url: "http://blog-py.lab.test/api/posts/hello-lab" }))).views;
    const wrong = ask(p, { url: "http://admin:nope@blog-py.lab.test/admin" });
    report(seeded.status === 201 && said.status === 303 && [onHono, onFlask].every((h) => h.includes("&lt;b&gt;hi&lt;/b&gt;") && !h.includes("<b>hi</b>")) && views === 2 && wrong.status === 401,
      "the Hono and Flask blogs share one database (db=blog): posts, comments and views; a comment's HTML is escaped; a wrong password is refused", JSON.stringify({ seeded: seeded.status, said: said.status, views, wrong: wrong.status }) + said.log.map((l) => l.text).join("\n"));
  }

  for (const lang of ["python", "javascript"]) {
    // The table explorer pages through a table 20 at a time, saves a
    // record's fields (a field taken out is emptied) and deletes it.
    p.deploy(`explore-${lang}`, fnsOf(LESSONS.find((l) => l.id === "ex-table-explorer"), lang));
    const T = "http://admin:lab@tables.lab.test";
    const made = [];
    for (let i = 0; i < 25; i++) made.push(ask(p, { method: "POST", url: `${T}/t/Things`, form: true, body: `fields=${encodeURIComponent(JSON.stringify({ N: i, Keep: "x", Drop: "y" }))}` }).headers.find(([k]) => k === "location")?.[1]);
    const first = text(ask(p, { url: `${T}/t/Things` }));
    const next = /href="([^"]+)">Next page/.exec(first)?.[1].replaceAll("&amp;", "&");
    const second = next ? text(ask(p, { url: `${T}${next}` })) : "";
    const ids = (h) => [...h.matchAll(/<code>(rec\w+)<\/code>/g)].map((m) => `/t/Things/${m[1]}`);
    const got = [...ids(first), ...ids(second)];
    const one = made[3];
    const saved = ask(p, { method: "POST", url: `${T}${one}`, form: true, body: `action=save&fields=${encodeURIComponent(JSON.stringify({ N: 3, Keep: "changed" }))}` });
    const after = text(ask(p, { url: `${T}${one}` }));
    const bad = ask(p, { method: "POST", url: `${T}${one}`, form: true, body: "action=save&fields=%5B1%5D" });
    const gone = ask(p, { method: "POST", url: `${T}${one}`, form: true, body: "action=delete" });
    const missing = ask(p, { url: `${T}${one}` });
    report(made.every(Boolean) && JSON.stringify(got) === JSON.stringify(made) && /Records 21 to 25/.test(second) && !/Next page/.test(second)
      && saved.status === 303 && after.includes("changed") && !after.includes("Drop") && bad.status === 400 && gone.status === 303 && missing.status === 404,
      `${lang} table explorer: pages of 20 with no record twice, a save replaces the fields, a delete, then 404`, JSON.stringify({ got, next, saved: saved.status, bad: bad.status, gone: gone.status, missing: missing.status }));
  }

  // Saved tables and singletons come back; reset drops them.
  const T = LESSONS.find((l) => l.id === "tables");
  p.deploy("keep", fnsOf(T, "javascript"));
  const s1 = ask(p, T.tries[0]);
  const ds = makePlatform({ programs, lib, saved: s1.save });
  ds.deploy("keep", fnsOf(T, "javascript"));
  report(Object.keys(s1.save).join() === STORE && ds.inspect()["tasks (its own)"].tables?.Tasks?.length === 1, "saved records come back in a new platform", JSON.stringify(ds.inspect()));
  const rs = ds.reset();
  const ds2 = makePlatform({ programs, lib, saved: rs.save });
  ds2.deploy("keep", fnsOf(T, "javascript"));
  report(JSON.stringify(ds2.inspect()) === JSON.stringify({ "tasks (its own)": {} }), "reset drops the tenant's records, and the save says so", JSON.stringify(ds2.inspect()));
}

// ---- 2. the page, in Chromium ------------------------------------------------
const types = { ".wasm": "application/wasm", ".js": "text/javascript", ".html": "text/html", ".css": "text/css", ".py": "text/plain" };
const { chromium } = require("playwright");
const srv = createServer((q, s) => {
  const f = join(site, decodeURIComponent(q.url.split("?")[0]).replace(/\/$/, "/index.html"));
  if (!f.startsWith(site) || !existsSync(f) || !statSync(f).isFile()) { s.writeHead(404); return s.end(); }
  s.writeHead(200, { "content-type": types[extname(f)] ?? "application/octet-stream" });
  createReadStream(f).pipe(s);
});
await new Promise((r) => srv.listen(0, r));
const base = `http://localhost:${srv.address().port}`;
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });

await page.goto(`${base}/`);
report(await page.locator("a[href='functions/']").count() === 1, "the landing page links to the functions course");

await page.goto(`${base}/functions/`);
await page.waitForFunction(() => window.__fn?.editor, null, { timeout: 30_000 });
await page.evaluate(() => window.__fn.ready());
const frame = () => page.frameLocator("#browser iframe");
const idle = () => page.waitForFunction(() => !window.__fn.busy && !/loading/.test(document.querySelector(".br-st").textContent), null, { timeout: 60_000 });
async function tryAt(k) {
  const n = await page.evaluate(() => window.__fn.done);
  await page.click(`#tries li:nth-child(${k + 1}) button`);
  await page.waitForFunction((n) => window.__fn.done > n, n, { timeout: 60_000 });
  await idle();
  return page.textContent(".br-st");
}
for (const lang of ["python", "javascript"]) {
  for (let i = 0; i < VISIBLE.length; i++) {
    const L = VISIBLE[i];
    if (!langsOf(L).includes(lang)) continue;
    await page.evaluate(([l, k]) => window.__fn.open(l, k), [lang, i]);
    await page.click(".ptabs [data-p='log']");
    const got = [];
    for (let k = 0; k < L.tries.length; k++) got.push((await tryAt(k)).split(" ")[0]);
    report(JSON.stringify(got.map(Number)) === JSON.stringify(L.expectPage ?? expectOf(L)), `page ${lang}: ${L.title}`, got.join(" "));
  }
}
{
  // The course's parts: each lists its own lessons; Next goes on to the next part; a lesson's
  // text shows the chosen language's words; a link to a lesson opens it by its id.
  const at = (id) => VISIBLE.findIndex((l) => l.id === id);
  const listed = () => page.locator("#lessons li").allTextContents();
  await page.evaluate((k) => window.__fn.open("python", k), at("calls"));
  const fns = await listed(), where = await page.textContent("#lesson-n"), hash = await page.evaluate(() => location.hash);
  await page.click("#next");
  const tables = await listed(), opened = await page.textContent("#lesson-title");
  await page.click('.parts button[data-part="singletons"]');
  const singles = await listed();
  await page.click("#toggle-lessons");
  const open = await page.locator("#lessons").isVisible();
  await page.click("#lessons li:nth-child(2) button");
  const picked = await page.textContent("#lesson-title"), closed = !(await page.locator("#lessons").isVisible());
  const pyText = await page.locator("#lesson-text").innerText();
  await page.click('.langs button[data-lang="javascript"]');
  const jsText = await page.locator("#lesson-text").innerText();
  await page.goto(`${base}/functions/#tables`);
  await page.waitForFunction(() => window.__fn?.editor, null, { timeout: 30_000 });
  const linked = [await page.textContent("#lesson-title"), await page.evaluate(() => window.__fn.lang)];
  await page.evaluate(() => window.__fn.ready());
  report(fns.join() === "A function,Routes and status codes,Methods and JSON bodies,Calling another function" && /Functions · lesson 4 of 4/.test(where) && hash === "#python/calls"
    && opened === "Records" && tables.length === 11 && singles.length === 5 && open && picked === "Rate limits" && closed
    && /per_second/.test(pyText) && !/perSecond/.test(pyText) && /perSecond/.test(jsText) && !/per_second/.test(jsText) && linked.join() === "Records,javascript",
    "the course's parts list their own lessons; Next goes on to the next part; the text is the chosen language's; a link opens a lesson by its id", JSON.stringify({ fns, where, hash, opened, tables, singles, open, picked, closed, linked }));
  // A pressed request shows its status beside it.
  await page.evaluate((k) => window.__fn.open("python", k), at("routes"));
  await tryAt(2);
  report(await page.textContent("#tries li:nth-child(3) .got") === "404", "a pressed request shows its status", await page.textContent("#tries li:nth-child(3) .got"));
}
{
  await page.evaluate(() => window.__fn.open("python", 0));
  await tryAt(1);
  const tree = frame().locator(".tree");
  report(await tree.locator("details").count() >= 2 && (await tree.locator(".k").first().textContent()) === '"hello"' && (await tree.locator(".s").first().textContent()) === '"Ada"', "a JSON answer is pretty-printed, with folding objects");
  await frame().locator("button[data-f='0']").click();
  report(await frame().locator(".tree details[open]").count() === 1, "Collapse folds all but the top");
  await frame().locator("label[for='raw']").click();
  report(/"hello": "Ada"/.test(await frame().locator("pre.raw").textContent()) && await frame().locator("pre.raw").isVisible(), "the Raw view shows the JSON as text");
  report(/hello was asked for \/greet/.test(await page.textContent("#p-log")), "print() reaches the log");
}
{
  // A POST typed into the bar, then the counter kept across a reload.
  await page.evaluate((k) => window.__fn.open("javascript", k), VISIBLE.findIndex((l) => l.id === "bodies"));
  await page.selectOption(".br-m", "POST");
  await page.fill(".br-url input", "http://books.lab.test/");
  await page.fill(".br-body textarea", `{"title": "Typed"}`);
  const n = await page.evaluate(() => window.__fn.done);
  await page.click(".br-go");
  await page.waitForFunction((n) => window.__fn.done > n, n, { timeout: 60_000 });
  await idle();
  report(/^201/.test(await page.textContent(".br-st")) && /Typed/.test(await frame().locator(".tree").textContent()), "a POST with a JSON body from the bar", await page.textContent(".br-st"));

  const objects = VISIBLE.findIndex((l) => l.id === "singletons2");
  await page.evaluate((k) => window.__fn.open("python", k), objects);
  await page.click("#reset-data");
  await page.waitForFunction(() => /empty again/.test(document.getElementById("status").textContent));
  await tryAt(0); await tryAt(1);
  report(/singleton\/_\/game\/g1/.test(await page.textContent("#p-log")), "the Log shows a singleton's call", await page.textContent("#p-log"));
  await page.click(".ptabs [data-p='db']");
  await page.waitForTimeout(300);
  const grid = await page.locator("#db-grids").innerText();
  report(/Singletons/.test(grid) && /g1/.test(grid) && /"score":2/.test(grid), "the Databases tab shows each singleton, in a grid", grid);
  {
    // A table is a grid, as the Lab console's: a column for each field, with its kind and its
    // rules; a link's cell names the linked record, a lookup shows its value, a formula its number.
    const cells = async (id, n) => {
      await page.evaluate((k) => window.__fn.open("javascript", k), VISIBLE.findIndex((l) => l.id === id));
      await page.click("#reset-data");
      await page.waitForFunction(() => /empty again/.test(document.getElementById("status").textContent));
      for (let k = 0; k < n; k++) await tryAt(k);
      await page.evaluate(() => window.__fn.showDatabases());
      return page.evaluate(() => [...document.querySelectorAll("#db-grids .db-table")].map((t) => ({ title: t.querySelector("h4").textContent, head: [...t.querySelectorAll("thead th")].map((x) => (x.querySelector(".th-name")?.textContent ?? x.textContent) + (x.querySelector(".rule-marks")?.textContent ?? "")).filter(Boolean), icons: [...t.querySelectorAll("thead .ficon")].map((x) => x.textContent), rows: [...t.querySelectorAll("tbody tr")].map((r) => [...r.querySelectorAll("td")].map((x) => x.textContent)) })));
    };
    const look = await cells("lookups", 2), orders = look.find((t) => /^Orders/.test(t.title));
    const rules = await cells("rules", 1), users = rules[0];
    const fx = await cells("formulas", 2), totals = fx[0];
    report(look.length === 2 && orders.head.join() === "#,Customer,CustomerName,Item,id,createdTime" && orders.icons.slice(0, 2).join() === "⇢,⤷" && orders.rows[0][1] === "⇢ Ada Lovelace" && orders.rows[0][2] === "Ada Lovelace" && orders.rows[0][3] === "tea" && /^rec/.test(orders.rows[0][4])
      && /^Users 1 record/.test(users.title) && users.head[1] === "Email*¹" && users.rows[0][1] === "ada@example.com"
      && totals.icons[3] === "ƒ" && totals.rows.map((r) => r[4]).join() === "6,4",
      "the Databases tab shows a table as a grid: a column for each field with its kind and rules, a link by its record's name, a lookup, a formula", JSON.stringify({ look, rules, fx }));
    await page.evaluate((k) => window.__fn.open("python", k), objects);
  }
  await page.waitForTimeout(500);
  await page.reload();
  await page.waitForFunction(() => window.__fn?.editor, null, { timeout: 30_000 });
  await page.evaluate(() => window.__fn.ready());
  await tryAt(0);
  report((await frame().locator("pre.raw").textContent()).includes('"score": 3'), "a singleton's state is kept across a reload", await frame().locator("pre.raw").textContent());
}
{
  // An edit runs, and is kept; an endless loop is stopped.
  await page.evaluate(() => { window.__fn.open("python", 0); window.__fn.editor.set('def handle(request):\n    return {"edited": True}\n', "python"); });
  await tryAt(0);
  report((await frame().locator("pre.raw").textContent()).includes('"edited": true'), "an edited function answers", await frame().locator("body").textContent());
  await page.reload();
  await page.waitForFunction(() => window.__fn?.editor, null, { timeout: 30_000 });
  report(/edited/.test(await page.evaluate(() => window.__fn.editor.text)), "an edit is kept across a reload");
  await page.click("#reset-code");
  report(!/edited/.test(await page.evaluate(() => window.__fn.editor.text)), "Reset puts the lesson's code back");
  await page.evaluate(() => { window.__fn.open("javascript", 0); window.__fn.editor.set("export default { fetch() { for (;;); } };\n", "javascript"); });
  const t0 = Date.now();
  await page.click("#tries li:nth-child(1) button");
  await page.waitForFunction(() => /stopped|seconds/.test(document.querySelector(".br-st").textContent), null, { timeout: 40_000 });
  report(Date.now() - t0 < 30_000, "an endless loop is stopped at the time limit");
  await page.click("#reset-code");
  await tryAt(0);
  report(/^200/.test(await page.textContent(".br-st")), "the platform starts again after a stop", await page.textContent(".br-st"));
}
report(errors.length === 0, "no errors in the page", errors.join("\n"));
await browser.close();
srv.close();
console.log(bad ? `${bad} failed` : "all passed");
process.exit(bad ? 1 : 0);
