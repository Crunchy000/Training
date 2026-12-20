// Durable objects, in the shape of Lab's (Lab PR 396, a PREVIEW: its
// bindings aren't wired yet). env.DURABLE is the function's first
// database's (env.DATABASES.shop.durable another's); each object has a
// kind and a name, and calls for one name run one at a time, in order:
//
//   counter("hits").add(1), .get()
//   sequence("orders").next()                  never the same number twice
//   limiter("ip:1.2.3.4", { capacity: 5, perSecond: 1 }).take(1)  -> { allowed, remaining }
//   lock("job").acquire({ holder, leaseMs })    -> { ok, holder, until }; .release(holder)
//   room("lobby").merge({ alice: "here" })      (null removes a key), .get()
//   object("game", "g1").apply({ $inc: { score: 3 } }, { when: { score: { $lt: 10 } } })  -> { applied, state }
//   .setAlarm(unixMs or null) on any of them
//
// Here each object is one document of the database's collection
// `durable` ({ kind, name, state, alarm }, its _id "kind:name"), read and
// written in the call's transaction; `object(...).apply` is a document
// update (Lab's own docs.rs, as the Documents lesson's calls are). The
// page runs one request at a time, so calls are in order by themselves.
// Alarms are kept but never fire in the course.

const COLUMNS = `(_id NOT NULL PRIMARY KEY CONSTRAINT "an _id is a string or an integer" CHECK (typeof(_id) IN ('text', 'integer')), doc TEXT NOT NULL CONSTRAINT "a document is a JSON object" CHECK (json_type(doc) = 'object'))`;
const KINDS = { counter: ["add", "get"], sequence: ["next", "get"], limiter: ["take", "get"], lock: ["acquire", "release", "get"], room: ["merge", "get"], object: ["apply", "get"] };

export class DurableError extends Error {
  constructor(message, code = "invalid") { super(message); this.code = code; }
}
const bad = (m) => { throw new DurableError(m); };
const num = (v, what) => (typeof v === "number" && Number.isFinite(v) ? v : bad(`${what} is a number`));
const plain = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

// One call: { durable: KIND, name, op, args, opts } on the sql.js `db`,
// with `run(db, sql, params)` and `docs` (Lab's document calls). The
// answer, as JSON.
export function runDurable(db, e, run, docs, made) {
  const exec = (sql, params = []) => { made.push([sql, params]); return run(db, sql, params); };
  const kind = e.durable, name = e.name, op = e.op, args = e.args ?? [], opts = e.opts ?? {};
  const isObject = kind === "object";
  if (!KINDS[kind]) bad(`${kind} is not a kind of durable object (${Object.keys(KINDS).join(", ")})`);
  if (typeof name !== "string" || !name || name.length > 256) bad("an object's name is a string of 1 to 256 characters");
  if (isObject && (typeof opts.kind !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(opts.kind))) bad("object(kind, name): a kind is 1 to 64 letters, digits, _ and -");
  if (op !== "setAlarm" && !KINDS[kind].includes(op)) bad(`a ${kind} has no ${op} (it has ${[...KINDS[kind], "setAlarm"].join(", ")})`);
  if (opts.answer !== undefined && opts.answer !== "durable" && opts.answer !== "memory") bad('answer is "durable" (the default) or "memory"');
  const id = isObject ? `object:${opts.kind}:${name}` : `${kind}:${name}`;

  exec(`CREATE TABLE IF NOT EXISTS durable ${COLUMNS}`);
  const read = () => { const r = exec("SELECT doc FROM durable WHERE _id = ?", [id]).rows[0]; return r ? JSON.parse(r[0]) : null; };
  const write = (d) => exec("INSERT INTO durable (_id, doc) VALUES (?, ?) ON CONFLICT (_id) DO UPDATE SET doc = excluded.doc", [id, JSON.stringify(d)]);
  const now = Date.now();
  const d = read() ?? { kind: isObject ? opts.kind : kind, name, state: null };

  if (op === "setAlarm") {
    const at = args[0];
    if (at !== null && !(typeof at === "number" && Number.isFinite(at))) bad("setAlarm takes a time (Unix milliseconds) or null");
    d.alarm = at; write(d);
    return { alarm: at };
  }
  if (op === "get") return d.state ?? (kind === "counter" ? 0 : kind === "sequence" ? 0 : kind === "room" ? {} : null);

  switch (kind) {
    case "counter": {
      const by = args.length ? num(args[0], "add's amount") : 1;
      d.state = (d.state ?? 0) + by; write(d);
      return d.state;
    }
    case "sequence": {
      d.state = (d.state ?? 0) + 1; write(d);
      return d.state;
    }
    case "limiter": {
      // A token bucket: `capacity` tokens, refilled at `perSecond`.
      const cap = num(opts.capacity, "a limiter's capacity"), rate = num(opts.perSecond, "a limiter's perSecond");
      const n = args.length ? num(args[0], "take's amount") : 1;
      const s = d.state ?? { tokens: cap, at: now };
      const tokens = Math.min(cap, s.tokens + ((now - s.at) / 1000) * rate);
      const allowed = tokens >= n;
      d.state = { tokens: allowed ? tokens - n : tokens, at: now }; write(d);
      return { allowed, remaining: Math.floor(d.state.tokens) };
    }
    case "lock": {
      const s = d.state;
      if (op === "acquire") {
        const a = args[0] ?? {};
        if (typeof a.holder !== "string" || !a.holder) bad("acquire({ holder, leaseMs }): a holder is a non-empty string");
        const lease = num(a.leaseMs, "leaseMs");
        if (s && s.until > now && s.holder !== a.holder) return { ok: false, holder: s.holder, until: s.until };
        d.state = { holder: a.holder, until: now + lease }; write(d);
        return { ok: true, ...d.state };
      }
      const holder = args[0];
      if (!s || s.until <= now || s.holder !== holder) return { ok: false };
      d.state = null; write(d);
      return { ok: true };
    }
    case "room": {
      const m = args[0];
      if (!plain(m)) bad("merge takes an object: { key: value } (null removes a key)");
      const s = { ...(d.state ?? {}) };
      for (const [k, v] of Object.entries(m)) { if (v === null) delete s[k]; else s[k] = v; }
      d.state = s; write(d);
      return s;
    }
    case "object": {
      // A document update on the state, if `when` (a filter on the state)
      // matches: MongoDB's operators, run by Lab's docs.rs.
      const [update, o = {}] = args;
      if (!plain(update) || !Object.keys(update).every((k) => k.startsWith("$"))) bad("apply takes an update of operators: { $inc: { score: 3 } }");
      if (o.when !== undefined && !plain(o.when)) bad("when is a filter on the state: { score: { $lt: 10 } }");
      if (d.state === null) { d.state = {}; write(d); }
      const under = (f) => Object.fromEntries(Object.entries(f).map(([k, v]) => (k.startsWith("$") ? [k, Array.isArray(v) ? v.map(under) : v] : [`state.${k}`, v])));
      const upd = Object.fromEntries(Object.entries(update).map(([k, v]) => [k, plain(v) ? Object.fromEntries(Object.entries(v).map(([f, x]) => [`state.${f}`, x])) : v]));
      const r = docs(db, { docs: "durable", update: { _id: id, ...under(o.when ?? {}) }, with: upd, many: false, upsert: false }, made);
      if (r.error !== undefined) throw new DurableError(r.error, "invalid");
      const applied = r.rows[0][0] > 0;
      return { applied, state: read().state };
    }
  }
}
