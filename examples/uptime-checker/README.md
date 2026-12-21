# Uptime checker

Three functions that work together to watch some websites, and a fourth
that stands in for the websites in the course page:

| Function | Its line says | What it does |
|---|---|---|
| [`status`](status/) | `db=uptime call=probe` | the public page: each site's state and uptime, the alerts, and `POST /check` to check now |
| [`probe`](probe/) | `db=uptime fetch=10 tail=alerts` | checks each site with an outgoing request, keeps each result in `Checks`, and prints `UP ...` or `DOWN ...` |
| [`alerts`](alerts/) | `db=uptime fetch=1` | probe's **tail function**: Lemmas posts probe's log to it, and each `DOWN` line becomes an alert, kept in `Alerts` and posted to a webhook |
| [`site`](site/) | | a stand-in: `/ok`, `/down` (503), `/moved` (301 to `/ok`), and `/webhook` |

Each folder has `app.js` and `app.py`, which do the same thing.

**Try it in the browser:** [JavaScript](https://crunchy000.github.io/Lab/functions/#javascript/ex-uptime-checker)
or [Python](https://crunchy000.github.io/Lab/functions/#python/ex-uptime-checker).
The Log shows the whole chain for one `POST /check`: status calls probe,
probe fetches each site, probe's log goes to alerts, and alerts posts to
the webhook. The course page can't reach the internet, so
`https://example.com/` is down there, with `destination-not-found`.

## What it shows

- **Calls between functions**: `call("probe", "/run", init)` (Python:
  `wasi_http.call`), allowed by `call=probe` on status's line.
- **Outgoing requests**: `fetch(url)` (Python: `wasi_http.fetch`),
  allowed by `fetch=N`, with redirects followed and errors with a `code`.
- **Tail functions**: `tail=alerts` on probe's line, and what a batch of
  log lines looks like when it arrives.
- **A shared database**: all three say `db=uptime`, so they read and
  write the same tables.
- **Environment variables**: the list of sites, a key, and a webhook URL,
  from `env=` files.

## The code

### status calls probe

```js
const res = await call("probe", "/run", { method: "POST", headers: { authorization: `Bearer ${env.PROBE_KEY}` } });
return Response.json(await res.json(), { status: res.status });
```

`call(name, path, init)` takes the same `init` as `fetch` and answers
probe's `Response`. It doesn't go out to the internet and back: the node's
egress task hands it straight to probe on the same node. A name that
isn't on the caller's `call=` is refused with `HTTP-request-denied`.

Lemmas doesn't tell probe who called it. That's on purpose: probe also has a
public address, and a header naming the caller could be forged by anyone
on the internet. So probe wants a key that only status has, from the
`env=` file they share:

```js
if (request.headers.get("authorization") !== `Bearer ${env.PROBE_KEY}`) {
  return Response.json({ error: "probe takes calls from status only" }, { status: 401 });
}
```

### probe fetches each site

```js
try {
  const res = await fetch(site, { headers: { "user-agent": "lemmas-uptime/1" } });
  results.push({ Site: site, Up: res.ok, Status: res.status, Ms: Date.now() - t0, At: at });
} catch (e) {
  results.push({ Site: site, Up: false, Error: e.code, Ms: Date.now() - t0, At: at });
}
```

`fetch=10` on probe's line lets each request it serves make 10 outgoing
requests, and each redirect followed counts as one. The 11th is refused,
and so is an address that isn't public (`destination-IP-prohibited`): a
function can't reach your private network. A request that gets no answer
at all throws a `TypeError` whose `code` is wasi:http's name for what
went wrong. That's what goes in the `Error` field. In Python it's an
`HTTPError` with the same `code`.

The results go into `Checks` with one `create` of up to 10 records.
Then probe prints a line for each site:

```text
UP http://site.lemmas.test/ok 200 8ms
DOWN http://site.lemmas.test/down 503
DOWN https://example.com/ destination-not-found
```

### alerts reads probe's log

`tail=alerts` on probe's line makes alerts probe's **tail function**.
Probe's log goes on as before, and it never waits for its tail. Lemmas's
tail task, on each node, reads the log and posts it to alerts in
batches: once the first new line has waited `flush_ms` (1 second by
default) or there are `batch_kib` (64 KiB) of them. A batch is grouped by
run, with how each run ended:

```json
{"function": "probe", "dropped_lines": 0, "lost_bytes": 0, "events": [
  {"run": 17, "outcome": "ok", "cpu_us": 8120, "wall_us": 9311, "error": null,
   "logs": [{"time": "2026-12-20T20:19:59.554Z", "offset": 5120, "core": false,
             "line": "DOWN http://site.lemmas.test/down 503"}]}]}
```

alerts keeps the lines it cares about, and also raises an alert for a run
whose `outcome` isn't `ok` (`exceeded_cpu`, `crash`, `exit`) and for
lines dropped because it fell behind:

```js
for (const ev of batch.events) {
  for (const l of ev.logs) {
    const m = /^DOWN (\S+) (.*)$/.exec(l.line);
    if (m) alerts.push({ Site: m[1], Problem: m[2], At: l.time, Run: ev.run });
  }
  if (ev.outcome && ev.outcome !== "ok") alerts.push({ ... });
}
```

Then it saves them and posts them to `ALERT_URL`, a Slack or Discord
incoming webhook, with its own `fetch` (`fetch=1`). If the webhook
fails, alerts answers 502. Lemmas counts any answer but a 2xx as a dropped
batch, sends nothing for a second (doubling up to 30), and the next batch
says how many lines were dropped.

The rules Lemmas enforces, so a tail can't become a loop or a hole:

- A tail is another function of the **same tenant**, with no tail of its
  own, and no `call=` may name it. The registry won't boot otherwise.
- Only the tail task can reach a tail. Through the gateway it's a 404, so
  nobody on the internet can post a fake batch to it.
- A tail's own log goes to object storage, never to another tail.
- It runs on the same runners as any request, and its CPU counts as its
  tenant's.

The course page delivers the batch right after each request instead of a
second later, so you can see it in the same Log entry.

### What's missing: a schedule

Nothing runs probe every minute yet. Singletons can hold an alarm, but
Lemmas doesn't fire alarms yet. Until it does, run `POST /check` from
outside on a timer: a cron job, a GitHub Actions schedule, or an uptime
service pointed at it, which is a nice irony.

## Run it on Lemmas

1. **The tenant lines** ([`registry.txt`](registry.txt)), and the node's
   tail task. Put `PROBE_KEY` and `SITES` in `uptime.env` and
   `ALERT_URL` in `alerts.env`:

   ```text
   status  tenant=20 key=KEY code=/app db=uptime call=probe env=/secrets/20/uptime.env jsrt status
   probe   tenant=20 key=KEY code=/app db=uptime fetch=10 tail=alerts env=/secrets/20/uptime.env jsrt probe
   alerts  tenant=20 key=KEY code=/app db=uptime fetch=1 env=/secrets/20/alerts.env jsrt alerts
   ```

   The `site` function is only for the course page. Leave it out.

2. **Deploy** each function's folder under its own name:

   ```sh
   for f in status probe alerts; do
     lemmas --deploy http://DEPLOY-SERVICE:8090 --key $f.key --as $f deploy $f
   done
   ```

3. **Try it:**

   ```sh
   curl -s -X POST https://status.lemmas.example.com/check
   curl -s https://status.lemmas.example.com/
   curl -s https://status.lemmas.example.com/alerts
   ```

4. **Check it every minute** from any machine with cron:

   ```text
   * * * * *  curl -fsS -X POST https://status.lemmas.example.com/check > /dev/null
   ```

5. **Look at the history** with `lemmas db records uptime Checks
   '{"Up": false}' --sort -At`, or write the tables to Parquet and ask
   DuckDB for uptime by day: `lemmas db snapshot uptime daily --parquet`.

## Exercises

1. Alert on changes, not on every failed check: keep each site's last
   state in a singleton (`env.SINGLETONS.get("site", url)`), and only
   alert when it goes from up to down or back. Send a "recovered" message
   too.
2. Make probe check the sites at the same time instead of one after
   another: `Promise.all` in JS. Lemmas lets a request have six outgoing
   requests open at once, and a seventh waits for one to finish.
3. Mark a site as slow when it takes over a second, and show the average
   response time over the last 20 checks on the status page.
4. Keep the list of sites in a table instead of `SITES`, with a form on
   the status page to add one, behind a password.
