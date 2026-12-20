// The playgrounds in headless Chromium, on the staged site: every example
// of every language runs to the end without an error, an endless loop is
// stopped at the time limit, and an edit is kept across a reload.
// Usage: node playground/test.mjs [_site]   (after ./site.sh; needs playwright)
import { createServer } from "node:http";
import { createReadStream, existsSync, statSync } from "node:fs";
import { join, extname, resolve } from "node:path";
import { createRequire } from "node:module";
import { LANGS } from "./lessons.js";

const site = resolve(process.argv[2] ?? "_site");
const types = { ".wasm": "application/wasm", ".js": "text/javascript", ".html": "text/html", ".css": "text/css" };
const { chromium } = createRequire(import.meta.url)("playwright");
const srv = createServer((q, s) => {
  const f = join(site, q.url.split("?")[0].replace(/\/$/, "/index.html"));
  if (!f.startsWith(site) || !existsSync(f) || !statSync(f).isFile()) { s.writeHead(404); return s.end(); }
  s.writeHead(200, { "content-type": types[extname(f)] ?? "application/octet-stream" });
  createReadStream(f).pipe(s);
});
await new Promise((r) => srv.listen(0, r));
const base = `http://localhost:${srv.address().port}`;
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));

let bad = 0;
const report = (ok, what, detail = "") => { console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : "\n" + String(detail).replace(/^/gm, "     ")}`); if (!ok) bad++; };
const ready = () => page.waitForFunction(() => window.__play?.editor, null, { timeout: 30_000 });
async function run(timeout = 90_000) {
  await page.click("#run");
  await page.waitForFunction(() => !window.__play.running, null, { timeout });
  return { status: await page.textContent("#status"), out: await page.textContent("#out"), errs: await page.locator("#out .err").count() };
}

await page.goto(`${base}/`);
report(await page.locator("a[href='playground/#python']").count() === 1 && await page.locator("a[href='kubernetes/']").count() === 1, "the landing page links to the course and the playgrounds");

await page.goto(`${base}/playground/`);
await ready();
for (const [lang, L] of Object.entries(LANGS)) {
  for (let i = 0; i < L.lessons.length; i++) {
    await page.evaluate(([l, k]) => window.__play.open(l, k), [lang, i]);
    const r = await run();
    report(r.status === "done" && r.errs === 0 && r.out.trim() && !/no output/.test(r.out), `${L.title}: ${L.lessons[i][0]}`, `${r.status}\n${r.out}`);
  }
}
{
  await page.evaluate(() => window.__play.open("python", 0));
  const r = await run();
  report(/Hello, world!\n2 \+ 3 = 5/.test(r.out), "Python's first example prints what it says", r.out);
  await page.evaluate(() => window.__play.open("javascript", 8));
  const j = await run();
  report(/2 lines\nolleh\ndlrow/.test(j.out), "the Input box reaches the program's stdin", j.out);
}
// An edit, an error, an endless loop.
await page.evaluate(() => { window.__play.open("ruby", 0); window.__play.editor.set("puts 6 * 7\nraise 'boom'\n", "ruby"); });
let r = await run();
report(/42/.test(r.out) && /boom/.test(r.out) && r.errs === 1 && r.status === "finished with an error", "an edited program runs; its error is shown with the exit code", `${r.status}\n${r.out}`);
await page.reload();
await ready();
report(await page.evaluate(() => window.__play.lang === "ruby" && window.__play.editor.text.startsWith("puts 6 * 7")), "the edit and the place are kept across a reload");
await page.click("#reset");
report(await page.evaluate(() => window.__play.editor.text.includes("Hello, world!")), "Reset brings the example back");
await page.evaluate(() => { window.__play.open("javascript", 0); window.__play.editor.set("for (;;) {}\n", "javascript"); });
r = await run();
report(r.status === "stopped" && /more than 10 seconds/.test(r.out), "an endless loop is stopped at the time limit", `${r.status}\n${r.out}`);
await page.click("#reset");
r = await run();
report(r.status === "done" && /Hello, world!/.test(r.out), "and the next run works (a new worker)", `${r.status}\n${r.out}`);
if (process.argv[3]) await page.screenshot({ path: process.argv[3] });
report(errors.length === 0, "no page errors", errors.join("\n"));

await browser.close();
srv.close();
console.log(bad ? `${bad} FAILED` : "all passed");
process.exit(bad ? 1 : 0);
