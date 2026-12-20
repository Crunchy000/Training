// A paste bin: text goes to object storage, and a table keeps the index.
//
//   GET  /                     a form, and the latest pastes
//   POST /                     a paste from the form: 303 to it
//   POST /api/pastes           a paste: the text as the body (any type), or
//                              JSON {"text", "title"}; 201 with its id and a
//                              token to delete it with
//   GET  /api/pastes           the latest pastes (the index)
//   GET  /ID                   the text itself
//   GET  /ID/info              its record, and its object's size and ETag
//   DELETE /ID?token=TOKEN     gone, object and record
//
// Why both: a record suits what you list, filter and sort (titles, sizes,
// times), and an object suits bytes, which can be megabytes. The object is
// pastes/ID in the tenant's object storage; the record is in Pastes.

const MAX = 512 * 1024;   // the gateway takes requests up to 1 MiB
const json = (v, status = 200) => Response.json(v, { status });

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean);

    if (parts.length === 0 && request.method === "GET") return new Response(home(await latest(env)), { headers: { "content-type": "text/html; charset=utf-8" } });
    if (parts.length === 0 && request.method === "POST") {
      const form = await request.formData();
      const made = await make(env, form.get("text") ?? "", form.get("title") ?? "");
      return made.error ? json({ error: made.error }, made.status) : Response.redirect(new URL(`/${made.id}`, url), 303);
    }

    if (parts[0] === "api" && parts[1] === "pastes" && parts.length === 2) {
      if (request.method === "GET") return json({ pastes: (await latest(env)).map(show) });
      if (request.method === "POST") {
        const type = request.headers.get("content-type") ?? "";
        const body = type.includes("json") ? await request.json().catch(() => ({})) : { text: await request.text() };
        const made = await make(env, body.text ?? "", body.title ?? "");
        return made.error ? json({ error: made.error }, made.status) : json(made, 201);
      }
    }

    const [id, what] = parts;
    if (!/^[A-Za-z0-9]{8}$/.test(id ?? "")) return json({ error: "not found" }, 404);
    const record = await recordOf(env, id);
    if (!record) return json({ error: `no paste ${id}` }, 404);

    if (!what && request.method === "GET") {
      const object = await env.OBJECTS.get(`pastes/${id}`);
      if (!object) return json({ error: `paste ${id} has no text` }, 404);
      return new Response(object.body, { headers: { "content-type": "text/plain; charset=utf-8", etag: object.httpEtag } });
    }
    if (what === "info" && request.method === "GET") {
      const head = await env.OBJECTS.head(`pastes/${id}`);   // its fields, not its bytes
      return json({ ...show(record), object: head && { key: head.key, size: head.size, etag: head.etag, uploaded: head.uploaded } });
    }
    if (!what && request.method === "DELETE") {
      if (url.searchParams.get("token") !== record.fields.DeleteToken) return json({ error: "that isn't this paste's token" }, 403);
      await env.OBJECTS.delete(`pastes/${id}`);
      await env.TABLES.Pastes.destroy(record.id);
      return new Response(null, { status: 204 });
    }
    return json({ error: "not found" }, 404);
  },
};

async function make(env, text, title) {
  text = String(text);
  if (!text.trim()) return { error: "a paste needs some text", status: 400 };
  const bytes = new TextEncoder().encode(text);
  if (bytes.length > MAX) return { error: `a paste is at most ${MAX / 1024} KiB`, status: 413 };
  // A random id, and "only if there's no object there yet": if two pastes
  // ever drew the same id, the second put answers null and draws again.
  let id;
  for (;;) {
    id = randomId(8);
    if (await env.OBJECTS.put(`pastes/${id}`, bytes, { httpMetadata: { contentType: "text/plain; charset=utf-8" }, onlyIf: { etagDoesNotMatch: "*" } })) break;
  }
  const token = randomId(24);
  await env.TABLES.Pastes.create({ Paste: id, Title: String(title).slice(0, 120) || firstLine(text), Size: bytes.length, Lines: text.split("\n").length, DeleteToken: token, Created: new Date().toISOString() });
  return { id, url: `/${id}`, size: bytes.length, deleteToken: token };
}

async function latest(env) {
  return env.TABLES.Pastes.select({ sort: [{ field: "Created", direction: "desc" }], maxRecords: 20, fields: ["Paste", "Title", "Size", "Lines", "Created"] }).all();
}

async function recordOf(env, id) {
  const [r] = await env.TABLES.Pastes.select({ filter: { Paste: id }, maxRecords: 1 }).firstPage();
  return r;
}

const show = (r) => ({ id: r.fields.Paste, title: r.fields.Title, size: r.fields.Size, lines: r.fields.Lines, created: r.fields.Created });
const firstLine = (text) => text.trim().split("\n")[0].slice(0, 60);

function randomId(n) {
  const abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
  return [...crypto.getRandomValues(new Uint8Array(n))].map((b) => abc[b % abc.length]).join("");
}

const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
function home(pastes) {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Paste bin</title>
<style>body{font:16px/1.5 system-ui,sans-serif;max-width:40rem;margin:0 auto;padding:1rem}textarea{width:100%;min-height:10rem;font:14px ui-monospace,monospace}input{width:100%}form{display:grid;gap:.5rem}</style></head>
<body><h1>Paste bin</h1>
<form method="post" action="/"><input name="title" placeholder="Title (optional)"><textarea name="text" placeholder="Paste something" required></textarea><button>Paste</button></form>
<h2>Latest</h2><ul>${pastes.map((p) => `<li><a href="/${esc(p.fields.Paste)}">${esc(p.fields.Title)}</a> · ${p.fields.Lines} lines</li>`).join("") || "<li>Nothing yet.</li>"}</ul></body></html>`;
}
