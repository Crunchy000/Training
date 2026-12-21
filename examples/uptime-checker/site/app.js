// site: a stand-in for the sites you'd watch, and for a chat webhook,
// so the example runs where the internet can't be reached (the course
// page). On Lemmas, point SITES and ALERT_URL at real ones instead.
//
//   GET  /ok         200
//   GET  /down       503
//   GET  /moved      301 to /ok (fetch follows it)
//   POST /webhook    an alert: printed to the log, 204

export default {
  async fetch(request) {
    const { pathname } = new URL(request.url);
    if (pathname === "/ok") return new Response("ok\n");
    if (pathname === "/down") return new Response("down for maintenance\n", { status: 503 });
    if (pathname === "/moved") return Response.redirect(new URL("/ok", request.url), 301);
    if (pathname === "/webhook" && request.method === "POST") {
      console.log("webhook:", (await request.json()).text);
      return new Response(null, { status: 204 });
    }
    return new Response("not found\n", { status: 404 });
  },
};
