// The functions course's checks, on the staged site:
//  1. In Node, on the platform itself: every lesson's requests, in Python
//     and JavaScript, get the status they should, and the platform's rules
//     hold (call= and db are enforced, batches are all or nothing, BEGIN
//     and ATTACH are refused, databases come back from a save), and
//     tables of records, singletons and documents (docstore.wasm, Lab's native store)
//     do what they say, kept apart from SQL.
//  2. In headless Chromium, on the page: each lesson's requests through the
//     browser, JSON pretty-printed, the log and the Databases tab, data kept
//     across a reload, and an endless loop stopped.
// Usage: node functions/test.mjs [_site]   (after ./site.sh; needs playwright)
import { createServer } from "node:http";
import { createReadStream, existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, extname, resolve, dirname } from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const site = resolve(process.argv[2] ?? "_site");
const require = createRequire(join(here, "../kubernetes/package.json"));
const { LESSONS } = await import(pathToFileURL(join(site, "functions/lessons.js")));
const VISIBLE = LESSONS.filter((l) => !l.hidden);   // the page's lessons (hidden ones are checked in Node only)
const { makePlatform, runBatch, docstoreRunner, runStoreBatch, STORE } = await import(pathToFileURL(join(site, "functions/platform.js")));
const enc = new TextEncoder(), dec = new TextDecoder();

