// A table explorer: HTML pages to look through a database's tables, and
// to make, change and delete records. Point it at another function's
// database (db=blog on its line) to see what that app keeps.
//
//   GET  /                        the tables (EXPLORE in its environment), and a box to open any
//   GET  /t?name=TABLE            303 to /t/TABLE (the box)
//   GET  /t/TABLE                 a page of records: ?filter=JSON, ?sort=FIELD&dir=desc, ?offset=
//   POST /t/TABLE                 a new record, from a form's fields JSON: 303 to it
//   GET  /t/TABLE/ID              one record, as JSON in a form to change it
//   POST /t/TABLE/ID              save (replace its fields) or delete it: 303 back
//   POST /seed                    Authors and Books to look at, if there are none
//
// Every page wants Basic credentials: ADMIN_USER and ADMIN_PASSWORD from
// the function's environment (its env= file). Lemmas has no call that lists a
// database's tables, so EXPLORE names them ("Books,Authors"); any other
// can be opened by name.

const PAGE = 20;
const html = (body, status = 200) => new Response(body, { status, headers: { "content-type": "text/html; charset=utf-8" } });
const back = (to) => new Response(null, { status: 303, headers: { location: to } });

export default {
  async fetch(request, env) {
    const denied = await admin(request, env);
    if (denied) return denied;
    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    try {
      if (parts.length === 0) return html(home(await tablesOf(env)));
      if (parts[0] === "seed" && request.method === "POST") return seed(env);
      if (parts.length === 1 && parts[0] === "t" && url.searchParams.get("name")) return back(tableUrl(url.searchParams.get("name")));
      if (parts[0] === "t" && parts[1]) {
        const name = parts[1], table = env.TABLES[name];
        if (parts.length === 2 && request.method === "GET") return html(await browse(table, name, url.searchParams));
        if (parts.length === 2 && request.method === "POST") {
          const fields = fieldsFrom((await request.formData()).get("fields"));
          if (typeof fields === "string") return html(page("Not saved", `<p class="bad">${esc(fields)}</p><p><a href="${tableUrl(name)}">Back to ${esc(name)}</a></p>`), 400);
          const made = await table.create(fields);
          return back(`${tableUrl(name)}/${encodeURIComponent(made.id)}`);
        }
        if (parts.length === 3 && request.method === "GET") return html(one(name, await table.find(parts[2])));
        if (parts.length === 3 && request.method === "POST") {
          const form = await request.formData(), id = parts[2];
          if (form.get("action") === "delete") {
            await table.destroy(id);
            return back(tableUrl(name));
          }
          const fields = fieldsFrom(form.get("fields"));
          if (typeof fields === "string") return html(page("Not saved", `<p class="bad">${esc(fields)}</p><p><a href="${tableUrl(name)}/${encodeURIComponent(id)}">Back to the record</a></p>`), 400);
          // replace: the fields in the form are all the record keeps, so a
          // field taken out of the JSON is emptied.
          await table.replace(id, fields);
          return back(`${tableUrl(name)}/${encodeURIComponent(id)}`);
        }
      }
      return html(page("Not found", `<p>Nothing at ${esc(url.pathname)}. <a href="/">The tables</a></p>`), 404);
    } catch (err) {
      // The db task's codes say what went wrong: a filter it can't read
      // is LEMMAS_INVALID, a record that isn't there LEMMAS_NOT_FOUND.
      const to = parts[1] ? `<a href="${tableUrl(parts[1])}">Back to ${esc(parts[1])}</a>` : `<a href="/">The tables</a>`;
      if (err instanceof DbError && (err.code === "LEMMAS_INVALID" || err.code === "LEMMAS_TYPE")) return html(page("Refused", `<p class="bad">${esc(err.message)}</p><p>${to}</p>`), 400);
      if (err instanceof DbError && err.code === "LEMMAS_NOT_FOUND") return html(page("Not found", `<p>${esc(err.message)}</p><p><a href="/">The tables</a></p>`), 404);
      throw err;
    }
  },
};

// ---- the pages ----------------------------------------------------------------

// The tables EXPLORE names, each with how many records it has: up to 100
// are counted (one page of ids), past that it says "100+".
async function tablesOf(env) {
  const names = (env.EXPLORE ?? "").split(",").map((s) => s.trim()).filter(Boolean);
  return Promise.all(names.map(async (name) => {
    const p = await env.TABLES[name].select({ fields: [], pageSize: 100 }).page();
    return { name, count: p.offset ? "100+" : String(p.records.length) };
  }));
}

