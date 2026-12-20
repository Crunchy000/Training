// The functions course's checks, on the staged site:
//  1. In Node, on the platform itself: every lesson's requests, in Python
//     and JavaScript, get the status they should, and the platform's rules
//     hold (call= and db are enforced, batches are all or nothing, BEGIN
//     and ATTACH are refused, databases come back from a save), and
//     document calls (docs.wasm, Lab's own) do what they say.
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
const { makePlatform, runBatch, docsRunner } = await import(pathToFileURL(join(site, "functions/platform.js")));
const enc = new TextEncoder(), dec = new TextDecoder();

let bad = 0;
const report = (ok, what, detail = "") => { console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : "\n" + String(detail).replace(/^/gm, "     ")}`); if (!ok) bad++; };

// What each lesson's tries should answer, in order.
const EXPECT = {
  hello: [200, 200], routes: [200, 200, 404, 201, 400], calls: [200, 200, 200], counter: [200, 200, 200],
  todos: [201, 201, 200, 200, 204], batch: [200, 200, 409, 500], d1: [201, 201, 409, 200], rooms: [201, 201, 201, 200, 400],
  docs: [201, 201, 200, 200, 409, 200], docsql: [200, 200, 200, 200, 200, 400, 400], objects: [200, 200, 200, 200, 200, 200],
};
const KEY = { python: "py", javascript: "js" }, FILE = { python: "app.py", javascript: "app.js" };

// ---- 1. the platform, in Node ----------------------------------------------
const programs = { python: new WebAssembly.Module(readFileSync(join(site, "kubernetes/python.wasm"))), qjs: new WebAssembly.Module(readFileSync(join(site, "kubernetes/qjs.wasm"))), docs: new WebAssembly.Module(readFileSync(join(site, "functions/docs.wasm"))) };
const SQL = await require("sql.js")();
const lib = Object.fromEntries(readdirSync(join(site, "functions/lib")).map((f) => [f, readFileSync(join(site, "functions/lib", f), "utf8")]));
const fnsOf = (L, lang) => L.fns.map((f) => ({ ...f, lang, files: { [FILE[lang]]: f[KEY[lang]] } }));
const ask = (p, t) => p.request({ method: t.method ?? "GET", url: t.url, headers: t.body ? [["content-type", "application/json"]] : [], body: enc.encode(t.body ?? "") });
const text = (r) => dec.decode(r.body);
let p = makePlatform({ programs, SQL, lib });
for (const lang of ["python", "javascript"]) {
  for (const L of LESSONS) {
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
    const t = got[5].trace.find((x) => x.kind === "db" && /books\.find/.test(x.sql[0]));
    report(t && t.made[0].some(([q]) => /json_extract\(doc, '\$\.rating'\)/.test(q) && /ORDER BY/.test(q)), `${lang}: the log shows the SQL a document call ran`, JSON.stringify(t));
    const tables = p.inspect()["books (its own)"];
    report(tables?.books?.length === 2 && Object.keys(tables.books[0]).join() === "_id,doc", `${lang}: a collection is a table (_id, doc)`, JSON.stringify(tables));
  }
  {
    // A batch of a document call and SQL that fails keeps neither; what
    // the calls cannot say is refused with Lab's code and hint.
    const d = new SQL.Database(), docs = docsRunner(programs.docs);
    const j = runBatch(d, [{ docs: "c", insert: `[{"a": 1}]` }, { sql: "SELECT * FROM nope", params: [] }], docs);
    report(j.error && !d.exec("SELECT name FROM sqlite_schema WHERE name = 'c'").length, "a failed batch keeps its document calls' writes neither", JSON.stringify(j));
    const q = runBatch(d, [{ docs: "c", find: { $where: "1" } }], docs);
    report(q.code === "LAB_DOC_QUERY" && q.statement === 1 && /\$where/.test(q.error) && q.hint, "a filter Lab does not take is refused with its code and a hint", JSON.stringify(q));
    runBatch(d, [{ docs: "c", insert: `[{"_id": 1, "n": "x"}]` }], docs);
    const ty = runBatch(d, [{ docs: "c", update: { _id: 1 }, with: { $inc: { n: 1 } }, many: false, upsert: false }], docs);
    report(ty.code === "LAB_DOC_TYPE" && /_id is 1/.test(ty.error), "$inc of a string fails, naming the document", JSON.stringify(ty));
    report(runBatch(d, [{ docs: "c", find: {}, sql: "SELECT 1" }], docs).code === "LAB_DOC_QUERY", "an entry is SQL or a document call, not both");
  }
  {
    // SQL over documents, and durable objects (prototypes).
    p.deploy("protos", [
      { name: "q", lang: "javascript", db: true, files: { "app.js": `export default { async fetch(r, env) { await env.DOCS.c.insertMany([{ _id: "a", n: 1, t: ["x", "y"] }, { _id: "b", n: 2, t: ["y"] }]); return Response.json({ all: await env.DOCS.sql("SELECT * FROM c ORDER BY n"), y: await env.DOCS.sql("SELECT COUNT(*) AS k FROM c, UNNEST(t) AS e WHERE e = ?", "y"), show: await env.DOCS.sql("SHOW COLLECTIONS") }); } };` } },
      { name: "o", lang: "python", objects: { BOX: "Box" }, files: { "app.py": `import lab_do\nclass Box(lab_do.DurableObject):\n    def loop(self):\n        return BOX.get(self.state.id).loop()\nBOX = lab_do.namespace("BOX")\nOTHER = lab_do.namespace("OTHER")\ndef handle(request):\n    out = {}\n    for k, f in [("busy", lambda: BOX.get("x").loop()), ("unbound", lambda: OTHER.get("x").loop()), ("nomethod", lambda: BOX.get("x").nope())]:\n        try:\n            f()\n        except lab_do.ObjectError as e:\n            out[k] = e.code\n    return out\n` } },
    ]);
    const qr = JSON.parse(text(ask(p, { url: "http://q.lab.test/" })));
    report(qr.all?.[0]?._id === "a" && qr.all[1].t.length === 1 && qr.y?.[0]?.k === 2 && qr.show?.[0]?.collection === "c", "SQL over documents: SELECT * gives documents, UNNEST a row for each element, SHOW COLLECTIONS", JSON.stringify(qr));
    const orr = ask(p, { url: "http://o.lab.test/" });
    const oj = JSON.parse(text(orr));
    report(oj.unbound === "LAB_DO" && oj.nomethod === "LAB_DO_FAILED" && oj.busy === "LAB_DO_BUSY" && orr.trace.some((t) => t.kind === "do" && /one at a time/.test(t.error ?? "")), "durable objects: a call to itself waits on itself and is refused; an unbound namespace and a missing method fail", JSON.stringify(oj) + JSON.stringify(orr.trace.filter((t) => t.kind === "do")));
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
  report(p2.reset().length === 1 && JSON.stringify(p2.inspect()) === JSON.stringify({ "counter (its own)": {} }), "reset empties the tenant's databases", JSON.stringify(p2.inspect()));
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

  const objects = VISIBLE.findIndex((l) => l.id === "objects");
  await page.evaluate((k) => window.__fn.open("python", k), objects);
  await page.click("#reset-data");
  await page.waitForFunction(() => /empty again/.test(document.getElementById("status").textContent));
  await tryAt(0); await tryAt(2);
  report(/→ POSTS\.get\("hello"\)\.like\("grace"\)/.test(await page.textContent("#p-log")), "the Log shows a durable object's call", await page.textContent("#p-log"));
  await page.click(".ptabs [data-p='db']");
  await page.waitForTimeout(300);
  const dbf = page.frameLocator("#db-frame");
  report(/POSTS \(durable objects\)/.test(await dbf.locator(".tree").textContent()) && /grace/.test(await dbf.locator(".tree").textContent()), "the Databases tab shows each object's document", await dbf.locator("body").textContent());
  await page.waitForTimeout(500);
  await page.reload();
  await page.waitForFunction(() => window.__fn?.editor, null, { timeout: 30_000 });
  await page.evaluate(() => window.__fn.ready());
  await tryAt(4);
  report((await frame().locator("pre.raw").textContent()).includes('"likes": 2'), "a durable object's state is kept across a reload", await frame().locator("pre.raw").textContent());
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
