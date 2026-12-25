// The functions course: each lesson is a small app of one or more
// functions, in Python and in JavaScript, with requests to try in the
// browser. `fns[].db` is `db` on the function's tenant line (its own
// database: a durable object), `databases` is `db=NAME,...` (shared ones,
// as D1's are), `calls` is `call=NAME,...`, and a lesson with `hidden` is kept but not
// shown. The example apps (examples/, built into examples.js) come after
// the lessons.
import { EXAMPLES } from "./examples.js";

const COURSE = [
  {
    id: "hello",
    title: "A function",
    text: `<p>A function is a small program that answers HTTP requests. Lab runs each one on demand: a request comes in, the function's code runs from a fresh copy, and its answer goes back. Nothing else is kept between requests, unless the function keeps it in a database (later lessons).</p>
<p>In <b>Python</b> the function is <code>handle(request)</code> in <code>app.py</code>. Return a <code>dict</code> or <code>list</code> and it goes out as JSON; a <code>str</code> is text. In <b>JavaScript</b> it is the <code>fetch(request, env, ctx)</code> method of <code>app.js</code>'s default export, as on Cloudflare Workers, and it returns a <code>Response</code>.</p>
<p>Each function has an address, <code>http://NAME.lab.test/</code>. Open it in the browser on the right: JSON answers are pretty-printed and fold. Then change the code and press Go again: every request runs what is in the editor.</p>`,
    fns: [{
      name: "hello",
      py: `def handle(request):
    name = request.query.get("name", "world")
    print("hello was asked for", request.path)   # print() goes to the log
    return {
        "hello": name,
        "method": request.method,
        "path": request.path,
        "query": request.query,
        "browser": request.headers.get("user-agent"),
    }
`,
      js: `export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    const name = url.searchParams.get("name") ?? "world";
    console.log("hello was asked for", url.pathname);  // goes to the log
    return Response.json({
      hello: name,
      method: request.method,
      path: url.pathname,
      query: Object.fromEntries(url.searchParams),
      browser: request.headers.get("user-agent"),
    });
  },
};
`,
    }],
    tries: [
      { url: "http://hello.lab.test/" },
      { url: "http://hello.lab.test/greet?name=Ada" },
    ],
  },
  {
    id: "routes",
    title: "Routes, methods and status codes",
    text: `<p>One function usually answers several paths and methods. Look at the method and the path, and answer with the right <b>status code</b>: 200 for a good read, 201 when something was made, 400 when the request is wrong, 404 when there is nothing there.</p>
<p>In Python, return <code>(body, status)</code> or <code>(body, status, headers)</code>. In JavaScript, pass <code>{ status }</code> to <code>Response.json</code> or <code>new Response</code>.</p>
<p>Use the method menu in the browser's bar to send a <code>POST</code> with a JSON body. This function has nowhere to keep what it is sent yet, so it only echoes it back.</p>`,
    fns: [{
      name: "books",
      py: `import json

BOOKS = [
    {"id": 1, "title": "The Hobbit", "year": 1937},
    {"id": 2, "title": "Dune", "year": 1965},
]


def handle(request):
    if request.path == "/books" and request.method == "GET":
        return {"books": BOOKS}

    if request.path.startswith("/books/") and request.method == "GET":
        wanted = request.path.removeprefix("/books/")
        for book in BOOKS:
            if str(book["id"]) == wanted:
                return book
        return {"error": f"no book {wanted}"}, 404

    if request.path == "/books" and request.method == "POST":
        try:
            book = request.json()
        except json.JSONDecodeError:
            return {"error": "send a JSON body"}, 400
        if not isinstance(book, dict) or "title" not in book:
            return {"error": "a book needs a title"}, 400
        return {"made": book, "note": "not kept: see the database lessons"}, 201

    return {"error": "not found", "try": ["/books", "/books/1"]}, 404
`,
      js: `const BOOKS = [
  { id: 1, title: "The Hobbit", year: 1937 },
  { id: 2, title: "Dune", year: 1965 },
];

export default {
  async fetch(request) {
    const { pathname } = new URL(request.url);

    if (pathname === "/books" && request.method === "GET") {
      return Response.json({ books: BOOKS });
    }

    if (pathname.startsWith("/books/") && request.method === "GET") {
      const wanted = pathname.slice("/books/".length);
      const book = BOOKS.find((b) => String(b.id) === wanted);
      if (book) return Response.json(book);
      return Response.json({ error: \`no book \${wanted}\` }, { status: 404 });
    }

    if (pathname === "/books" && request.method === "POST") {
      let book;
      try {
        book = await request.json();
      } catch {
        return Response.json({ error: "send a JSON body" }, { status: 400 });
      }
      if (typeof book !== "object" || book === null || !("title" in book)) {
        return Response.json({ error: "a book needs a title" }, { status: 400 });
      }
      return Response.json({ made: book, note: "not kept: see the database lessons" }, { status: 201 });
    }

    return Response.json({ error: "not found", try: ["/books", "/books/1"] }, { status: 404 });
  },
};
`,
    }],
    tries: [
      { url: "http://books.lab.test/books" },
      { url: "http://books.lab.test/books/2" },
      { url: "http://books.lab.test/books/9" },
      { method: "POST", url: "http://books.lab.test/books", body: `{"title": "Emma", "year": 1815}` },
      { method: "POST", url: "http://books.lab.test/books", body: `not json` },
    ],
  },
  {
    id: "calls",
    title: "Calling another function",
    text: `<p>Functions of one tenant can call each other. The caller names the function, not an address: <code>call("prices", "/apple")</code>. Lab's egress task routes the call to wherever that function runs, and retries what cannot have reached it yet.</p>
<p>A function may call only the functions its tenant line names in <code>call=</code> (shown above the editor), and at most 32 times for each request it serves. The callee sees who called in the <code>x-lemmas-caller</code> header.</p>
<p>Here <code>shop</code> works out a basket's price by calling <code>prices</code> for each item. Open the log below the browser to see each call and how long it took. Try an item that is not on the list, and try calling a function that is not in <code>call=</code>.</p>`,
    fns: [{
      name: "shop",
      calls: ["prices"],
      py: `from wasi_http import call


def handle(request):
    items = [i for i in request.query.get("items", "apple,pear").split(",") if i]
    lines, total = [], 0
    for item in items:
        r = call("prices", f"/{item}")      # an IncomingResponse
        if r.status_code != 200:
            lines.append({"item": item, "error": r.json()["error"]})
            continue
        price = r.json()["pence"]
        total += price
        lines.append({"item": item, "pence": price})
    return {"basket": lines, "total_pence": total}
`,
      js: `export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const items = (url.searchParams.get("items") ?? "apple,pear").split(",").filter(Boolean);
    const lines = [];
    let total = 0;
    for (const item of items) {
      const r = await call("prices", \`/\${item}\`);   // a Response
      if (r.status !== 200) {
        lines.push({ item, error: (await r.json()).error });
        continue;
      }
      const { pence } = await r.json();
      total += pence;
      lines.push({ item, pence });
    }
    return Response.json({ basket: lines, total_pence: total });
  },
};
`,
    }, {
      name: "prices",
      py: `PRICES = {"apple": 35, "pear": 40, "banana": 22, "mango": 120}


def handle(request):
    item = request.path.strip("/")
    print("price asked for", item, "by", request.headers.get("x-lemmas-caller"))
    if item not in PRICES:
        return {"error": f"we do not sell {item}"}, 404
    return {"item": item, "pence": PRICES[item]}
`,
      js: `const PRICES = { apple: 35, pear: 40, banana: 22, mango: 120 };

export default {
  async fetch(request) {
    const item = new URL(request.url).pathname.replace(/^\\/|\\/$/g, "");
    console.log("price asked for", item, "by", request.headers.get("x-lemmas-caller"));
    if (!(item in PRICES)) {
      return Response.json({ error: \`we do not sell \${item}\` }, { status: 404 });
    }
    return Response.json({ item, pence: PRICES[item] });
  },
};
`,
    }],
    tries: [
      { url: "http://shop.lab.test/?items=apple,pear,mango" },
      { url: "http://shop.lab.test/?items=apple,kiwi" },
      { url: "http://prices.lab.test/banana" },
    ],
  },
  {
    id: "counter",
    hidden: true,   // SQLite lessons: set aside for now (matt, 2026-12-20), kept to bring back
    title: "A durable object: the function's own database",
    text: `<p>A function runs from scratch for every request, so a variable cannot count visits. State lives in a database. With <code>db</code> on its tenant line, a function has <b>its own SQLite database</b>: in Python <code>import lemmas_db as db</code>, in JavaScript <code>env.DB</code>. The calls are D1's: <code>prepare(sql)</code>, <code>bind(...)</code>, then <code>run()</code>, <code>all()</code>, <code>first()</code> or <code>raw()</code>.</p>
<p>This is what Cloudflare calls a <b>Durable Object</b>: one owner of its own SQLite, which every request goes through. On Lab the node that holds the database's lease runs it in-process, one writer at a time, and streams each commit to object storage, so another node can take over with nothing lost.</p>
<p>Press Go a few times. Then reload the whole page: the count is still there, because the course keeps each database in your browser. The <b>Databases</b> tab below the browser shows the tables.</p>`,
    fns: [{
      name: "counter",
      db: true,
      py: `import lemmas_db as db


def handle(request):
    db.prepare("CREATE TABLE IF NOT EXISTS visits (page TEXT PRIMARY KEY, n INTEGER NOT NULL)").run()
    page = request.path

    if request.method == "DELETE":
        db.prepare("DELETE FROM visits").run()
        return {"reset": True}

    db.prepare(
        "INSERT INTO visits (page, n) VALUES (?, 1) "
        "ON CONFLICT (page) DO UPDATE SET n = n + 1"
    ).bind(page).run()

    n = db.prepare("SELECT n FROM visits WHERE page = ?").bind(page).first("n")
    every = db.prepare("SELECT page, n FROM visits ORDER BY n DESC").all().results
    return {"page": page, "visits": n, "all_pages": every}
`,
      js: `export default {
  async fetch(request, env) {
    await env.DB.prepare("CREATE TABLE IF NOT EXISTS visits (page TEXT PRIMARY KEY, n INTEGER NOT NULL)").run();
    const page = new URL(request.url).pathname;

    if (request.method === "DELETE") {
      await env.DB.prepare("DELETE FROM visits").run();
      return Response.json({ reset: true });
    }

    await env.DB.prepare(
      "INSERT INTO visits (page, n) VALUES (?, 1) " +
      "ON CONFLICT (page) DO UPDATE SET n = n + 1"
    ).bind(page).run();

    const n = await env.DB.prepare("SELECT n FROM visits WHERE page = ?").bind(page).first("n");
    const { results } = await env.DB.prepare("SELECT page, n FROM visits ORDER BY n DESC").all();
    return Response.json({ page, visits: n, all_pages: results });
  },
};
`,
    }],
    tries: [
      { url: "http://counter.lab.test/" },
      { url: "http://counter.lab.test/about" },
      { method: "DELETE", url: "http://counter.lab.test/", body: "" },
    ],
  },
  {
    id: "todos",
    hidden: true,   // SQLite lessons: set aside for now (matt, 2026-12-20), kept to bring back
    title: "A to-do list API",
    text: `<p>A whole API on the function's own database: list, add, change and remove to-dos. Each answer is JSON.</p>
<ul><li><code>all()</code> gives <code>results</code>, a list of rows (dicts in Python, objects in JavaScript), and <code>meta</code>.</li>
<li><code>run()</code> on an INSERT gives the new row's id in <code>meta["last_row_id"]</code> (<code>meta.last_row_id</code>), and <code>changes</code> says how many rows changed.</li>
<li><code>first()</code> gives one row, or <code>None</code> / <code>null</code>.</li>
<li>Always pass values with <code>bind(...)</code> and <code>?</code>, never by pasting them into the SQL: that is what keeps a title like <code>'); DROP TABLE todos; --</code> harmless.</li></ul>
<p>Add a few with POST, mark one done with PATCH, then delete one.</p>`,
    fns: [{
      name: "todos",
      db: true,
      py: `import lemmas_db as db

db.exec("""
CREATE TABLE IF NOT EXISTS todos (
  id INTEGER PRIMARY KEY,
  title TEXT NOT NULL,
  done INTEGER NOT NULL DEFAULT 0
);
""")


def row(t):
    return {"id": t["id"], "title": t["title"], "done": bool(t["done"])}


def handle(request):
    parts = request.path.strip("/").split("/")   # ["todos"] or ["todos", "3"]
    if parts[0] != "todos":
        return {"error": "try /todos"}, 404

    if len(parts) == 1 and request.method == "GET":
        todos = db.prepare("SELECT * FROM todos ORDER BY id").all().results
        return {"todos": [row(t) for t in todos]}

    if len(parts) == 1 and request.method == "POST":
        title = (request.json() or {}).get("title")
        if not title:
            return {"error": "a to-do needs a title"}, 400
        r = db.prepare("INSERT INTO todos (title) VALUES (?)").bind(title).run()
        return {"id": r.meta["last_row_id"], "title": title, "done": False}, 201

    todo_id = int(parts[1])
    if request.method == "GET":
        t = db.prepare("SELECT * FROM todos WHERE id = ?").bind(todo_id).first()
        return row(t) if t else ({"error": "no such to-do"}, 404)

    if request.method == "PATCH":
        done = bool(request.json().get("done", True))
        r = db.prepare("UPDATE todos SET done = ? WHERE id = ?").bind(done, todo_id).run()
        if r.meta["changes"] == 0:
            return {"error": "no such to-do"}, 404
        return row(db.prepare("SELECT * FROM todos WHERE id = ?").bind(todo_id).first())

    if request.method == "DELETE":
        r = db.prepare("DELETE FROM todos WHERE id = ?").bind(todo_id).run()
        return None if r.meta["changes"] else ({"error": "no such to-do"}, 404)

    return {"error": "method not allowed"}, 405
`,
      js: `const json = (v, status = 200) => Response.json(v, { status });
const row = (t) => ({ id: t.id, title: t.title, done: Boolean(t.done) });

export default {
  async fetch(request, env) {
    await env.DB.exec(\`
      CREATE TABLE IF NOT EXISTS todos (
        id INTEGER PRIMARY KEY,
        title TEXT NOT NULL,
        done INTEGER NOT NULL DEFAULT 0
      );\`);

    const parts = new URL(request.url).pathname.split("/").filter(Boolean);
    if (parts[0] !== "todos") return json({ error: "try /todos" }, 404);

    if (parts.length === 1 && request.method === "GET") {
      const { results } = await env.DB.prepare("SELECT * FROM todos ORDER BY id").all();
      return json({ todos: results.map(row) });
    }

    if (parts.length === 1 && request.method === "POST") {
      const { title } = await request.json();
      if (!title) return json({ error: "a to-do needs a title" }, 400);
      const { meta } = await env.DB.prepare("INSERT INTO todos (title) VALUES (?)").bind(title).run();
      return json({ id: meta.last_row_id, title, done: false }, 201);
    }

    const id = Number(parts[1]);
    if (request.method === "GET") {
      const t = await env.DB.prepare("SELECT * FROM todos WHERE id = ?").bind(id).first();
      return t ? json(row(t)) : json({ error: "no such to-do" }, 404);
    }

    if (request.method === "PATCH") {
      const { done = true } = await request.json();
      const { meta } = await env.DB.prepare("UPDATE todos SET done = ? WHERE id = ?").bind(done, id).run();
      if (meta.changes === 0) return json({ error: "no such to-do" }, 404);
      return json(row(await env.DB.prepare("SELECT * FROM todos WHERE id = ?").bind(id).first()));
    }

    if (request.method === "DELETE") {
      const { meta } = await env.DB.prepare("DELETE FROM todos WHERE id = ?").bind(id).run();
      return meta.changes ? new Response(null, { status: 204 }) : json({ error: "no such to-do" }, 404);
    }

    return json({ error: "method not allowed" }, 405);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://todos.lab.test/todos", body: `{"title": "Learn about durable objects"}` },
      { method: "POST", url: "http://todos.lab.test/todos", body: `{"title": "'); DROP TABLE todos; --"}` },
      { url: "http://todos.lab.test/todos" },
      { method: "PATCH", url: "http://todos.lab.test/todos/1", body: `{"done": true}` },
      { method: "DELETE", url: "http://todos.lab.test/todos/2", body: "" },
    ],
  },
  {
    id: "batch",
    hidden: true,   // SQLite lessons: set aside for now (matt, 2026-12-20), kept to bring back
    title: "Batches: all or nothing",
    text: `<p>Moving money is two writes: take from one account, add to the other. If the second failed after the first, money would vanish. <code>batch([...])</code> runs several statements as <b>one transaction</b>: either all of them are kept, or none.</p>
<p>A function cannot run <code>BEGIN</code> itself (try <code>/begin</code>: the answer is a 500, and the log says why). Lab holds no transaction open between calls, so a batch is the unit of all-or-nothing. A failed batch raises <code>DbError</code>; its <code>kind</code> is <code>"sql"</code> for the statements' own error (here, the <code>CHECK</code> that a balance never goes below zero), and nothing of it was kept.</p>
<p>Move 30 from Ada to Grace, then try to move 500: the answer is 409 and the balances have not changed.</p>`,
    fns: [{
      name: "bank",
      db: true,
      py: `import lemmas_db as db
from lemmas_db import DbError

db.exec("""
CREATE TABLE IF NOT EXISTS accounts (
  name TEXT PRIMARY KEY,
  balance INTEGER NOT NULL CHECK (balance >= 0)
);
INSERT OR IGNORE INTO accounts VALUES ('ada', 100), ('grace', 50);
""")


def balances():
    return {a["name"]: a["balance"] for a in db.prepare("SELECT * FROM accounts").all().results}


def handle(request):
    if request.path == "/transfer" and request.method == "POST":
        t = request.json()
        take = db.prepare("UPDATE accounts SET balance = balance - ? WHERE name = ?")
        give = db.prepare("UPDATE accounts SET balance = balance + ? WHERE name = ?")
        try:
            db.batch([
                take.bind(t["amount"], t["from"]),
                give.bind(t["amount"], t["to"]),
            ])
        except DbError as e:
            return {"error": str(e), "kind": e.kind, "balances": balances()}, 409
        return {"moved": t["amount"], "balances": balances()}

    if request.path == "/begin":
        db.prepare("BEGIN").run()      # refused: a batch is the transaction

    return {"balances": balances()}
`,
      js: `export default {
  async fetch(request, env) {
    await env.DB.exec(\`
      CREATE TABLE IF NOT EXISTS accounts (
        name TEXT PRIMARY KEY,
        balance INTEGER NOT NULL CHECK (balance >= 0)
      );
      INSERT OR IGNORE INTO accounts VALUES ('ada', 100), ('grace', 50);\`);

    const balances = async () => {
      const { results } = await env.DB.prepare("SELECT * FROM accounts").all();
      return Object.fromEntries(results.map((a) => [a.name, a.balance]));
    };
    const { pathname } = new URL(request.url);

    if (pathname === "/transfer" && request.method === "POST") {
      const t = await request.json();
      const take = env.DB.prepare("UPDATE accounts SET balance = balance - ? WHERE name = ?");
      const give = env.DB.prepare("UPDATE accounts SET balance = balance + ? WHERE name = ?");
      try {
        await env.DB.batch([take.bind(t.amount, t.from), give.bind(t.amount, t.to)]);
      } catch (e) {
        return Response.json({ error: e.message, kind: e.kind, balances: await balances() }, { status: 409 });
      }
      return Response.json({ moved: t.amount, balances: await balances() });
    }

    if (pathname === "/begin") {
      await env.DB.prepare("BEGIN").run();   // refused: a batch is the transaction
    }

    return Response.json({ balances: await balances() });
  },
};
`,
    }],
    tries: [
      { url: "http://bank.lab.test/" },
      { method: "POST", url: "http://bank.lab.test/transfer", body: `{"from": "ada", "to": "grace", "amount": 30}` },
      { method: "POST", url: "http://bank.lab.test/transfer", body: `{"from": "ada", "to": "grace", "amount": 500}` },
      { url: "http://bank.lab.test/begin" },
    ],
  },
  {
    id: "d1",
    hidden: true,   // SQLite lessons: set aside for now (matt, 2026-12-20), kept to bring back
    title: "D1: a database shared by functions",
    text: `<p>A function's own database belongs to it alone. When several functions need the same data, the tenant has <b>named databases</b>, as Cloudflare's D1 databases are: <code>db=users</code> on a function's line lets it use the database <code>users</code>, in Python as <code>lemmas_db.database("users")</code> and in JavaScript as <code>env.DATABASES.users</code>. Lab sends each call to the node that holds that database, from wherever the function runs.</p>
<p>Here <code>signup</code> adds people to <code>users</code> and <code>directory</code> reads them. <code>exec(sql)</code> runs a migration: several statements, no parameters, in one transaction. A UNIQUE email turns a second signup into a 409.</p>
<p>The <code>directory</code> function also has its own database (<code>db</code>) where it counts lookups: one function, both kinds. See both in the Databases tab.</p>`,
    fns: [{
      name: "signup",
      databases: ["users"],
      py: `import lemmas_db
from lemmas_db import DbError

users = lemmas_db.database("users")
users.exec("""
CREATE TABLE IF NOT EXISTS people (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT NOT NULL UNIQUE,
  joined TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS people_name ON people (name);
""")


def handle(request):
    if request.method != "POST":
        return {"how": "POST a JSON body: {\\"name\\": ..., \\"email\\": ...}"}
    p = request.json()
    try:
        r = users.prepare("INSERT INTO people (name, email) VALUES (?, ?)").bind(p["name"], p["email"]).run()
    except DbError as e:
        return {"error": "that email has signed up already", "detail": str(e)}, 409
    return {"id": r.meta["last_row_id"], "welcome": p["name"]}, 201
`,
      js: `const MIGRATION = \`
CREATE TABLE IF NOT EXISTS people (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT NOT NULL UNIQUE,
  joined TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS people_name ON people (name);\`;

export default {
  async fetch(request, env) {
    const users = env.DATABASES.users;
    await users.exec(MIGRATION);
    if (request.method !== "POST") {
      return Response.json({ how: 'POST a JSON body: {"name": ..., "email": ...}' });
    }
    const p = await request.json();
    try {
      const { meta } = await users.prepare("INSERT INTO people (name, email) VALUES (?, ?)").bind(p.name, p.email).run();
      return Response.json({ id: meta.last_row_id, welcome: p.name }, { status: 201 });
    } catch (e) {
      return Response.json({ error: "that email has signed up already", detail: e.message }, { status: 409 });
    }
  },
};
`,
    }, {
      name: "directory",
      db: true,
      databases: ["users"],
      py: `import lemmas_db

users = lemmas_db.database("users")   # shared with signup
own = lemmas_db.database()            # this function's own (db on its line)
own.exec("CREATE TABLE IF NOT EXISTS lookups (n INTEGER NOT NULL); INSERT INTO lookups SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM lookups);")


def handle(request):
    own.prepare("UPDATE lookups SET n = n + 1").run()
    try:
        people = users.prepare("SELECT id, name, joined FROM people ORDER BY name").all().results
    except lemmas_db.DbError:
        people = []   # no one has signed up yet: no table
    return {
        "people": people,
        "lookups": own.prepare("SELECT n FROM lookups").first("n"),
    }
`,
      js: `export default {
  async fetch(request, env) {
    const users = env.DATABASES.users;   // shared with signup
    const own = env.DB;                  // this function's own (db on its line)
    await own.exec("CREATE TABLE IF NOT EXISTS lookups (n INTEGER NOT NULL); INSERT INTO lookups SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM lookups);");
    await own.prepare("UPDATE lookups SET n = n + 1").run();
    let people = [];
    try {
      ({ results: people } = await users.prepare("SELECT id, name, joined FROM people ORDER BY name").all());
    } catch {
      // no one has signed up yet: no table
    }
    return Response.json({ people, lookups: await own.prepare("SELECT n FROM lookups").first("n") });
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://signup.lab.test/", body: `{"name": "Ada Lovelace", "email": "ada@example.com"}` },
      { method: "POST", url: "http://signup.lab.test/", body: `{"name": "Grace Hopper", "email": "grace@example.com"}` },
      { method: "POST", url: "http://signup.lab.test/", body: `{"name": "Ada again", "email": "ada@example.com"}` },
      { url: "http://directory.lab.test/" },
    ],
  },
  {
    id: "rooms",
    hidden: true,   // SQLite lessons: set aside for now (matt, 2026-12-20), kept to bring back
    title: "One object per name: chat rooms",
    text: `<p>A Durable Object is usually one <b>per name</b>: a room, a user, a document. Every request for that name goes to the same object, so it can keep that name's state consistent without locks.</p>
<p>On Lab, make that a function that owns the state, and have the others <code>call</code> it with the name in the path. Here <code>chat</code> is the public API; it checks the message and calls <code>room</code>, which keeps every room's messages in its own database, keyed by the room's name. Only <code>room</code> writes them, so it decides the order.</p>
<p>Post to two rooms, then read one. Try a message that is too long: <code>chat</code> turns it away before it reaches the room.</p>`,
    fns: [{
      name: "chat",
      calls: ["room"],
      py: `from wasi_http import call


def handle(request):
    parts = request.path.strip("/").split("/")     # ["rooms", NAME]
    if len(parts) != 2 or parts[0] != "rooms":
        return {"try": "/rooms/lobby"}, 404
    name = parts[1]
    if request.method == "POST":
        msg = request.json()
        if len(msg.get("text", "")) > 200:
            return {"error": "a message is at most 200 characters"}, 400
        r = call("room", f"/{name}", "POST", body={"who": msg.get("who", "anon"), "text": msg["text"]})
    else:
        r = call("room", f"/{name}")
    return r          # pass the room's answer on as it is
`,
      js: `export default {
  async fetch(request) {
    const parts = new URL(request.url).pathname.split("/").filter(Boolean);   // ["rooms", NAME]
    if (parts.length !== 2 || parts[0] !== "rooms") return Response.json({ try: "/rooms/lobby" }, { status: 404 });
    const name = parts[1];
    if (request.method === "POST") {
      const msg = await request.json();
      if ((msg.text ?? "").length > 200) return Response.json({ error: "a message is at most 200 characters" }, { status: 400 });
      return call("room", \`/\${name}\`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ who: msg.who ?? "anon", text: msg.text }),
      });
    }
    return call("room", \`/\${name}\`);   // pass the room's answer on as it is
  },
};
`,
    }, {
      name: "room",
      db: true,
      py: `import lemmas_db as db

db.exec("""
CREATE TABLE IF NOT EXISTS messages (
  room TEXT NOT NULL,
  seq INTEGER NOT NULL,
  who TEXT NOT NULL,
  text TEXT NOT NULL,
  PRIMARY KEY (room, seq)
);
""")


def handle(request):
    room = request.path.strip("/")
    if request.method == "POST":
        m = request.json()
        seq = db.prepare("SELECT coalesce(max(seq), 0) + 1 AS next FROM messages WHERE room = ?").bind(room).first("next")
        db.prepare("INSERT INTO messages VALUES (?, ?, ?, ?)").bind(room, seq, m["who"], m["text"]).run()
        return {"room": room, "seq": seq}, 201
    msgs = db.prepare("SELECT seq, who, text FROM messages WHERE room = ? ORDER BY seq").bind(room).all().results
    return {"room": room, "messages": msgs}
`,
      js: `export default {
  async fetch(request, env) {
    await env.DB.exec(\`
      CREATE TABLE IF NOT EXISTS messages (
        room TEXT NOT NULL,
        seq INTEGER NOT NULL,
        who TEXT NOT NULL,
        text TEXT NOT NULL,
        PRIMARY KEY (room, seq)
      );\`);
    const room = new URL(request.url).pathname.replace(/^\\/|\\/$/g, "");
    if (request.method === "POST") {
      const m = await request.json();
      const seq = await env.DB.prepare("SELECT coalesce(max(seq), 0) + 1 AS next FROM messages WHERE room = ?").bind(room).first("next");
      await env.DB.prepare("INSERT INTO messages VALUES (?, ?, ?, ?)").bind(room, seq, m.who, m.text).run();
      return Response.json({ room, seq }, { status: 201 });
    }
    const { results } = await env.DB.prepare("SELECT seq, who, text FROM messages WHERE room = ? ORDER BY seq").bind(room).all();
    return Response.json({ room, messages: results });
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://chat.lab.test/rooms/lobby", body: `{"who": "ada", "text": "hello, lobby"}` },
      { method: "POST", url: "http://chat.lab.test/rooms/lobby", body: `{"who": "grace", "text": "hi ada"}` },
      { method: "POST", url: "http://chat.lab.test/rooms/garden", body: `{"who": "alan", "text": "anyone here?"}` },
      { url: "http://chat.lab.test/rooms/lobby" },
      { method: "POST", url: "http://chat.lab.test/rooms/lobby", body: `{"who": "spam", "text": "${"a".repeat(201)}"}` },
    ],
  },
  {
    id: "docs",
    hidden: true,   // MongoDB-style collections: replaced by tables of records (matt, 2026-12-20, Lab PR 402), kept to bring back
    title: "Documents: JSON with no schema",
    text: `<p>Not every app wants tables. A <b>collection</b> holds JSON documents, each its own shape, in the shape of MongoDB's driver: no schema, no migration when a document grows a field. Here it is the function's own database's (<code>env.DATABASES.NAME.collection("books")</code> / <code>db.database("NAME").collection("books")</code> for a shared one).</p>
<ul><li><code>insert_one</code> / <code>insertOne</code> keeps a document. Its <code>_id</code> is yours if you give one (a string or an integer), else one is made.</li>
<li>To add a document only if its <code>_id</code> is new, <code>update_one({"_id": id}, {"$setOnInsert": doc}, upsert=True)</code>: it inserts when there is none, and changes nothing (its <code>upserted_id</code> is <code>None</code>) when there is one. One call, so two requests can't both add it.</li>
<li><code>find(filter)</code> takes MongoDB's filters: <code>{"year": 1969}</code>, <code>{"rating": {"$gte": 4}}</code>, <code>{"tags": {"$all": ["sf"]}}</code>, <code>$in</code>, <code>$or</code>, <code>$exists</code>, dotted paths. One difference: <code>{"tags": "sf"}</code> matches a field that <i>is</i> <code>"sf"</code>, not a list holding it; that is <code>$all</code> (or <code>$elemMatch</code>).</li>
<li><code>update_one(filter, {"$set": ..., "$inc": ...})</code> changes only what it says: <code>$set</code>, <code>$unset</code>, <code>$inc</code>, <code>$push</code>, <code>$addToSet</code>, <code>$pull</code>, ...</li>
<li><code>create_index({"year": 1})</code> makes the filters and sorts on that field use an index. It is kept: asking again does nothing.</li></ul>
<p>On Lab, documents live in its own <b>document store on object storage</b>: a log of commits and sorted runs on S3, with indexes and transactions on top, every tenant's keys apart. The course runs that same store (Lab's code, built for the browser) on a bucket kept in your browser. Every call is one transaction, all or nothing. The Log shows each call; the Databases tab shows each collection's documents.</p>
<p>Add the two books, filter them, give one a rating it did not have, try adding it again, then ask for the well rated ones.</p>`,
    fns: [{
      name: "books",
      db: true,
      py: `import lemmas_db as db

# A collection of JSON documents in the function's own database: made
# by the first write, and the index once.
books = db.collection("books")
books.create_index({"year": 1})


def handle(request):
    parts = request.path.strip("/").split("/")   # ["books"] or ["books", "piranesi"]
    if parts[0] != "books":
        return {"error": "try /books"}, 404

    if len(parts) == 1 and request.method == "POST":
        book = request.json() or {}
        if not book.get("title"):
            return {"error": "a book needs a title"}, 400
        if "_id" in book:
            # Only if that _id is new: one call, so it can't be added twice.
            r = books.update_one({"_id": book["_id"]}, {"$setOnInsert": book}, upsert=True)
            if r.upserted_id is None:
                return {"error": f"there is a book {book['_id']} already"}, 409
            return {"_id": r.upserted_id}, 201
        r = books.insert_one(book)                # any fields: no schema
        return {"_id": r.inserted_id}, 201

    if len(parts) == 1 and request.method == "GET":
        filter = {}
        if "tag" in request.query:
            filter["tags"] = {"$all": [request.query["tag"]]}
        if "min_rating" in request.query:
            filter["rating"] = {"$gte": int(request.query["min_rating"])}
        found = books.find(filter, sort={"year": -1})
        return {"filter": filter, "count": len(found), "books": found}

    book_id = parts[1]
    if request.method == "GET":
        book = books.find_one({"_id": book_id})
        return book if book else ({"error": "no such book"}, 404)

    if request.method == "PATCH":
        changes = request.json() or {}
        changes.pop("_id", None)                  # an _id never changes
        r = books.update_one({"_id": book_id}, {"$set": changes, "$inc": {"edits": 1}})
        if r.matched_count == 0:
            return {"error": "no such book"}, 404
        return books.find_one({"_id": book_id})

    if request.method == "DELETE":
        r = books.delete_one({"_id": book_id})
        return None if r.deleted_count else ({"error": "no such book"}, 404)

    return {"error": "method not allowed"}, 405
`,
      js: `const json = (v, status = 200) => Response.json(v, { status });

export default {
  async fetch(request, env) {
    // A collection of JSON documents in the function's own database: made
    // by the first write, and the index once.
    const books = env.DOCS.books;
    await books.createIndex({ year: 1 });

    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean);
    if (parts[0] !== "books") return json({ error: "try /books" }, 404);

    if (parts.length === 1 && request.method === "POST") {
      const book = await request.json();
      if (!book.title) return json({ error: "a book needs a title" }, 400);
      if (book._id !== undefined) {
        // Only if that _id is new: one call, so it can't be added twice.
        const { upsertedId } = await books.updateOne({ _id: book._id }, { $setOnInsert: book }, { upsert: true });
        if (upsertedId === null) return json({ error: \`there is a book \${book._id} already\` }, 409);
        return json({ _id: upsertedId }, 201);
      }
      const { insertedId } = await books.insertOne(book);    // any fields: no schema
      return json({ _id: insertedId }, 201);
    }

    if (parts.length === 1 && request.method === "GET") {
      const filter = {};
      const tag = url.searchParams.get("tag"), min = url.searchParams.get("min_rating");
      if (tag) filter.tags = { $all: [tag] };
      if (min) filter.rating = { $gte: Number(min) };
      const found = await books.find(filter).sort({ year: -1 }).toArray();
      return json({ filter, count: found.length, books: found });
    }

    const id = parts[1];
    if (request.method === "GET") {
      const book = await books.findOne({ _id: id });
      return book ? json(book) : json({ error: "no such book" }, 404);
    }

    if (request.method === "PATCH") {
      const { _id, ...changes } = await request.json();     // an _id never changes
      const r = await books.updateOne({ _id: id }, { $set: changes, $inc: { edits: 1 } });
      if (r.matchedCount === 0) return json({ error: "no such book" }, 404);
      return json(await books.findOne({ _id: id }));
    }

    if (request.method === "DELETE") {
      const r = await books.deleteOne({ _id: id });
      return r.deletedCount ? new Response(null, { status: 204 }) : json({ error: "no such book" }, 404);
    }

    return json({ error: "method not allowed" }, 405);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://books.lab.test/books", body: `{"_id": "left-hand", "title": "The Left Hand of Darkness", "author": "Ursula K. Le Guin", "year": 1969, "tags": ["sf", "classic"]}` },
      { method: "POST", url: "http://books.lab.test/books", body: `{"_id": "piranesi", "title": "Piranesi", "author": "Susanna Clarke", "year": 2020, "tags": ["fantasy"], "rating": 5, "pages": 245}` },
      { url: "http://books.lab.test/books?tag=sf" },
      { method: "PATCH", url: "http://books.lab.test/books/left-hand", body: `{"rating": 4, "read": true}` },
      { method: "POST", url: "http://books.lab.test/books", body: `{"_id": "left-hand", "title": "The Left Hand of Darkness, again"}` },
      { url: "http://books.lab.test/books?min_rating=4" },
    ],
  },  {
    id: "docsql",
    hidden: true,   // on hold (matt, 2026-12-20: "Hold off on the SQL implementation"), kept to bring back
    title: "SQL over documents",
    text: `<p>Documents have no schema, but you can still ask them questions in SQL. <b>SQL over documents</b> reads one collection as if it were a table: each field path is a column (<code>author.name</code>, <code>tags[0]</code>), and <code>*</code> is the whole document. It is read-only, as Atlas SQL is: writes go through the document API.</p>
<ul><li><code>WHERE</code>, <code>ORDER BY</code>, <code>LIMIT</code> and <code>OFFSET</code>, with <code>?</code> for values.</li>
<li><code>GROUP BY</code> with <code>COUNT</code>, <code>SUM</code>, <code>AVG</code>, <code>MIN</code> and <code>MAX</code>, and <code>HAVING</code>.</li>
<li><code>UNNEST(tags) AS tag</code> gives a row for each element of a list.</li>
<li><code>DESCRIBE books</code> lists the columns, found by sampling the documents; <code>SHOW COLLECTIONS</code> lists the collections.</li>
<li>No joins, no subqueries, no <code>INSERT</code>, <code>UPDATE</code> or <code>DELETE</code>: each fails with the code <code>LEMMAS_DOC_SQL</code>. For joins and relational schemas, use SQLite.</li></ul>
<p>In Python it is <code>lemmas_db.docs_sql(sql, *values)</code>, in JavaScript <code>env.DOCS.sql(sql, ...values)</code>: a list of rows. The Log shows the SQLite each query became. <b>This is a prototype</b> of an API Lab is building, so its names may change.</p>
<p>Try the fixed reports, then write your own query in the address bar after <code>/sql?q=</code>.</p>`,
    fns: [{
      name: "reports",
      db: true,
      py: `import lemmas_db as db

books = db.collection("books")
if books.count_documents() == 0:          # the first request fills the shelf
    books.insert_many([
        {"_id": "dune", "title": "Dune", "author": {"name": "Frank Herbert", "born": 1920}, "year": 1965, "tags": ["sf", "classic"], "rating": 5},
        {"_id": "left-hand", "title": "The Left Hand of Darkness", "author": {"name": "Ursula K. Le Guin", "born": 1929}, "year": 1969, "tags": ["sf", "classic"], "rating": 4},
        {"_id": "earthsea", "title": "A Wizard of Earthsea", "author": {"name": "Ursula K. Le Guin", "born": 1929}, "year": 1968, "tags": ["fantasy", "classic"], "rating": 5},
        {"_id": "piranesi", "title": "Piranesi", "author": {"name": "Susanna Clarke", "born": 1959}, "year": 2020, "tags": ["fantasy"], "rating": 5},
        {"_id": "strange", "title": "Jonathan Strange & Mr Norrell", "author": {"name": "Susanna Clarke", "born": 1959}, "year": 2004, "tags": ["fantasy", "history"], "rating": 4},
        {"_id": "klara", "title": "Klara and the Sun", "author": {"name": "Kazuo Ishiguro", "born": 1954}, "year": 2021, "tags": ["sf"], "pages": 303},
    ])

REPORTS = {
    "/describe": ("DESCRIBE books", []),
    "/since/2000": ("SELECT title, author.name, year FROM books WHERE year >= ? ORDER BY year", [2000]),
    "/authors": ("SELECT author.name AS author, COUNT(*) AS books, AVG(rating) AS rating "
                 "FROM books GROUP BY author.name HAVING books > 1 ORDER BY rating DESC", []),
    "/tags": ("SELECT tag, COUNT(*) AS books FROM books, UNNEST(tags) AS tag "
              "GROUP BY tag ORDER BY books DESC, tag", []),
}


def handle(request):
    if request.path == "/sql":
        sql, values = request.query.get("q", "SELECT * FROM books LIMIT 2"), []
    elif request.path in REPORTS:
        sql, values = REPORTS[request.path]
    else:
        return {"try": ["/sql?q=SELECT ...", *REPORTS]}, 404
    try:
        rows = db.docs_sql(sql, *values)
    except db.DbError as e:
        return {"sql": sql, "error": str(e), "code": e.code}, 400
    return {"sql": sql, "count": len(rows), "rows": rows}
`,
      js: `const BOOKS = [
  { _id: "dune", title: "Dune", author: { name: "Frank Herbert", born: 1920 }, year: 1965, tags: ["sf", "classic"], rating: 5 },
  { _id: "left-hand", title: "The Left Hand of Darkness", author: { name: "Ursula K. Le Guin", born: 1929 }, year: 1969, tags: ["sf", "classic"], rating: 4 },
  { _id: "earthsea", title: "A Wizard of Earthsea", author: { name: "Ursula K. Le Guin", born: 1929 }, year: 1968, tags: ["fantasy", "classic"], rating: 5 },
  { _id: "piranesi", title: "Piranesi", author: { name: "Susanna Clarke", born: 1959 }, year: 2020, tags: ["fantasy"], rating: 5 },
  { _id: "strange", title: "Jonathan Strange & Mr Norrell", author: { name: "Susanna Clarke", born: 1959 }, year: 2004, tags: ["fantasy", "history"], rating: 4 },
  { _id: "klara", title: "Klara and the Sun", author: { name: "Kazuo Ishiguro", born: 1954 }, year: 2021, tags: ["sf"], pages: 303 },
];

const REPORTS = {
  "/describe": ["DESCRIBE books", []],
  "/since/2000": ["SELECT title, author.name, year FROM books WHERE year >= ? ORDER BY year", [2000]],
  "/authors": ["SELECT author.name AS author, COUNT(*) AS books, AVG(rating) AS rating " +
               "FROM books GROUP BY author.name HAVING books > 1 ORDER BY rating DESC", []],
  "/tags": ["SELECT tag, COUNT(*) AS books FROM books, UNNEST(tags) AS tag " +
            "GROUP BY tag ORDER BY books DESC, tag", []],
};

export default {
  async fetch(request, env) {
    const books = env.DOCS.books;
    if ((await books.countDocuments()) === 0) await books.insertMany(BOOKS);  // the first request fills the shelf

    const url = new URL(request.url);
    let sql, values;
    if (url.pathname === "/sql") [sql, values] = [url.searchParams.get("q") ?? "SELECT * FROM books LIMIT 2", []];
    else if (REPORTS[url.pathname]) [sql, values] = REPORTS[url.pathname];
    else return Response.json({ try: ["/sql?q=SELECT ...", ...Object.keys(REPORTS)] }, { status: 404 });

    try {
      const rows = await env.DOCS.sql(sql, ...values);
      return Response.json({ sql, count: rows.length, rows });
    } catch (e) {
      return Response.json({ sql, error: e.message, code: e.code }, { status: 400 });
    }
  },
};
`,
    }],
    tries: [
      { url: "http://reports.lab.test/describe" },
      { url: "http://reports.lab.test/since/2000" },
      { url: "http://reports.lab.test/authors" },
      { url: "http://reports.lab.test/tags" },
      { url: "http://reports.lab.test/sql?q=SELECT title, rating FROM books WHERE 'classic' IN (tags[0], tags[1]) ORDER BY title" },
      { url: "http://reports.lab.test/sql?q=UPDATE books SET rating = 1" },
      { url: "http://reports.lab.test/sql?q=SELECT * FROM books JOIN authors ON author.name = authors.name" },
    ],
  },
  {
    id: "tables",
    title: "Tables of records",
    text: `<p>State lives in a <b>table of records</b>, in the shape of Airtable's API. A record is <code>{ id, createdTime, fields }</code>; its fields are any JSON, with no schema to declare (a field may have a rule: the next lesson), and a table comes to be on its first record. With <code>db</code> on its tenant line a function has its own database: in JavaScript <code>env.TABLES.Tasks</code>, in Python <code>lemmas_db.table("Tasks")</code> (<code>env.DATABASES.shop.table("Tasks")</code> / <code>lemmas_db.database("shop").table("Tasks")</code> for a shared one).</p>
<ul><li><code>create(fields)</code> makes a record and gives it back with its <code>id</code>; <code>find(id)</code> reads one (a missing one is a 404, code <code>LEMMAS_NOT_FOUND</code>).</li>
<li><code>update(id, fields)</code> changes only the fields given (<code>null</code> / <code>None</code> empties one); <code>replace</code> keeps only those given.</li>
<li><code>upsert(records, fieldsToMergeOn)</code> updates the record whose fields match, or makes one if none does.</li>
<li><b>Queries</b> are built a step at a time: <code>tasks.where("Points", "&gt;=", 4).filter("Status", "=", "Done").order("desc").limit(50).all()</code>.
<ul><li><code>where(field, op, value)</code> is the one condition the store reads through that field's <b>index</b>: <code>=</code>, <code>in</code>, or a range (<code>&gt;</code>, <code>&gt;=</code>, <code>&lt;</code>, <code>&lt;=</code>; both ends as <code>where("Points", {"&gt;=": 3, "&lt;": 9})</code>). A query has one; a second, or one with <code>!=</code> or <code>contains</code>, is refused and tells you to use <code>filter</code>.</li>
<li><code>filter(field, op, value)</code>, as many as you like, is checked on each record the index gives: any condition (<code>!=</code>, <code>notIn</code>, <code>contains</code>, <code>empty</code> too), or a whole filter such as <code>filter({ OR: [{ Status: "Done" }, { Votes: { "&gt;": 1 } }] })</code>. It still reads those records, but only the ones that pass come back to the function.</li>
<li><code>order("asc" | "desc")</code> is lowest or highest first along that same index (with an equality, or no <code>where</code>, the order the records were made); <code>limit(n)</code> is how many. <code>all()</code> reads them, <code>first()</code> gives one or none. There is no sort by another field: the function sorts what it got, so nothing is quietly slow on a big table.</li></ul></li>
<li><code>select({ filter, sort, fields, maxRecords })</code> is the call beneath, with the filter as JSON: <code>{"Status": "Done"}</code>, <code>{"Points": {"&gt;": 3}}</code>, and <code>AND</code>, <code>OR</code>, <code>NOT</code>. Pages hold up to 100; <code>all()</code> reads every page.</li>
<li><code>increment(id, { Votes: 1 })</code> adds to number fields in one step, so two at once are both counted (an empty field counts as 0). For a very busy counter, a singleton (next lesson) is still better.</li>
<li><code>update(id, fields, { when })</code> (<code>when=</code> in Python) changes the record only if it still matches a filter, checked and changed in one call; if not, it fails with <code>LEMMAS_CONDITION</code>. <code>increment</code> takes <code>when</code> too: <code>increment(id, { Stock: -1 }, { when: { Stock: { "&gt;": 0 } } })</code>.</li>
<li><code>env.DB.transaction([...])</code> / <code>lemmas_db.transaction([...])</code> runs several calls, on several tables, all or nothing. A write takes up to 10 records.</li></ul>
<p>Each call is a REST request on the function's db link (<code>POST /v0/_/Tasks</code>, <code>GET /v0/_/Tasks/ID</code>, ...; <code>_</code> is its own database), which the Log shows with its answer. On Lab it is kept in Lab's <b>document store on object storage</b>: a log of commits and sorted runs on S3, every tenant's keys apart. The course runs that same store (Lab's code, built for the browser) on a bucket kept in your browser; the Databases tab shows each table's records. <b>This is a preview</b> of Lab's API, so its names may still change.</p>
<p>Add two tasks, list the done ones and the big ones (biggest first: the query is in the answer), give "ship" more points by its name, vote for it twice, let ada claim it and grace try to, ask for a task that isn't there, and try one without a name.</p>
<p>Outside a function, the <code>lemmas</code> tool keeps <b>snapshots</b> of a database and restores it to any moment since its oldest: <code>lemmas db snapshot DB</code>, <code>lemmas db restore DB --ago 10m --yes</code>, and writes a snapshot's tables as Parquet files for DuckDB or pyarrow: <code>lemmas db snapshot DB NAME --parquet</code>. A function has no snapshot calls.</p>`,
    fns: [{
      name: "tasks",
      db: true,
      py: `import lemmas_db

tasks = lemmas_db.table("Tasks")     # the function's own database's table


def handle(request):
    parts = request.path.strip("/").split("/")   # ["tasks"] or ["tasks", NAME_OR_ID]
    if parts[0] != "tasks":
        return {"try": ["POST /tasks", "/tasks?status=Done", "/tasks?min_points=4"]}, 404

    if len(parts) == 1 and request.method == "POST":
        fields = request.json() or {}
        if not fields.get("Name"):
            return {"error": "a task needs a Name"}, 400
        return tasks.create(fields), 201          # any fields: no schema

    if len(parts) == 1 and request.method == "GET":
        # One condition read through Points' index, highest first (a task
        # with no Points is in no range); the status checked on each.
        q = tasks.where("Points", ">=", int(request.query.get("min_points", 0))).order("desc")
        if "status" in request.query:
            q = q.filter("Status", "=", request.query["status"])
        q = q.limit(50)
        found = q.all()
        return {"query": q.to_select(), "count": len(found), "records": found}

    key = parts[1]
    if len(parts) == 3 and request.method == "POST":
        # /tasks/NAME/vote and /tasks/NAME/claim?by=WHO, on the task called NAME.
        task = tasks.where("Name", "=", key).first()
        if task is None:
            return {"error": f"no task {key}"}, 404
        if parts[2] == "vote":
            # Atomic: two votes at once are both counted (an empty field is 0).
            return tasks.increment(task["id"], {"Votes": 1})
        if parts[2] == "claim":
            who = request.query.get("by", "ada")
            try:
                # Only if no one has it: checked and changed in one call.
                return tasks.update(task["id"], {"Owner": who}, when={"Owner": {"empty": True}})
            except lemmas_db.DbError as e:
                if e.code == "LEMMAS_CONDITION":
                    return {"error": f"{task['fields'].get('Owner')} has it already"}, 409
                raise

    if request.method == "GET":
        try:
            return tasks.find(key)                # by its id
        except lemmas_db.DbError as e:
            if e.code == "LEMMAS_NOT_FOUND":
                return {"error": f"no task {key}"}, 404
            raise

    if request.method == "PUT":
        # By its Name: the task called KEY gets these fields, made if it isn't there.
        fields = {**(request.json() or {}), "Name": key}
        r = tasks.upsert([{"fields": fields}], fields_to_merge_on=["Name"])
        return r["records"][0], 201 if r["createdRecords"] else 200

    return {"error": "method not allowed"}, 405
`,
      js: `const json = (v, status = 200) => Response.json(v, { status });

export default {
  async fetch(request, env) {
    const tasks = env.TABLES.Tasks;     // the function's own database's table
    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean);   // ["tasks"] or ["tasks", NAME_OR_ID]
    if (parts[0] !== "tasks") return json({ try: ["POST /tasks", "/tasks?status=Done", "/tasks?min_points=4"] }, 404);

    if (parts.length === 1 && request.method === "POST") {
      const fields = await request.json();
      if (!fields.Name) return json({ error: "a task needs a Name" }, 400);
      return json(await tasks.create(fields), 201);            // any fields: no schema
    }

    if (parts.length === 1 && request.method === "GET") {
      // One condition read through Points' index, highest first (a task
      // with no Points is in no range); the status checked on each.
      const status = url.searchParams.get("status"), min = url.searchParams.get("min_points");
      let q = tasks.where("Points", ">=", Number(min ?? 0)).order("desc");
      if (status) q = q.filter("Status", "=", status);
      q = q.limit(50);
      const found = await q.all();
      return json({ query: q.toSelect(), count: found.length, records: found });
    }

    const key = decodeURIComponent(parts[1]);
    if (parts.length === 3 && request.method === "POST") {
      // /tasks/NAME/vote and /tasks/NAME/claim?by=WHO, on the task called NAME.
      const task = await tasks.where("Name", "=", key).first();
      if (!task) return json({ error: \`no task \${key}\` }, 404);
      if (parts[2] === "vote") {
        // Atomic: two votes at once are both counted (an empty field is 0).
        return json(await tasks.increment(task.id, { Votes: 1 }));
      }
      if (parts[2] === "claim") {
        const who = url.searchParams.get("by") ?? "ada";
        try {
          // Only if no one has it: checked and changed in one call.
          return json(await tasks.update(task.id, { Owner: who }, { when: { Owner: { empty: true } } }));
        } catch (e) {
          if (e.code === "LEMMAS_CONDITION") return json({ error: \`\${task.fields.Owner} has it already\` }, 409);
          throw e;
        }
      }
    }

    if (request.method === "GET") {
      try {
        return json(await tasks.find(key));                    // by its id
      } catch (e) {
        if (e.code === "LEMMAS_NOT_FOUND") return json({ error: \`no task \${key}\` }, 404);
        throw e;
      }
    }

    if (request.method === "PUT") {
      // By its Name: the task called KEY gets these fields, made if it isn't there.
      const fields = { ...(await request.json()), Name: key };
      const r = await tasks.upsert([{ fields }], { fieldsToMergeOn: ["Name"] });
      return json(r.records[0], r.createdRecords.length ? 201 : 200);
    }

    return json({ error: "method not allowed" }, 405);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://tasks.lab.test/tasks", body: `{"Name": "ship", "Points": 3, "Status": "Todo"}` },
      { method: "POST", url: "http://tasks.lab.test/tasks", body: `{"Name": "test", "Points": 5, "Status": "Done", "Tags": ["ci"]}` },
      { url: "http://tasks.lab.test/tasks?status=Done" },
      { url: "http://tasks.lab.test/tasks?min_points=4" },
      { method: "PUT", url: "http://tasks.lab.test/tasks/ship", body: `{"Points": 8}` },
      { url: "http://tasks.lab.test/tasks?min_points=4" },
      { method: "POST", url: "http://tasks.lab.test/tasks/ship/vote", body: "" },
      { method: "POST", url: "http://tasks.lab.test/tasks/ship/vote", body: "" },
      { method: "POST", url: "http://tasks.lab.test/tasks/ship/claim?by=ada", body: "" },
      { method: "POST", url: "http://tasks.lab.test/tasks/ship/claim?by=grace", body: "" },
      { url: "http://tasks.lab.test/tasks/rec00000000000000" },
      { method: "POST", url: "http://tasks.lab.test/tasks", body: `{"Points": 1}` },
    ],
  },
  {
    id: "fields",
    title: "Fields: rules, links, formulas and totals",
    text: `<p>A table needs no schema, but a field may have a <b>rule</b>, which the store checks on every write: <code>tasks.setField("Name", { schema: { type: "string" }, required: true, unique: true })</code> in JavaScript, <code>table.set_field("Name", schema={"type": "string"}, required=True, unique=True)</code> in Python. A write that breaks one is refused (<code>LEMMAS_RULE</code>, or <code>LEMMAS_DUPLICATE</code> for a unique value that is taken), and <code>fields()</code> lists a table's fields and their rules. Setting the same rule again changes nothing, so this lesson's <code>POST /setup</code> can run any number of times.</p>
<ul><li><b>Links.</b> <code>{ link: { table: "Customers" } }</code> makes a field hold the ids of records of another table. A write of an id with no record is refused, and so is deleting a customer that orders still link to (or <code>onDelete: "clear"</code> / <code>"cascade"</code>). <code>select({ expand: ["Customer"] })</code> (<code>expand=</code> in Python, and <code>find</code> takes it too) gives each record's linked records with it, under <code>linked</code>.</li>
<li><b>Lookups.</b> <code>{ lookup: { link: "Customer", field: "Name" } }</code> keeps the linked customer's Name on each order, and the store keeps it up to date when the customer is renamed. It is stored like any other field, so you can filter and total by it.</li>
<li><b>Formulas.</b> <code>{ formula: 'Price * Qty' }</code> is worked out by the store, in CEL, each time the record is written. A field the table doesn't have yet is named <code>fields["Price"]</code>.</li>
<li><b>Rollups.</b> <code>env.DB.rollup("Sales").define({ from: "Orders", by: ["Who"], sum: ["Total"] })</code> keeps a table's totals for each group as its records are written, so <code>totals()</code> reads no records at all. It also has <code>average</code>, <code>filled</code>, <code>min</code>, <code>max</code>, <code>distinct</code>, and dates grouped by <code>{ month: "Date" }</code>.</li>
<li><b>Attachments.</b> <code>upload(id, "Photo", bytes, { filename, contentType })</code> puts a file (3 MB at most) in a record's field. <code>env.DB.attachment(record.fields.Photo[0])</code> reads it back as a Response you can return as it is (in Python, <code>lemmas_db.attachment(...)</code> gives its bytes).</li>
<li><b>Details.</b> <code>{ auto: "createdTime" }</code>, <code>"modifiedTime"</code>, <code>"createdBy"</code>, <code>"modifiedBy"</code> or <code>"number"</code> makes a field the store fills in itself: here each order gets a number, and who made it (<code>fn:shop</code>, this function).</li></ul>
<p>Every field also has an <b>index</b>, built beside the calls, which is what <code>where</code> and <code>order</code> read (the last lesson). A field's rule can turn it off with <code>index: false</code>, for long text.</p>
<p>Set the shop up, add ada and try to add her again, then order for her and for someone who isn't a customer. List the orders with their customer, rename ada (her orders' Who follows, as the Databases tab shows), read the totals, and give ada a photo and look at it. Finally, try to delete ada while her orders still link to her.</p>`,
    fns: [{
      name: "shop",
      db: true,
      py: `from urllib.parse import unquote

import lemmas_db
from wasi_http import Response

customers = lemmas_db.table("Customers")
orders = lemmas_db.table("Orders")
sales = lemmas_db.rollup("Sales")


def setup():
    # Rules, checked by the store on every write. The same again changes nothing.
    customers.set_field("Name", schema={"type": "string"}, required=True, unique=True)
    orders.set_field("Customer", link={"table": "Customers"}, required=True)
    orders.set_field("Who", lookup={"link": "Customer", "field": "Name"})
    orders.set_field("Total", formula='fields["Price"] * fields["Qty"]')
    orders.set_field("Number", auto="number")
    orders.set_field("By", auto="createdBy")
    sales.define({"from": "Orders", "by": ["Who"], "sum": ["Total"]})
    return {"Customers": customers.fields(), "Orders": orders.fields()}


def customer(name):
    return customers.where("Name", "=", name).first()


def handle(request):
    parts = [unquote(p) for p in request.path.split("?")[0].strip("/").split("/")]
    try:
        if parts == ["setup"] and request.method == "POST":
            return setup()
        if parts == ["customers"] and request.method == "POST":
            return customers.create(request.json() or {}), 201
        if parts == ["orders"] and request.method == "POST":
            o = request.json() or {}
            c = customer(o.get("customer", ""))
            # A link holds record ids: an id with no record is refused.
            link = [c["id"]] if c else ["rec00000000000000"]
            return orders.create({"Customer": link, "Price": o.get("price"), "Qty": o.get("qty", 1)}), 201
        if parts == ["orders"]:
            # Each with the customer it links to, under "linked".
            return {"orders": orders.all(expand=["Customer"])}
        if parts == ["sales"]:
            return {"totals": sales.totals()}       # kept as orders are written: no record read
        if len(parts) >= 2 and parts[0] == "customers":
            c = customer(parts[1])
            if c is None:
                return {"error": f"no customer {parts[1]}"}, 404
            if len(parts) == 2 and request.method == "PATCH":
                return customers.update(c["id"], request.json() or {})
            if len(parts) == 2 and request.method == "DELETE":
                return customers.delete(c["id"])
            if parts[2:] == ["photo"] and request.method == "PUT":
                return customers.upload(c["id"], "Photo", request.body, "photo.svg", "image/svg+xml")
            if parts[2:] == ["photo"]:
                photo = c["fields"]["Photo"][-1]
                return Response(lemmas_db.attachment(photo), 200, [("content-type", photo["type"])])
    except lemmas_db.DbError as e:
        # The store's refusal, and its code to match on.
        status = {"LEMMAS_DUPLICATE": 409, "LEMMAS_RULE": 422, "LEMMAS_NOT_FOUND": 404}.get(e.code, 400)
        return {"error": str(e), "code": e.code}, status
    return {"try": ["POST /setup", "POST /customers", "POST /orders", "/sales"]}, 404
`,
      js: `const json = (v, status = 200) => Response.json(v, { status });

async function setup(env) {
  const { Customers, Orders } = env.TABLES;
  // Rules, checked by the store on every write. The same again changes nothing.
  await Customers.setField("Name", { schema: { type: "string" }, required: true, unique: true });
  await Orders.setField("Customer", { link: { table: "Customers" }, required: true });
  await Orders.setField("Who", { lookup: { link: "Customer", field: "Name" } });
  await Orders.setField("Total", { formula: 'fields["Price"] * fields["Qty"]' });
  await Orders.setField("Number", { auto: "number" });
  await Orders.setField("By", { auto: "createdBy" });
  await env.DB.rollup("Sales").define({ from: "Orders", by: ["Who"], sum: ["Total"] });
  return { Customers: await Customers.fields(), Orders: await Orders.fields() };
}

export default {
  async fetch(request, env) {
    const { Customers, Orders } = env.TABLES;
    const parts = new URL(request.url).pathname.split("/").filter(Boolean).map(decodeURIComponent);
    const customer = (name) => Customers.where("Name", "=", name).first();
    const is = (...p) => p.length === parts.length && p.every((x, i) => x === parts[i]);
    try {
      if (is("setup") && request.method === "POST") return json(await setup(env));
      if (is("customers") && request.method === "POST") return json(await Customers.create(await request.json()), 201);
      if (is("orders") && request.method === "POST") {
        const o = await request.json();
        const c = await customer(o.customer ?? "");
        // A link holds record ids: an id with no record is refused.
        const link = [c ? c.id : "rec00000000000000"];
        return json(await Orders.create({ Customer: link, Price: o.price, Qty: o.qty ?? 1 }), 201);
      }
      // Each with the customer it links to, under "linked".
      if (is("orders")) return json({ orders: await Orders.select({ expand: ["Customer"] }).all() });
      if (is("sales")) return json({ totals: await env.DB.rollup("Sales").totals() });   // kept as orders are written: no record read
      if (parts.length >= 2 && parts[0] === "customers") {
        const c = await customer(parts[1]);
        if (!c) return json({ error: \`no customer \${parts[1]}\` }, 404);
        if (parts.length === 2 && request.method === "PATCH") return json(await Customers.update(c.id, await request.json()));
        if (parts.length === 2 && request.method === "DELETE") return json(await Customers.destroy(c.id));
        if (parts[2] === "photo" && request.method === "PUT") return json(await Customers.upload(c.id, "Photo", await request.bytes(), { filename: "photo.svg", contentType: "image/svg+xml" }));
        if (parts[2] === "photo") return env.DB.attachment(c.fields.Photo.at(-1));   // a Response of the file
      }
    } catch (e) {
      // The store's refusal, and its code to match on.
      const status = { LEMMAS_DUPLICATE: 409, LEMMAS_RULE: 422, LEMMAS_NOT_FOUND: 404 }[e.code] ?? 400;
      return json({ error: e.message, code: e.code }, status);
    }
    return json({ try: ["POST /setup", "POST /customers", "POST /orders", "/sales"] }, 404);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://shop.lab.test/setup", body: "" },
      { method: "POST", url: "http://shop.lab.test/customers", body: `{"Name": "ada"}` },
      { method: "POST", url: "http://shop.lab.test/customers", body: `{"Name": "ada"}` },
      { method: "POST", url: "http://shop.lab.test/orders", body: `{"customer": "ada", "price": 4, "qty": 3}` },
      { method: "POST", url: "http://shop.lab.test/orders", body: `{"customer": "ada", "price": 10}` },
      { method: "POST", url: "http://shop.lab.test/orders", body: `{"customer": "nobody", "price": 1}` },
      { url: "http://shop.lab.test/orders" },
      { method: "PATCH", url: "http://shop.lab.test/customers/ada", body: `{"Name": "ada lovelace"}` },
      { url: "http://shop.lab.test/sales" },
      { method: "PUT", url: "http://shop.lab.test/customers/ada%20lovelace/photo", body: `<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120"><circle cx="60" cy="60" r="50" fill="#7a5cff"/><text x="60" y="72" font-size="36" text-anchor="middle" fill="#fff">AL</text></svg>` },
      { url: "http://shop.lab.test/customers/ada%20lovelace/photo" },
      { method: "DELETE", url: "http://shop.lab.test/customers/ada%20lovelace" },
    ],
  },
  {
    id: "singletons",
    title: "Singletons: counters, sequences, limiters",
    text: `<p>A <b>singleton</b> is a small piece of state with a kind and a name, like the hit counter for a page or the rate limit for one IP address (Cloudflare calls these Durable Objects). Every call on one runs <b>one at a time, in order</b>. So two requests can't both read 41 and both write 42, and nothing needs a lock.</p>
<p>Lab has ready-made kinds, kept with the function's database (<code>db</code> on its line): in JavaScript <code>env.SINGLETONS</code>, in Python <code>lemmas_db.counter</code>, <code>lemmas_db.sequence</code>, ... This lesson uses three:</p>
<ul><li><code>counter("visits").add()</code> gives the new count; <code>.get()</code> reads <code>{ state, alarm }</code>.</li>
<li><code>sequence("orders").next()</code> gives 1, 2, 3, ... and never the same number twice, even when two orders come in at once.</li>
<li><code>limiter("ip:1.2.3.4", { capacity: 30, perSecond: 1 })</code> is a token bucket: <code>take(cost)</code> answers <code>{ allowed, remaining }</code>. Here a search costs 10 of 30 tokens, which come back at 1 a second: 3 searches, then one every 10 seconds.</li></ul>
<p>Every call is stored before it answers. <code>{ answer: "memory" }</code> (<code>answer="memory"</code>) answers once it has run instead, and a crash can lose it; it suits a counter that only needs to be roughly right. <b>This is a preview</b> of Lab's API, so its names may still change.</p>
<p>Each call is a REST request on the db link (<code>POST /singleton/_/counter/visits</code>). On Lab, the calls on one singleton queue on the node it reached, and each burst is written in one commit; the course runs that same code (Lab's store, built for the browser). Visit, place two orders, then search four times from the same address: the fourth is a 429. The Databases tab shows each singleton's state.</p>`,
    fns: [{
      name: "shop",
      db: true,
      py: `import lemmas_db


def handle(request):
    if request.path == "/" and request.method == "GET":
        visits = lemmas_db.counter("visits").add(answer="memory")   # roughly right is fine
        return {"visits": visits}

    if request.path == "/orders" and request.method == "POST":
        number = lemmas_db.sequence("orders").next()    # never handed out twice
        return {"order": number}, 201

    if request.path == "/search":
        ip = request.query.get("ip", "0.0.0.0")
        limit = lemmas_db.limiter(f"ip:{ip}", capacity=30, per_second=1)
        r = limit.take(10)
        if not r["allowed"]:
            return {"error": "too many searches: try again in a few seconds", **r}, 429
        return {"results": ["dune", "piranesi"], **r}

    return {"try": ["/", "POST /orders", "/search?ip=1.2.3.4"]}, 404
`,
      js: `export default {
  async fetch(request, env) {
    const one = env.SINGLETONS;            // the function's database's singletons
    const url = new URL(request.url);

    if (url.pathname === "/" && request.method === "GET") {
      const visits = await one.counter("visits").add(1, { answer: "memory" });   // roughly right is fine
      return Response.json({ visits });
    }

    if (url.pathname === "/orders" && request.method === "POST") {
      const order = await one.sequence("orders").next();    // never handed out twice
      return Response.json({ order }, { status: 201 });
    }

    if (url.pathname === "/search") {
      const ip = url.searchParams.get("ip") ?? "0.0.0.0";
      const limit = one.limiter(\`ip:\${ip}\`, { capacity: 30, perSecond: 1 });
      const r = await limit.take(10);
      if (!r.allowed) return Response.json({ error: "too many searches: try again in a few seconds", ...r }, { status: 429 });
      return Response.json({ results: ["dune", "piranesi"], ...r });
    }

    return Response.json({ try: ["/", "POST /orders", "/search?ip=1.2.3.4"] }, { status: 404 });
  },
};
`,
    }],
    tries: [
      { url: "http://shop.lab.test/" },
      { method: "POST", url: "http://shop.lab.test/orders", body: "" },
      { method: "POST", url: "http://shop.lab.test/orders", body: "" },
      { url: "http://shop.lab.test/search?ip=1.2.3.4" },
      { url: "http://shop.lab.test/search?ip=1.2.3.4" },
      { url: "http://shop.lab.test/search?ip=1.2.3.4" },
      { url: "http://shop.lab.test/search?ip=1.2.3.4" },
    ],
  },
  {
    id: "singletons2",
    title: "Singletons: state, rooms and locks",
    text: `<p>Three more kinds:</p>
<ul><li><code>get("game", "g1")</code> (<code>lemmas_db.singleton("game", "g1")</code>) is one of your own kind, holding any JSON state. <code>apply(update, { when })</code> changes it with MongoDB's update operators (<code>$inc</code>, <code>$set</code>, <code>$push</code>, ...), but only if <code>when</code>, a filter on the state, matches. It answers <code>{ applied, state }</code>. Because calls for one name run in turn, nothing can change the state between the check and the change.</li>
<li><code>room("lobby").merge({ ada: "here" })</code> merges keys into a shared map; <code>null</code> (<code>None</code>) removes one. Use it for presence: who is online, and what they are doing.</li>
<li><code>lock("nightly").acquire({ holder, leaseMs })</code> answers <code>{ ok, holder, until }</code>. Only one holder at a time, until it calls <code>release(holder)</code> or the lease runs out, so a crashed worker can't hold the lock forever.</li></ul>
<p>Any of them can <code>setAlarm(time)</code>, to be called back later; alarms are kept but don't fire yet, on Lab or here. <b>This is a preview</b> of Lab's API, so its names may still change.</p>
<p>Score twice, finish the game, and try to score again: <code>when: { done: { $ne: true } }</code> refuses it. (<code>$ne</code> also matches a field that isn't there yet, which <code>$lt</code> would not.) Then join and leave the lobby, and have two workers race for a lock.</p>`,
    fns: [{
      name: "game",
      db: true,
      py: `import lemmas_db


def handle(request):
    parts = request.path.strip("/").split("/")

    # /games/ID/score?points=N and /games/ID/finish: a game's state
    if parts[0] == "games" and len(parts) == 3 and request.method == "POST":
        game = lemmas_db.singleton("game", parts[1])
        if parts[2] == "score":
            points = int(request.query.get("points", "1"))
            r = game.apply({"$inc": {"score": points}}, when={"done": {"$ne": True}})
            if not r["applied"]:
                return {"error": "the game is over", **r}, 409
            return r
        if parts[2] == "finish":
            return game.apply({"$set": {"done": True}})

    # /lobby?user=NAME&status=...: who is here
    if parts[0] == "lobby":
        lobby = lemmas_db.room("lobby")
        user = request.query.get("user")
        if request.method == "PUT":
            return lobby.merge({user: request.query.get("status", "here")})
        if request.method == "DELETE":
            return lobby.merge({user: None})        # None removes the key
        return lobby.get()["state"] or {}

    # /jobs/NAME/run?worker=W and /jobs/NAME/done?worker=W: one at a time
    if parts[0] == "jobs" and len(parts) == 3 and request.method == "POST":
        lock = lemmas_db.lock(parts[1])
        worker = request.query.get("worker", "w1")
        if parts[2] == "run":
            r = lock.acquire(holder=worker, lease_ms=60_000)
            return (r, 200) if r["ok"] else ({"error": f"{r['holder']} is running it", **r}, 409)
        if parts[2] == "done":
            return lock.release(worker)

    return {"try": ["POST /games/g1/score?points=3", "PUT /lobby?user=ada", "POST /jobs/nightly/run?worker=w1"]}, 404
`,
      js: `export default {
  async fetch(request, env) {
    const one = env.SINGLETONS;
    const url = new URL(request.url);
    const q = (k, d) => url.searchParams.get(k) ?? d;
    const parts = url.pathname.split("/").filter(Boolean);
    const json = (v, status = 200) => Response.json(v, { status });

    // /games/ID/score?points=N and /games/ID/finish: a game's state
    if (parts[0] === "games" && parts.length === 3 && request.method === "POST") {
      const game = one.get("game", parts[1]);
      if (parts[2] === "score") {
        const r = await game.apply({ $inc: { score: Number(q("points", "1")) } }, { when: { done: { $ne: true } } });
        return r.applied ? json(r) : json({ error: "the game is over", ...r }, 409);
      }
      if (parts[2] === "finish") return json(await game.apply({ $set: { done: true } }));
    }

    // /lobby?user=NAME&status=...: who is here
    if (parts[0] === "lobby") {
      const lobby = one.room("lobby");
      const user = q("user");
      if (request.method === "PUT") return json(await lobby.merge({ [user]: q("status", "here") }));
      if (request.method === "DELETE") return json(await lobby.merge({ [user]: null }));   // null removes the key
      return json((await lobby.get()).state ?? {});
    }

    // /jobs/NAME/run?worker=W and /jobs/NAME/done?worker=W: one at a time
    if (parts[0] === "jobs" && parts.length === 3 && request.method === "POST") {
      const lock = one.lock(parts[1]);
      const worker = q("worker", "w1");
      if (parts[2] === "run") {
        const r = await lock.acquire({ holder: worker, leaseMs: 60_000 });
        return r.ok ? json(r) : json({ error: \`\${r.holder} is running it\`, ...r }, 409);
      }
      if (parts[2] === "done") return json(await lock.release(worker));
    }

    return json({ try: ["POST /games/g1/score?points=3", "PUT /lobby?user=ada", "POST /jobs/nightly/run?worker=w1"] }, 404);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://game.lab.test/games/g1/score?points=3", body: "" },
      { method: "POST", url: "http://game.lab.test/games/g1/score?points=4", body: "" },
      { method: "POST", url: "http://game.lab.test/games/g1/finish", body: "" },
      { method: "POST", url: "http://game.lab.test/games/g1/score?points=5", body: "" },
      { method: "PUT", url: "http://game.lab.test/lobby?user=ada&status=here", body: "" },
      { method: "PUT", url: "http://game.lab.test/lobby?user=grace&status=away", body: "" },
      { method: "DELETE", url: "http://game.lab.test/lobby?user=ada", body: "" },
      { method: "POST", url: "http://game.lab.test/jobs/nightly/run?worker=w1", body: "" },
      { method: "POST", url: "http://game.lab.test/jobs/nightly/run?worker=w2", body: "" },
      { method: "POST", url: "http://game.lab.test/jobs/nightly/done?worker=w1", body: "" },
      { method: "POST", url: "http://game.lab.test/jobs/nightly/run?worker=w2", body: "" },
    ],
  },
  {
    id: "automations",
    title: "Automations: a function run when records change",
    text: `<p>An <b>automation</b> runs a function when something happens in a database: a record is <code>created</code>, <code>updated</code> or <code>deleted</code>, or comes to <code>matches</code> a filter; or at a schedule (<code>{ every: "15m" }</code>, <code>{ cron: "0 2 * * *" }</code>, in UTC); or at a singleton's alarm. It is kept in the database itself: <code>env.AUTOMATIONS.set(name, { table, on, function })</code> in JavaScript, <code>lemmas_db.automations().set(name, {...})</code> in Python (<code>env.DATABASES.shop.automations</code> / <code>lemmas_db.database("shop").automations</code> for a shared one). It may call only a function of the tenant that has the database on its line, so here <code>orders</code> and <code>notify</code> share <code>db=shop</code>.</p>
<ul><li>Once a write commits, its events go out to the function as a request through the gateway, as a visitor's would: a <code>POST</code> with the event as JSON (<code>trigger</code>, <code>table</code>, <code>recordId</code>, <code>record</code>, <code>previous</code>, <code>changed</code>, <code>attempt</code>) and a <code>Lemmas-Event</code> header.</li>
<li>The runtime gives it to the handler's <code>automation(event, env)</code> (in Python, the app's <code>automation(event)</code>). Before that, it checks the event by reading it back from the database it came from, so a visitor can't fake one: try it, and get a 403.</li>
<li>When the handler returns, the event is done. If it throws, or the answer is a 408, 429 or 5xx, the event is sent again later. Any other answer gives up on it. <code>get(name)</code> shows an automation's latest runs, and <code>test(name)</code> sends one event now.</li></ul>
<p>The course sends each request's events once its answer is back, and the Log shows them under the request. It has no clock running between requests, so a schedule fires on the first request after it is due.</p>
<p>Set up the two automations, place two orders and pay one, then read what <code>notify</code> logged and the automations' latest runs. Last, <code>orders</code> sends <code>notify</code> a made-up event (it has <code>call=notify</code>), which is refused.</p>`,
    fns: [
      {
        name: "orders",
        databases: ["shop"],
        calls: ["notify"],
        py: `import lemmas_db
from wasi_http import call

shop = lemmas_db.database("shop")
orders = shop.table("Orders")


def handle(request):
    parts = request.path.split("?")[0].strip("/").split("/")
    if parts == ["setup"] and request.method == "POST":
        autos = shop.automations
        # On a new order, and on an order that comes to be paid (once: not
        # again while it stays paid). notify has db=shop on its line.
        autos.set("new-order", {"table": "Orders", "on": "created", "function": "notify"})
        autos.set("paid", {"table": "Orders", "on": "matches", "filter": {"Status": "Paid"}, "function": "notify"})
        return {"automations": autos.list()}
    if parts == ["orders"] and request.method == "POST":
        o = request.json() or {}
        return orders.create({"Item": o.get("item", "?"), "Status": "Open"}), 201
    if parts[0] == "orders" and parts[2:] == ["pay"]:
        found = orders.where("Item", "=", parts[1]).first()
        if found is None:
            return {"error": f"no order for {parts[1]}"}, 404
        return orders.update(found["id"], {"Status": "Paid"})
    if parts == ["log"]:
        return {"log": [r["fields"] for r in shop.table("Log").all()]}
    if parts == ["automations"]:
        # Each with its latest runs: when, which event, how it went.
        return {a["name"]: shop.automations.get(a["name"])["runs"] for a in shop.automations.list()}
    if parts == ["fake"] and request.method == "POST":
        # An event no database sent: the runtime reads it back first, finds none, and refuses it.
        r = call("notify", "/", "POST", {"lemmas-event": "evt00000000000000", "lemmas-database": "shop"}, {"trigger": "created", "record": {"fields": {"Item": "free money"}}})
        return {"notify answered": r.status_code, "text": r.text()}, 403
    return {"try": ["POST /setup", "POST /orders", "POST /orders/ITEM/pay", "/log", "/automations"]}, 404
`,
        js: `const json = (v, status = 200) => Response.json(v, { status });

export default {
  async fetch(request, env) {
    const shop = env.DATABASES.shop;
    const orders = shop.table("Orders");
    const parts = new URL(request.url).pathname.split("/").filter(Boolean);
    if (parts[0] === "setup" && request.method === "POST") {
      // On a new order, and on an order that comes to be paid (once: not
      // again while it stays paid). notify has db=shop on its line.
      await shop.automations.set("new-order", { table: "Orders", on: "created", function: "notify" });
      await shop.automations.set("paid", { table: "Orders", on: "matches", filter: { Status: "Paid" }, function: "notify" });
      return json({ automations: await shop.automations.list() });
    }
    if (parts.length === 1 && parts[0] === "orders" && request.method === "POST") {
      const { item = "?" } = await request.json();
      return json(await orders.create({ Item: item, Status: "Open" }), 201);
    }
    if (parts[0] === "orders" && parts[2] === "pay") {
      const found = await orders.where("Item", "=", parts[1]).first();
      if (!found) return json({ error: \`no order for \${parts[1]}\` }, 404);
      return json(await orders.update(found.id, { Status: "Paid" }));
    }
    if (parts[0] === "log") return json({ log: (await shop.table("Log").select({}).all()).map((r) => r.fields) });
    if (parts[0] === "automations") {
      // Each with its latest runs: when, which event, how it went.
      const out = {};
      for (const a of await shop.automations.list()) out[a.name] = (await shop.automations.get(a.name)).runs;
      return json(out);
    }
    if (parts[0] === "fake" && request.method === "POST") {
      // An event no database sent: the runtime reads it back first, finds none, and refuses it.
      const r = await call("notify", "/", { method: "POST", headers: { "lemmas-event": "evt00000000000000", "lemmas-database": "shop" }, body: JSON.stringify({ trigger: "created", record: { fields: { Item: "free money" } } }) });
      return json({ "notify answered": r.status, text: await r.text() }, 403);
    }
    return json({ try: ["POST /setup", "POST /orders", "POST /orders/ITEM/pay", "/log", "/automations"] }, 404);
  },
};
`,
      },
      {
        name: "notify",
        databases: ["shop"],
        py: `import lemmas_db

log = lemmas_db.database("shop").table("Log")


def automation(event):
    # The event, already checked by the runtime. A raise here: sent again later.
    item = event["record"]["fields"].get("Item")
    print("event", event["automation"], event["trigger"], item)
    log.create({"Automation": event["automation"], "Trigger": event["trigger"], "Item": item, "Attempt": event["attempt"]})


def handle(request):
    return {"hint": "notify takes its automations' events"}, 404
`,
        js: `export default {
  // The event, already checked by the runtime. A throw here: sent again later.
  async automation(event, env) {
    const item = event.record?.fields?.Item;
    console.log("event", event.automation, event.trigger, item);
    await env.DATABASES.shop.table("Log").create({ Automation: event.automation, Trigger: event.trigger, Item: item, Attempt: event.attempt });
  },
  async fetch() {
    return Response.json({ hint: "notify takes its automations' events" }, { status: 404 });
  },
};
`,
      },
    ],
    tries: [
      { method: "POST", url: "http://orders.lab.test/setup", body: "" },
      { method: "POST", url: "http://orders.lab.test/orders", body: `{"item": "kettle"}` },
      { method: "POST", url: "http://orders.lab.test/orders", body: `{"item": "teapot"}` },
      { method: "POST", url: "http://orders.lab.test/orders/kettle/pay", body: "" },
      { url: "http://orders.lab.test/log" },
      { url: "http://orders.lab.test/automations" },
      { method: "POST", url: "http://orders.lab.test/fake", body: "" },
    ],
  },
];
export const LESSONS = [...COURSE, ...EXAMPLES];

export const LANGS = {
  python: { title: "Python", file: "app.py", key: "py", mode: "python", program: "python", size: "25 MB" },
  javascript: { title: "JavaScript", file: "app.js", key: "js", mode: "javascript", program: "qjs", size: "1.5 MB" },
};