let bad = 0;
const report = (ok, what, detail = "") => { console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : "\n" + String(detail).replace(/^/gm, "     ")}`); if (!ok) bad++; };

// What each lesson's tries should answer, in order.
const EXPECT = {
  hello: [200, 200], routes: [200, 200, 404, 201, 400], calls: [200, 200, 200], counter: [200, 200, 200],
  todos: [201, 201, 200, 200, 204], batch: [200, 200, 409, 500], d1: [201, 201, 409, 200], rooms: [201, 201, 201, 200, 400],
  docs: [201, 201, 200, 200, 409, 200], tables: [201, 201, 200, 200, 200, 200, 404, 400],
  singletons: [200, 201, 201, 200, 200, 200, 429], singletons2: [200, 200, 200, 409, 200, 200, 200, 200, 409, 200, 200],
};
const KEY = { python: "py", javascript: "js" }, FILE = { python: "app.py", javascript: "app.js" };

// ---- 1. the platform, in Node ----------------------------------------------
const programs = { python: new WebAssembly.Module(readFileSync(join(site, "kubernetes/python.wasm"))), qjs: new WebAssembly.Module(readFileSync(join(site, "kubernetes/qjs.wasm"))), docstore: new WebAssembly.Module(readFileSync(join(site, "functions/docstore.wasm"))) };
const SQL = await require("sql.js")();
const lib = Object.fromEntries(readdirSync(join(site, "functions/lib")).map((f) => [f, readFileSync(join(site, "functions/lib", f), "utf8")]));
const fnsOf = (L, lang) => L.fns.map((f) => ({ ...f, lang, files: { [FILE[lang]]: f[KEY[lang]] } }));
const ask = (p, t) => p.request({ method: t.method ?? "GET", url: t.url, headers: t.body ? [["content-type", "application/json"]] : [], body: enc.encode(t.body ?? "") });
const text = (r) => dec.decode(r.body);
let p = makePlatform({ programs, SQL, lib });
for (const lang of ["python", "javascript"]) {
  for (const L of LESSONS.filter((l) => EXPECT[l.id])) {   // SQL over documents is on hold: not checked
    p.deploy(`${lang}-${L.id}`, fnsOf(L, lang));
    const got = L.tries.map((t) => ask(p, t));
    const want = EXPECT[L.id];
    report(JSON.stringify(got.map((r) => r.status)) === JSON.stringify(want), `node ${lang}: ${L.title}`, got.map((r, i) => `${r.status} (want ${want[i]}) ${text(r).slice(0, 200)}\n${r.log.map((l) => l.text).join("\n")}`).join("\n"));
  }
}
{
  // The lessons' answers say what they should.
  p.deploy("check-js", fnsOf(LESSONS.find((l) => l.id === "calls"), "javascript"));
  const shop = JSON.parse(text(ask(p, { url: "http://shop.lab.test/?items=apple,pear,mango" })));
  report(shop.total_pence === 195 && shop.basket.length === 3, "a call's answers come back to the caller", JSON.stringify(shop));
  const r = ask(p, { url: "http://shop.lab.test/?items=apple" });
  report(r.trace.some((t) => t.kind === "call" && t.to === "prices" && t.status === 200) && r.log.some((l) => l.fn === "prices" && /by shop/.test(l.text)), "a call is traced, and the callee sees its caller", JSON.stringify(r.trace) + JSON.stringify(r.log));

  // call= and db are enforced.
  p.deploy("rules", [
    { name: "a", lang: "python", files: { "app.py": `from wasi_http import call\ndef handle(request):\n    return call("b", "/").json()\n` } },
    { name: "b", lang: "javascript", files: { "app.js": `export default { async fetch(r, env) { await env.DB.prepare("SELECT 1").all(); return Response.json({}); } };` } },
    { name: "c", lang: "python", db: true, files: { "app.py": `import lab_db as db\ndef handle(request):\n    out = {}\n    for q in ["ATTACH 'x' AS x", "PRAGMA journal_mode = DELETE", "SELECT 1; SELECT 2", "BEGIN"]:\n        try:\n            db.prepare(q).run()\n            out[q] = "ran"\n        except db.DbError as e:\n            out[q] = e.kind\n    try:\n        db.database("other").prepare("SELECT 1").run()\n    except db.DbError as e:\n        out["other"] = e.kind\n    out["pragma"] = db.prepare("PRAGMA table_info(t)").raw()\n    return out\n` } },
  ]);
  const a = ask(p, { url: "http://a.lab.test/" });
  report(a.status === 500 && a.log.some((l) => /b is not a function this one may call/.test(l.text)), "a call to a function not in call= is refused", a.log.map((l) => l.text).join("\n"));
  const b = ask(p, { url: "http://b.lab.test/" });
  report(b.status === 500 && b.log.some((l) => /this function has no database/.test(l.text)), "a function without db has no database", b.log.map((l) => l.text).join("\n"));
  const c = ask(p, { url: "http://c.lab.test/" });
  const cj = c.status === 200 ? JSON.parse(text(c)) : {};
  report(Object.entries(cj).filter(([k]) => k !== "pragma").every(([, v]) => v === "sql" || v === "refused") && cj.other === "refused" && Array.isArray(cj.pragma), "ATTACH, a setting PRAGMA, two statements in prepare and BEGIN are refused; a database not on the line too", text(c) + c.log.map((l) => l.text).join("\n"));
  const nf = ask(p, { url: "http://nobody.lab.test/" });
  report(nf.status === 404 && /no function/.test(text(nf)), "an address with no function is a 404", text(nf));

  // Documents: the lesson's answers, in both languages, and the rules.
  for (const lang of ["python", "javascript"]) {
    p.deploy(`docs-${lang}`, fnsOf(LESSONS.find((l) => l.id === "docs"), lang));
    const L = LESSONS.find((l) => l.id === "docs");
    const got = L.tries.map((t) => ask(p, t));
    const sf = JSON.parse(text(got[2])), rated = JSON.parse(text(got[5])), patched = JSON.parse(text(got[3]));
    report(sf.books.map((b) => b._id).join() === "left-hand" && sf.books[0].tags.join() === "sf,classic", `${lang}: $all finds the book with that tag, as it was stored`, text(got[2]));
    report(rated.books.map((b) => b._id).join() === "piranesi,left-hand" && patched.rating === 4 && patched.read === true && patched.edits === 1 && patched.author === "Ursula K. Le Guin", `${lang}: $set and $inc change what they say; $gte and the sort on year`, text(got[5]) + text(got[3]));
    report(/already/.test(text(got[4])), `${lang}: a second _id is refused by its code`, text(got[4]));
    const v = p.inspect()["books (its own)"];
    const books = v?.collections?.books;
    report(books?.length === 2 && books.every((b) => typeof b._id === "string" && b.title) && !v["SQL tables"], `${lang}: a collection is kept in the document store, not as a SQL table`, JSON.stringify(v));
  }
  {
    // On the store: a batch is all or nothing; SQL and documents in one
    // batch are refused (as on Lab); what the calls cannot say is refused
    // with Lab's code.
    const s = docstoreRunner(programs.docstore), d = new SQL.Database();
    const run = (b) => runBatch(d, b, (x) => runStoreBatch(s, "t", x));
    const j = run([{ docs: "c", insert: `[{"_id": 1}]` }, { docs: "c", insert: `[{"_id": 1}]` }]);
    report(j.code === "SQLITE_CONSTRAINT_UNIQUE" && j.statement === 2 && run([{ docs: "c", count: {} }]).results[0].rows[0][0] === 0, "a failed batch keeps none of its document calls' writes", JSON.stringify(j));
    const m = run([{ docs: "c", insert: `[{"a": 1}]` }, { sql: "SELECT 1", params: [] }]);
    report(m.code === "LAB_MIXED" && !d.exec("SELECT name FROM sqlite_schema").length, "SQL and document calls in one batch are refused, and no SQL table is made", JSON.stringify(m));
    const q = run([{ docs: "c", find: { $where: "1" } }]);
    report(q.code === "LAB_DOC_QUERY" && q.statement === 1 && /\$where/.test(q.error), "a filter Lab does not take is refused with its code", JSON.stringify(q));
    run([{ docs: "c", insert: `[{"_id": 1, "n": "x"}]` }]);
    const ty = run([{ docs: "c", update: { _id: 1 }, with: { $inc: { n: 1 } }, many: false, upsert: false }]);
    report(ty.code === "LAB_DOC_TYPE", "$inc of a string fails with Lab's code", JSON.stringify(ty));
    report(run([{ docs: "c", find: {}, sql: "SELECT 1" }]).code === "LAB_DOC_QUERY", "an entry is SQL or a document call, not both");
  }
  {
    // Singletons (Lab PR 402): from both languages, on one shared database.
    p.deploy("singletons", [
      { name: "j", lang: "javascript", databases: ["shop"], files: { "app.js": `export default { async fetch(r, env) { const d = env.DATABASES.shop.singletons; const out = { seq: await d.sequence("s").next(), room: await d.room("r").merge({ a: 1, b: 2 }) }; try { await d.counter("c").add("x"); } catch (e) { out.bad = e.code; } await d.counter("c").setAlarm(1); out.c = await d.counter("c").get(); return Response.json(out); } };` } },
      { name: "y", lang: "python", databases: ["shop"], files: { "app.py": `import lab_db\ndef handle(request):\n    d = lab_db.database("shop")\n    g = d.singleton("k", "x")\n    return {"seq": d.singleton("sequence", "s").next(), "room": d.singleton("room", "r").merge({"a": None}), "obj": g.apply({"$set": {"n": 1}}, when={"n": {"$exists": False}}), "again": g.apply({"$set": {"n": 2}}, when={"n": {"$exists": False}})}\n` } },
      { name: "n", lang: "python", files: { "app.py": `import lab_db\ndef handle(request):\n    try:\n        lab_db.counter("c").add()\n    except lab_db.DbError as e:\n        return {"kind": e.kind}\n` } },
    ]);
    const j = JSON.parse(text(ask(p, { url: "http://j.lab.test/" })));
    const y = JSON.parse(text(ask(p, { url: "http://y.lab.test/" })));
    report(j.seq === 1 && y.seq === 2 && JSON.stringify(j.room) === '{"a":1,"b":2}' && JSON.stringify(y.room) === '{"b":2}' && j.bad === "LAB_DOC_QUERY" && j.c.alarm === 1, "singletons: a sequence and a room shared by JavaScript and Python; a bad argument is refused; an alarm is kept", JSON.stringify([j, y]));
    report(y.obj.applied === true && y.obj.state.n === 1 && y.again.applied === false && y.again.state.n === 1, "apply changes the state only when `when` matches", JSON.stringify(y));
    report(JSON.parse(text(ask(p, { url: "http://n.lab.test/" }))).kind === "refused", "a function without a database has no singletons");
  }
  {
    // Tables over REST (Lab PR 402), from both languages: a transaction is
    // all or nothing, a page of a select goes on with its offset, a shared
    // database's table is another base.
    p.deploy("tables", [
      { name: "w", lang: "python", databases: ["shop"], files: { "app.py": `import lab_db\ndef handle(request):\n    t = lab_db.database("shop").table("Orders")\n    made = t.create([{"Sku": "pear", "N": i} for i in range(10)])\n    try:\n        lab_db.database("shop").transaction([{"table": "Orders", "create": [{"fields": {"Sku": "x"}}]}, {"table": "Orders", "find": "rec00000000000000"}])\n    except lab_db.DbError as e:\n        bad = [e.code, e.statement]\n    return {"made": len(made), "bad": bad, "n": len(t.all()), "pages": [len(p) for p in t.iterate(page_size=4)]}\n` } },
      { name: "r", lang: "javascript", databases: ["shop"], files: { "app.js": `export default { async fetch(r, env) { const t = env.DATABASES.shop.table("Orders"); const big = await t.select({ filter: { N: { ">=": 7 } }, sort: [{ field: "N", direction: "desc" }], fields: ["N"] }).all(); const one = await t.find(big[0].id); const u = await t.update(one.id, { N: null, Done: true }); const d = await t.destroy(one.id); let gone; try { await t.find(one.id); } catch (e) { gone = e.code; } return Response.json({ big: big.map((x) => x.fields.N), u: u.fields, d, gone }); } };` } },
    ]);
    const w = JSON.parse(text(ask(p, { url: "http://w.lab.test/" })));
    report(w.made === 10 && w.bad[0] === "LAB_NOT_FOUND" && w.bad[1] === 2 && w.n === 10 && w.pages.join() === "4,4,2", "a transaction is all or nothing; select pages go on with their offset", JSON.stringify(w));
    const rr = JSON.parse(text(ask(p, { url: "http://r.lab.test/" })));
    report(rr.big.join() === "9,8,7" && JSON.stringify(rr.u) === '{"Done":true,"Sku":"pear"}' && rr.d.deleted === true && rr.gone === "LAB_NOT_FOUND", "a shared table read and changed from JavaScript: filter, sort, update (null empties), destroy", JSON.stringify(rr));
    report(p.inspect()["shop"]?.tables?.Orders?.length === 9, "the Databases tab's view shows a table's records", JSON.stringify(p.inspect()).slice(0, 300));
  }
  {
    // A shared database's collection, from both languages.
    p.deploy("docs-shared", [
      { name: "w", lang: "python", databases: ["shop"], files: { "app.py": `import lab_db as db\ndef handle(request):\n    db.database("shop").collection("orders").insert_one({"sku": "pear", "n": 2})\n    return {"ok": True}\n` } },
      { name: "r", lang: "javascript", databases: ["shop"], files: { "app.js": `export default { async fetch(r, env) { const o = env.DATABASES.shop.collection("orders"); return Response.json({ n: await o.countDocuments({ sku: "pear" }), first: await o.findOne({}) }); } };` } },
    ]);
    ask(p, { url: "http://w.lab.test/" });
    const r = JSON.parse(text(ask(p, { url: "http://r.lab.test/" })));
    report(r.n === 1 && r.first.sku === "pear" && r.first.n === 2, "a collection in a shared database, written in Python and read in JavaScript", JSON.stringify(r));
  }

  // Saved databases come back.
  p.deploy("keep", fnsOf(LESSONS.find((l) => l.id === "counter"), "python"));
  ask(p, { url: "http://counter.lab.test/" });
  const last = ask(p, { url: "http://counter.lab.test/" });
  const p2 = makePlatform({ programs, SQL, lib, saved: last.save });
  p2.deploy("keep", fnsOf(LESSONS.find((l) => l.id === "counter"), "python"));
  const again = JSON.parse(text(ask(p2, { url: "http://counter.lab.test/" })));
  report(Object.keys(last.save).length === 1 && again.visits === 3, "a saved database comes back in a new platform", JSON.stringify(again));
  report(p2.reset().gone.length === 1 && JSON.stringify(p2.inspect()) === JSON.stringify({ "counter (its own)": {} }), "reset empties the tenant's databases", JSON.stringify(p2.inspect()));

  // Saved documents and durable objects come back; reset drops them.
  const D = LESSONS.find((l) => l.id === "docs");
  p.deploy("keep-docs", fnsOf(D, "javascript"));
  const s1 = ask(p, D.tries[0]);
  const ds = makePlatform({ programs, SQL, lib, saved: s1.save });
  ds.deploy("keep-docs", fnsOf(D, "javascript"));
  report(Object.keys(s1.save).join() === STORE && ds.inspect()["books (its own)"].collections?.books?.length === 1, "saved documents come back in a new platform", JSON.stringify(ds.inspect()));
  const rs = ds.reset();
  const ds2 = makePlatform({ programs, SQL, lib, saved: rs.save });
  ds2.deploy("keep-docs", fnsOf(D, "javascript"));
  report(JSON.stringify(ds2.inspect()) === JSON.stringify({ "books (its own)": {} }), "reset drops the tenant's documents, and the save says so", JSON.stringify(ds2.inspect()));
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
    await page.evaluate(([l, k]) => window.__fn.open(l, k), [lang, i]);
    await page.click(".ptabs [data-p='log']");
    const got = [];
    for (let k = 0; k < L.tries.length; k++) got.push((await tryAt(k)).split(" ")[0]);
    report(JSON.stringify(got.map(Number)) === JSON.stringify(EXPECT[L.id]), `page ${lang}: ${L.title}`, got.join(" "));
  }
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
  await page.evaluate(() => window.__fn.open("javascript", 1));
  await page.selectOption(".br-m", "POST");
  await page.fill(".br-url input", "http://books.lab.test/books");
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
  await tryAt(0); await tryAt(1); await tryAt(4);
  report(/singleton\/_\/game\/g1/.test(await page.textContent("#p-log")), "the Log shows a singleton's call", await page.textContent("#p-log"));
  await page.click(".ptabs [data-p='db']");
  await page.waitForTimeout(300);
  const dbf = page.frameLocator("#db-frame");
  report(/singletons/.test(await dbf.locator(".tree").textContent()) && /lobby/.test(await dbf.locator(".tree").textContent()), "the Databases tab shows each singleton", await dbf.locator("body").textContent());
  await page.waitForTimeout(500);
  await page.reload();
  await page.waitForFunction(() => window.__fn?.editor, null, { timeout: 30_000 });
  await page.evaluate(() => window.__fn.ready());
  await tryAt(0);
  report((await frame().locator("pre.raw").textContent()).includes('"score": 10'), "a singleton's state is kept across a reload", await frame().locator("pre.raw").textContent());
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
