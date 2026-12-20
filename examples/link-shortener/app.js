// A link shortener. A short link is a record in the table Links:
// { Slug, Url, Clicks }.
//
//   POST /api/links {"url", "slug"?}   make one (no slug: one is made up)
//   GET  /api/links                    every link, the most clicked first
//   GET  /api/links/SLUG               one link
//   GET  /SLUG                         a 302 to its Url, counting the click
//
// Tables have no unique indexes yet, so a slug is claimed with a singleton
// first: calls on one singleton run one at a time, so only one claim of a
// name can ever win.

const SLUG = /^[a-z0-9-]{1,40}$/;
const json = (v, status = 200) => Response.json(v, { status });

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const links = env.TABLES.Links;
    const parts = url.pathname.split("/").filter(Boolean);

    if (parts[0] === "api" && parts[1] === "links") {
      if (parts.length === 2 && request.method === "POST") return make(env, await request.json().catch(() => ({})));
      if (parts.length === 2 && request.method === "GET") {
        const all = await links.select({ sort: [{ field: "Clicks", direction: "desc" }], fields: ["Slug", "Url", "Clicks"] }).all();
        return json({ count: all.length, links: all.map(show) });
      }
      if (parts.length === 3 && request.method === "GET") {
        const link = await bySlug(links, parts[2]);
        return link ? json(show(link)) : json({ error: `no link ${parts[2]}` }, 404);
      }
      return json({ error: "not found" }, 404);
    }

    if (parts.length === 1 && request.method === "GET") {
      const link = await bySlug(links, parts[0]);
      if (!link) return json({ error: `no link ${parts[0]}` }, 404);
      // Atomic: two clicks at once are both counted (an empty field counts as 0).
      await links.increment(link.id, { Clicks: 1 });
      return Response.redirect(link.fields.Url, 302);
    }

    return json({ try: ["POST /api/links", "GET /api/links", "GET /SLUG"] }, 404);
  },
};

async function make(env, { url, slug }) {
  if (!isWebAddress(url)) return json({ error: "url must be an http:// or https:// address" }, 400);
  if (slug !== undefined && !SLUG.test(slug)) return json({ error: "a slug is 1 to 40 of a-z, 0-9 and -" }, 400);

  if (slug) {
    if (!(await claim(env, slug))) return json({ error: `${slug} is taken` }, 409);
  } else {
    // A made-up slug: the next number of a sequence (never given twice), in base 36.
    do slug = (await env.SINGLETONS.sequence("slugs").next()).toString(36);
    while (!(await claim(env, slug)));   // someone may have picked it by hand
  }
  const link = await env.TABLES.Links.create({ Slug: slug, Url: url, Clicks: 0 });
  return json(show(link), 201);
}

// Take a slug for good, or learn that it's taken: the first claim sets
// `taken`, and every later one finds it set and changes nothing.
async function claim(env, slug) {
  const r = await env.SINGLETONS.get("slug", slug).apply({ $set: { taken: true } }, { when: { taken: { $ne: true } } });
  return r.applied;
}

async function bySlug(links, slug) {
  const [link] = await links.select({ filter: { Slug: slug }, maxRecords: 1 }).firstPage();
  return link;
}

function isWebAddress(s) {
  try { return ["http:", "https:"].includes(new URL(s).protocol); } catch { return false; }
}

const show = (r) => ({ slug: r.fields.Slug, url: r.fields.Url, clicks: r.fields.Clicks ?? 0, created: r.createdTime });