function home(tables) {
  const rows = tables.map((t) => `<tr><td><a href="${tableUrl(t.name)}">${esc(t.name)}</a></td><td>${esc(t.count)}</td></tr>`).join("");
  return page("Tables", `
<table><tr><th>Table</th><th>Records</th></tr>${rows || `<tr><td colspan="2">EXPLORE names none: set it in the function's environment, such as EXPLORE=Books,Authors</td></tr>`}</table>
<form method="get" action="/t">
  <label>Open a table by name <input name="name" required maxlength="64"></label> <button>Open</button>
</form>
<form method="post" action="/seed"><button>Seed Authors and Books</button> <span class="muted">(if Books is empty)</span></form>`);
}

// A page of records. Unsorted, records come in the order they were made;
// the next page starts after the last one shown (the offset the db task
// answers), so a record made meanwhile is neither shown twice nor missed.
async function browse(table, name, q) {
  const filterText = q.get("filter") ?? "", sort = q.get("sort") ?? "", dir = q.get("dir") === "desc" ? "desc" : "asc";
  const opts = { pageSize: PAGE };
  if (filterText.trim()) {
    try { opts.filter = JSON.parse(filterText); } catch { throw new DbError(`the filter isn't JSON: ${filterText}`, "refused", { code: "LEMMAS_INVALID" }); }
  }
  if (sort) opts.sort = [{ field: sort, direction: dir }];
  const { records, offset } = await table.select(opts).page(q.get("offset") || undefined);

  // The columns: every field these records have, in the order first seen.
  const cols = [...new Set([...(sort ? [sort] : []), ...records.flatMap((r) => Object.keys(r.fields))])];
  const link = (more) => { const p = new URLSearchParams({ ...(filterText ? { filter: filterText } : {}), ...(sort ? { sort, dir } : {}), ...more }); return `${tableUrl(name)}?${p}`; };
  const head = cols.map((c) => {
    const next = c === sort && dir === "asc" ? "desc" : "asc";
    const mark = c === sort ? (dir === "asc" ? " ▲" : " ▼") : "";
    return `<th><a href="${esc(`${tableUrl(name)}?${new URLSearchParams({ ...(filterText ? { filter: filterText } : {}), sort: c, dir: next })}`)}">${esc(c)}${mark}</a></th>`;
  }).join("");
  const rows = records.map((r) => `<tr><td><a href="${tableUrl(name)}/${encodeURIComponent(r.id)}"><code>${esc(r.id)}</code></a></td>${cols.map((c) => `<td>${cell(r.fields[c])}</td>`).join("")}</tr>`).join("");
  const n = +(q.get("n") ?? 0);
  return page(name, `
<p><a href="/">All tables</a></p>
<form method="get" action="${tableUrl(name)}" class="row">
  <input name="filter" value="${esc(filterText)}" placeholder='a filter, as JSON: {"Year": {">": 1970}}' size="40">
  ${sort ? `<input type="hidden" name="sort" value="${esc(sort)}"><input type="hidden" name="dir" value="${dir}">` : ""}
  <button>Filter</button> <a href="${tableUrl(name)}">clear</a>
</form>
<div class="wrap"><table><tr><th>id</th>${head}</tr>${rows || `<tr><td>No records${filterText ? " match" : ""}.</td></tr>`}</table></div>
<p class="muted">Records ${records.length ? `${n + 1} to ${n + records.length}` : "none"}.
${n ? `<a href="${esc(link({}))}">First page</a>` : ""} ${offset ? `<a href="${esc(link({ offset, n: n + records.length }))}">Next page</a>` : ""}</p>
<h2>New record</h2>
<form method="post" action="${tableUrl(name)}">
  <textarea name="fields" required placeholder='{"Title": "Kindred", "Year": 1979}'></textarea>
  <button>Create</button>
</form>`);
}

function one(name, r) {
  const at = `${tableUrl(name)}/${encodeURIComponent(r.id)}`;
  return page(`${name} / ${r.id}`, `
<p><a href="${tableUrl(name)}">Back to ${esc(name)}</a> · made ${esc(r.createdTime)}</p>
<form method="post" action="${at}">
  <textarea name="fields" required>${esc(JSON.stringify(r.fields, null, 2))}</textarea>
  <button name="action" value="save">Save</button>
  <span class="muted">The fields here are all it keeps: take one out to empty it.</span>
</form>
<form method="post" action="${at}">
  <label><input type="checkbox" required> I mean it</label>
  <button name="action" value="delete">Delete this record</button>
</form>`);
}

