// Turn each example (examples/NAME/example.json and its functions' code)
// into the shape of a lesson of the functions course: examples/examples.js,
// which the course's checks (functions/test.mjs) run on the simulated
// platform, in both languages. The examples are not on the course's page:
// they are read on GitHub.
//
//   node examples/build.mjs           write examples/examples.js
//   node examples/build.mjs --check   fail if it is not up to date (CI)
//
// Vendored packages are too big for examples.js (Flask is 2 MB), so each
// function's go to examples/packages/ID.NAME.LANG.json, { path: text },
// which the checks read when they deploy the example. That file is built
// (and not committed) in both modes, from whatever vendor.sh put there.
//
// example.json:
//   id, title, order      the lesson's id and title, and where it goes
//   summary               the lesson's text (HTML), above a link to the write-up
//   langs                 ["python", "javascript"] (default), or only one
//   twin                  for an example in one language, the id of the
//                         same app in the other (the page opens it when
//                         the language is switched)
//   fns                   [{ name, dir, db, databases, calls, fetch, obj,
//                         tail, vars, files, packages }]: each function's
//                         line (db, db=, call=, fetch=, obj=, tail=), `vars`
//                         its environment (env=), and its code: DIR/app.py
//                         and DIR/app.js (dir defaults to "."), `files`,
//                         more files beside them, by language, and
//                         `packages`, folders of vendored packages beside
//                         them (their .py files; not committed: the
//                         example's vendor.sh puts them there)
//   tries                 the requests to try, in order: { method, url,
//                         body, form } (form: the body is a form's fields)
//   expect                the status each try answers (the course's checks)
//   expectPage            the same in a browser that follows redirects, if
//                         it differs (not checked now the examples are
//                         off the page)
import { readFileSync, readdirSync, writeFileSync, existsSync, statSync, mkdirSync } from "node:fs";
import { join, dirname, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "examples.js"), pkgs = join(here, "packages");
const REPO = "https://github.com/Crunchy000/Training/tree/main/examples";
const FILE = { python: "app.py", javascript: "app.js" }, KEY = { python: "py", javascript: "js" };

const lessons = [];
for (const name of readdirSync(here).sort()) {
  const dir = join(here, name), meta = join(dir, "example.json");
  if (!statSync(dir).isDirectory() || !existsSync(meta)) continue;
  const ex = JSON.parse(readFileSync(meta, "utf8"));
  const langs = ex.langs ?? ["python", "javascript"];
  const fns = ex.fns.map((f) => {
    const fdir = join(dir, f.dir ?? ".");
    const fn = { name: f.name };
    for (const k of ["db", "databases", "calls", "vars", "fetch", "obj", "tail"]) if (f[k] !== undefined) fn[k] = f[k];
    for (const lang of langs) {
      const p = join(fdir, FILE[lang]);
      if (!existsSync(p)) throw new Error(`${name}: ${f.name} has no ${FILE[lang]} (${p})`);
      fn[KEY[lang]] = readFileSync(p, "utf8");
      const more = f.files?.[lang] ?? [];
      if (more.length) fn[`${KEY[lang]}Files`] = Object.fromEntries(more.map((m) => [m, readFileSync(join(fdir, m), "utf8")]));
      const vendored = f.packages?.[lang] ?? [];
      if (vendored.length) {
        const file = `${ex.id}.${f.name}.${lang}.json`;
        fn[`${KEY[lang]}Packages`] = `packages/${file}`;
        const missing = vendored.filter((d) => !existsSync(join(fdir, d)));
        if (missing.length) { console.warn(`${name}: ${missing.join(", ")} not there (run examples/${name}/vendor.sh): examples/packages/${file} not written`); continue; }
        const files = {};
        const walk = (d) => { for (const e of readdirSync(d).sort()) { const q = join(d, e); if (statSync(q).isDirectory()) walk(q); else if (/\.(py|pyi|typed)$/.test(e)) files[relative(fdir, q)] = readFileSync(q, "utf8"); } };
        for (const d of vendored) walk(join(fdir, d));
        mkdirSync(pkgs, { recursive: true });
        writeFileSync(join(pkgs, file), JSON.stringify(files));
        console.log(`examples/packages/${file}: ${Object.keys(files).length} files, ${Math.round(JSON.stringify(files).length / 1024)} KiB`);
      }
    }
    return fn;
  });
  const readme = `${REPO}/${name}`;
  lessons.push({
    order: ex.order ?? 99,
    lesson: {
      id: ex.id, title: ex.title, group: "Examples", langs, ...(ex.twin ? { twin: ex.twin } : {}),
      text: `${ex.summary}\n<p class="readme"><a href="${readme}#readme" target="_blank" rel="noopener">Read the walkthrough</a>: the code explained, how to deploy it on Lab, and exercises.</p>`,
      readme, fns, tries: ex.tries, expect: ex.expect, ...(ex.expectPage ? { expectPage: ex.expectPage } : {}),
    },
  });
}
lessons.sort((a, b) => a.order - b.order);
const text = `// Generated by examples/build.mjs from examples/*/: do not edit here.
// The example apps, in the shape of the course's lessons, for its checks (functions/test.mjs).
export const EXAMPLES = ${JSON.stringify(lessons.map((l) => l.lesson), null, 1)};
`;
if (process.argv.includes("--check")) {
  const now = existsSync(out) ? readFileSync(out, "utf8") : "";
  if (now !== text) { console.error("examples/examples.js is out of date: run node examples/build.mjs"); process.exit(1); }
  console.log(`examples/examples.js: up to date (${lessons.length} examples)`);
} else {
  writeFileSync(out, text);
  console.log(`examples/examples.js: ${lessons.length} examples`);
}
