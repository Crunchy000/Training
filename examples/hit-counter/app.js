// A hit counter badge. Put it on any page:
//
//   <img src="https://badge.example.com/home.svg" alt="views">
//
// GET /PAGE.svg counts a view of PAGE and answers an SVG badge with the
// count. GET /PAGE.json reads the count without adding to it.
//
// Each page's count is a singleton counter, so two views at once are both
// counted. A limiter per visitor and page counts one view a minute, so
// refreshing the page doesn't run the number up.

const PAGE = /^\/([a-z0-9-]{1,40})\.(svg|json)$/;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const m = PAGE.exec(url.pathname);
    if (!m) return Response.json({ try: ["/home.svg", "/home.json"] }, { status: 404 });
    const [, page, kind] = m;
    const counter = env.SINGLETONS.counter(page);

    if (kind === "json") {
      return Response.json({ page, views: await counter.add(0) });   // add(0) reads it
    }

    // Who is looking: a cookie the badge sets, or ?visitor= when trying it with curl.
    const { visitor, isNew } = visitorOf(request, url);
    // A token bucket of 60 that fills at 1 a second, and a view costs 60:
    // one view counted a minute. (Rates are whole tokens a second.)
    const limit = env.SINGLETONS.limiter(`${page}:${visitor}`, { capacity: 60, perSecond: 1 });
    const { allowed } = await limit.take(60);
    // "memory": answered as soon as it has run, not once it is stored. A
    // crash can lose a view or two, which is fine for a hit counter.
    const views = allowed ? await counter.add(1, { answer: "memory" }) : await counter.add(0);
    console.log(`${page}: ${allowed ? "counted" : "not counted"} ${visitor}, ${views} views`);

    const headers = { "content-type": "image/svg+xml", "cache-control": "no-store" };
    if (isNew) headers["set-cookie"] = `visitor=${visitor}; Max-Age=31536000; Path=/; SameSite=None; Secure`;
    return new Response(badge("views", String(views)), { headers });
  },
};

function visitorOf(request, url) {
  const asked = url.searchParams.get("visitor");
  if (asked) return { visitor: asked.slice(0, 40), isNew: false };
  const cookie = /(?:^|;\s*)visitor=([\w-]{1,40})/.exec(request.headers.get("cookie") ?? "");
  if (cookie) return { visitor: cookie[1], isNew: false };
  return { visitor: crypto.randomUUID(), isNew: true };
}

// A badge in the shields.io style: a grey label, then a blue value.
function badge(label, value) {
  const w = (s) => 10 + s.length * 7;
  const a = w(label), b = w(value);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${a + b}" height="20" role="img" aria-label="${label}: ${value}">
  <rect width="${a}" height="20" fill="#555"/><rect x="${a}" width="${b}" height="20" fill="#0a7bbb"/>
  <g fill="#fff" font-family="Verdana,sans-serif" font-size="11" text-anchor="middle">
    <text x="${a / 2}" y="14">${label}</text><text x="${a + b / 2}" y="14">${value}</text>
  </g>
</svg>`;
}