async function seed(env) {
  if ((await env.TABLES.Books.select({ maxRecords: 1 }).firstPage()).length) return Response.json({ seeded: 0, note: "Books has records already" });
  const authors = await env.TABLES.Authors.create([
    { Name: "Ursula K. Le Guin", Born: 1929, Country: "US" },
    { Name: "Octavia E. Butler", Born: 1947, Country: "US" },
    { Name: "Stanisław Lem", Born: 1921, Country: "PL" },
  ]);
  const books = await env.TABLES.Books.create([
    { Title: "The Dispossessed", Author: "Ursula K. Le Guin", Year: 1974, Tags: ["utopia", "physics"], Rating: 5 },
    { Title: "The Left Hand of Darkness", Author: "Ursula K. Le Guin", Year: 1969, Tags: ["gender"], Rating: 5 },
    { Title: "A Wizard of Earthsea", Author: "Ursula K. Le Guin", Year: 1968, Tags: ["magic"], Rating: 4 },
    { Title: "Parable of the Sower", Author: "Octavia E. Butler", Year: 1993, Tags: ["climate"], Rating: 5 },
    { Title: "Solaris", Author: "Stanisław Lem", Year: 1961, Tags: ["contact"], Rating: 4 },
    { Title: "The Cyberiad", Author: "Stanisław Lem", Year: 1965, Tags: ["robots", "humour"] },
  ]);
  return Response.json({ seeded: authors.length + books.length }, { status: 201 });
}

// ---- helpers --------------------------------------------------------------------

const tableUrl = (name) => `/t/${encodeURIComponent(name)}`;
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
// A value as a cell: text as it is, anything else as JSON, cut at 80.
function cell(v) {
  if (v === undefined) return "";
  const s = typeof v === "string" ? v : JSON.stringify(v);
  return esc(s.length > 80 ? s.slice(0, 79) + "…" : s);
}
// A form's fields JSON: an object, or what is wrong with it (a string).
function fieldsFrom(text) {
  let f;
  try { f = JSON.parse(text ?? ""); } catch (e) { return `the fields aren't JSON: ${e.message}`; }
  if (f === null || typeof f !== "object" || Array.isArray(f)) return 'the fields are a JSON object, such as {"Title": "Kindred"}';
  return f;
}

// Basic credentials, against ADMIN_USER and ADMIN_PASSWORD. Each side is
// hashed first and the hashes compared in full, so the time an answer
// takes says nothing about how much of a guess was right.
async function admin(request, env) {
  if (!env.ADMIN_USER || !env.ADMIN_PASSWORD) return new Response("the explorer is off: set ADMIN_USER and ADMIN_PASSWORD in the function's env= file", { status: 503 });
  const m = /^Basic\s+(.+)$/i.exec(request.headers.get("authorization") ?? "");
  let given = "";
  try { given = m ? atob(m[1]) : ""; } catch {}
  if (m && await same(given, `${env.ADMIN_USER}:${env.ADMIN_PASSWORD}`)) return null;
  return new Response("Unauthorized", { status: 401, headers: { "www-authenticate": 'Basic realm="table explorer"' } });
}
async function same(a, b) {
  const h = async (s) => new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
  const [x, y] = await Promise.all([h(a), h(b)]);
  let d = 0;
  for (let i = 0; i < x.length; i++) d |= x[i] ^ y[i];
  return d === 0;
}

function page(title, body) {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${esc(title)} · table explorer</title>
<style>${CSS}</style></head><body><header><a href="/">Table explorer</a></header><main><h1>${esc(title)}</h1>${body}</main></body></html>`;
}
const CSS = `body{font:15px/1.5 system-ui,sans-serif;margin:0 auto;padding:1rem;max-width:72rem;color:#222}
header{border-bottom:1px solid #ddd;padding-bottom:.4rem;font-weight:700}header a{color:inherit;text-decoration:none}
table{border-collapse:collapse;margin:.8rem 0;width:100%}th,td{border:1px solid #ddd;padding:.25rem .5rem;text-align:left;vertical-align:top}
th{background:#f4f4f4}th a{color:inherit}a{color:#0a58ca}code{font-size:.85em}.muted{color:#666}.bad{color:#b00020}
.wrap{overflow-x:auto}td{max-width:24rem}form{margin:.6rem 0}.row{display:flex;gap:.5rem;align-items:center}textarea{display:block;width:100%;min-height:9rem;font:13px ui-monospace,monospace;margin-bottom:.4rem}
input,button,textarea{font-size:inherit;padding:.3rem}`;
