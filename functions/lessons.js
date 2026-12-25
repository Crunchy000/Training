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
    title: "Tables: records",
    text: `<p>A function keeps data in <b>tables of records</b>. A record looks like <code>{ id, createdTime, fields }</code>, and its fields can be any JSON. A table comes into being with its first record.</p>
<p>With <code>db</code> on its line, a function has its own database. Its tables are <code>env.TABLES.Tasks</code> in JavaScript and <code>lemmas_db.table("Tasks")</code> in Python.</p>
<ul><li><code>create(fields)</code> stores a record and gives it back with its new <code>id</code>.</li>
<li><code>find(id)</code> reads one record. If there is none, it fails with the code <code>LEMMAS_NOT_FOUND</code>.</li>
<li><code>all()</code> reads every record (<code>select().all()</code> in JavaScript).</li></ul>
<p>Add two tasks, list them, then ask for one that isn't there. The Databases tab shows the table.</p>`,
    fns: [{
      name: "tasks",
      db: true,
      py: `import lemmas_db

tasks = lemmas_db.table("Tasks")


def handle(request):
    if request.method == "POST":
        return tasks.create(request.json()), 201

    record_id = request.path.strip("/")
    if record_id:
        try:
            return tasks.find(record_id)
        except lemmas_db.DbError as e:
            if e.code == "LEMMAS_NOT_FOUND":
                return {"error": "no such task"}, 404
            raise

    return tasks.all()
`,
      js: `export default {
  async fetch(request, env) {
    const tasks = env.TABLES.Tasks;

    if (request.method === "POST") {
      const task = await tasks.create(await request.json());
      return Response.json(task, { status: 201 });
    }

    const id = new URL(request.url).pathname.slice(1);
    if (id) {
      try {
        return Response.json(await tasks.find(id));
      } catch (e) {
        if (e.code === "LEMMAS_NOT_FOUND") return Response.json({ error: "no such task" }, { status: 404 });
        throw e;
      }
    }

    return Response.json(await tasks.select().all());
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://tasks.lab.test/", body: `{"Name": "write the docs", "Points": 3}` },
      { method: "POST", url: "http://tasks.lab.test/", body: `{"Name": "ship it", "Points": 8}` },
      { url: "http://tasks.lab.test/" },
      { url: "http://tasks.lab.test/rec00000000000000" },
    ],
  },
  {
    id: "queries",
    title: "Tables: queries",
    text: `<p>You build a query a step at a time:</p>
<ul><li><code>where(field, op, value)</code> is the main condition, read through that field's index: <code>=</code>, <code>in</code>, or a range (<code>&gt;</code>, <code>&gt;=</code>, <code>&lt;</code>, <code>&lt;=</code>). A query has one.</li>
<li><code>filter(field, op, value)</code> adds more conditions, as many as you like, of any kind (<code>!=</code> and <code>contains</code> too).</li>
<li><code>order("asc")</code> or <code>order("desc")</code> sorts along the <code>where</code> field. With no <code>where</code>, records come in the order they were made.</li>
<li><code>limit(n)</code> caps the count, and <code>all()</code> runs the query.</li></ul>
<p>There is no sort by another field: sort in your own code instead. That way no query is quietly slow on a big table.</p>
<p>Add the books, then ask for the newer ones, the science fiction, and both together.</p>`,
    fns: [{
      name: "books",
      db: true,
      py: `import lemmas_db

books = lemmas_db.table("Books")

BOOKS = [
    {"Title": "Dune", "Year": 1965, "Genre": "sf"},
    {"Title": "Earthsea", "Year": 1968, "Genre": "fantasy"},
    {"Title": "Piranesi", "Year": 2020, "Genre": "fantasy"},
    {"Title": "Klara and the Sun", "Year": 2021, "Genre": "sf"},
]


def handle(request):
    if request.method == "POST":
        return books.create(BOOKS), 201

    after = request.query.get("after")
    genre = request.query.get("genre")
    if after:
        q = books.where("Year", ">", int(after)).order("desc")
    else:
        q = books.order("asc")
    if genre:
        q = q.filter("Genre", "=", genre)

    return [f'{b["fields"]["Title"]} ({b["fields"]["Year"]})' for b in q.limit(10).all()]
`,
      js: `const BOOKS = [
  { Title: "Dune", Year: 1965, Genre: "sf" },
  { Title: "Earthsea", Year: 1968, Genre: "fantasy" },
  { Title: "Piranesi", Year: 2020, Genre: "fantasy" },
  { Title: "Klara and the Sun", Year: 2021, Genre: "sf" },
];

export default {
  async fetch(request, env) {
    const books = env.TABLES.Books;
    if (request.method === "POST") {
      return Response.json(await books.create(BOOKS), { status: 201 });
    }

    const url = new URL(request.url);
    const after = url.searchParams.get("after");
    const genre = url.searchParams.get("genre");
    let q = after ? books.where("Year", ">", Number(after)).order("desc") : books.order("asc");
    if (genre) q = q.filter("Genre", "=", genre);

    const found = await q.limit(10).all();
    return Response.json(found.map((b) => b.fields.Title + " (" + b.fields.Year + ")"));
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://books.lab.test/", body: "" },
      { url: "http://books.lab.test/?after=1966" },
      { url: "http://books.lab.test/?genre=sf" },
      { url: "http://books.lab.test/?after=1966&genre=sf" },
    ],
  },
  {
    id: "changes",
    title: "Tables: changing records",
    text: `<ul><li><code>update(id, fields)</code> changes only the fields you give it. Giving a field <code>null</code> (<code>None</code>) empties it.</li>
<li><code>increment(id, { Votes: 1 })</code> adds to a number in one step, so two votes at the same moment are both counted.</li>
<li><code>update(id, fields, { when })</code> (<code>when=</code> in Python) makes the change only if the record still matches a filter, checked and changed in one step. If it doesn't match, the call fails with <code>LEMMAS_CONDITION</code>.</li></ul>
<p>Make a task called "ship" and vote for it twice. Then let ada claim it, and watch grace's claim fail because someone already has it.</p>
<p>There's more in the docs: <code>upsert</code> updates a record whose fields match or makes one if none does, and <code>transaction([...])</code> runs several calls all or nothing.</p>`,
    fns: [{
      name: "tasks",
      db: true,
      py: `import lemmas_db

tasks = lemmas_db.table("Tasks")


def handle(request):
    name, _, action = request.path.strip("/").partition("/")
    if not action:
        return tasks.create({"Name": name, "Votes": 0}), 201

    task = tasks.where("Name", "=", name).first()
    if task is None:
        return {"error": f"no task {name}"}, 404

    if action == "vote":
        return tasks.increment(task["id"], {"Votes": 1})

    if action == "claim":
        try:
            return tasks.update(task["id"], {"Owner": request.query["by"]}, when={"Owner": {"empty": True}})
        except lemmas_db.DbError as e:
            if e.code == "LEMMAS_CONDITION":
                return {"error": f'{task["fields"]["Owner"]} has it already'}, 409
            raise

    return {"error": "not found"}, 404
`,
      js: `export default {
  async fetch(request, env) {
    const tasks = env.TABLES.Tasks;
    const url = new URL(request.url);
    const [name, action] = url.pathname.split("/").filter(Boolean);
    if (!action) {
      return Response.json(await tasks.create({ Name: name, Votes: 0 }), { status: 201 });
    }

    const task = await tasks.where("Name", "=", name).first();
    if (!task) return Response.json({ error: "no task " + name }, { status: 404 });

    if (action === "vote") {
      return Response.json(await tasks.increment(task.id, { Votes: 1 }));
    }

    if (action === "claim") {
      try {
        const owner = url.searchParams.get("by");
        return Response.json(await tasks.update(task.id, { Owner: owner }, { when: { Owner: { empty: true } } }));
      } catch (e) {
        if (e.code === "LEMMAS_CONDITION") return Response.json({ error: task.fields.Owner + " has it already" }, { status: 409 });
        throw e;
      }
    }

    return Response.json({ error: "not found" }, { status: 404 });
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://tasks.lab.test/ship", body: "" },
      { method: "POST", url: "http://tasks.lab.test/ship/vote", body: "" },
      { method: "POST", url: "http://tasks.lab.test/ship/vote", body: "" },
      { method: "POST", url: "http://tasks.lab.test/ship/claim?by=ada", body: "" },
      { method: "POST", url: "http://tasks.lab.test/ship/claim?by=grace", body: "" },
    ],
  },
  {
    id: "rules",
    title: "Fields: rules",
    text: `<p>A table doesn't need a schema, but you can give a field a <b>rule</b>, and the store checks it on every write:</p>
<ul><li><code>schema</code> is a small part of JSON Schema, such as <code>{ type: "string" }</code>.</li>
<li><code>required: true</code> means every record must have the field.</li>
<li><code>unique: true</code> means no two records can share a value.</li></ul>
<p>A write that breaks a rule fails with <code>LEMMAS_RULE</code>, or <code>LEMMAS_DUPLICATE</code> for a value that's taken. <code>setField</code> (<code>set_field</code> in Python) with the same rule again changes nothing, so this function can set it on every request. <code>fields()</code> lists the rules.</p>
<p>Sign up ada, then try her email again, a user with no email, and one whose email is a number. Last, list the rules.</p>`,
    fns: [{
      name: "users",
      db: true,
      py: `import lemmas_db

users = lemmas_db.table("Users")


def handle(request):
    users.set_field("Email", schema={"type": "string"}, required=True, unique=True)

    if request.method == "GET":
        return users.fields()

    try:
        return users.create(request.json()), 201
    except lemmas_db.DbError as e:
        return {"error": str(e), "code": e.code}, 422
`,
      js: `export default {
  async fetch(request, env) {
    const users = env.TABLES.Users;
    await users.setField("Email", { schema: { type: "string" }, required: true, unique: true });

    if (request.method === "GET") {
      return Response.json(await users.fields());
    }

    try {
      return Response.json(await users.create(await request.json()), { status: 201 });
    } catch (e) {
      return Response.json({ error: e.message, code: e.code }, { status: 422 });
    }
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://users.lab.test/", body: `{"Email": "ada@example.com", "Name": "Ada"}` },
      { method: "POST", url: "http://users.lab.test/", body: `{"Email": "ada@example.com", "Name": "Ada again"}` },
      { method: "POST", url: "http://users.lab.test/", body: `{"Name": "No email"}` },
      { method: "POST", url: "http://users.lab.test/", body: `{"Email": 42}` },
      { url: "http://users.lab.test/" },
    ],
  },
  {
    id: "links",
    title: "Fields: links and lookups",
    text: `<ul><li>A <b>link</b> field holds the ids of records in another table: <code>{ link: { table: "Customers" } }</code>. A write with an id that has no record fails, and so does deleting a customer that orders still link to.</li>
<li>A <b>lookup</b> field copies a field from the linked record: <code>{ lookup: { link: "Customer", field: "Name" } }</code>. The store keeps the copy up to date if the customer is renamed.</li>
<li><code>select({ expand: ["Customer"] })</code> (<code>all(expand=[...])</code> in Python) brings each order's linked customer along, under <code>linked</code>.</li></ul>
<p>Add a customer, place two orders for her, then list the orders.</p>`,
    fns: [{
      name: "shop",
      db: true,
      py: `import lemmas_db

customers = lemmas_db.table("Customers")
orders = lemmas_db.table("Orders")


def handle(request):
    orders.set_field("Customer", link={"table": "Customers"})
    orders.set_field("Who", lookup={"link": "Customer", "field": "Name"})

    if request.path == "/customers":
        return customers.create(request.json()), 201

    if request.method == "POST":
        order = request.json()
        customer = customers.where("Name", "=", order["customer"]).first()
        if customer is None:
            return {"error": "no such customer"}, 404
        return orders.create({"Item": order["item"], "Customer": [customer["id"]]}), 201

    return orders.all(expand=["Customer"])
`,
      js: `export default {
  async fetch(request, env) {
    const { Customers, Orders } = env.TABLES;
    await Orders.setField("Customer", { link: { table: "Customers" } });
    await Orders.setField("Who", { lookup: { link: "Customer", field: "Name" } });

    if (new URL(request.url).pathname === "/customers") {
      return Response.json(await Customers.create(await request.json()), { status: 201 });
    }

    if (request.method === "POST") {
      const order = await request.json();
      const customer = await Customers.where("Name", "=", order.customer).first();
      if (!customer) return Response.json({ error: "no such customer" }, { status: 404 });
      return Response.json(await Orders.create({ Item: order.item, Customer: [customer.id] }), { status: 201 });
    }

    return Response.json(await Orders.select({ expand: ["Customer"] }).all());
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://shop.lab.test/customers", body: `{"Name": "ada"}` },
      { method: "POST", url: "http://shop.lab.test/orders", body: `{"customer": "ada", "item": "tea"}` },
      { method: "POST", url: "http://shop.lab.test/orders", body: `{"customer": "ada", "item": "cake"}` },
      { url: "http://shop.lab.test/orders" },
    ],
  },
  {
    id: "totals",
    title: "Fields: formulas and totals",
    text: `<ul><li>A <b>formula</b> field is worked out by the store each time the record is written: <code>{ formula: 'Price * Qty' }</code>, in CEL. To name a field the table doesn't have yet, write <code>fields["Price"]</code>.</li>
<li>A <b>rollup</b> keeps a table's totals for each group as records are written, so reading them reads no records at all: <code>env.DB.rollup("Sales").define({ from: "Orders", by: ["Item"], sum: ["Total"] })</code> (<code>lemmas_db.rollup("Sales")</code> in Python). Besides <code>sum</code>, a rollup can keep <code>average</code>, <code>min</code>, <code>max</code> and <code>distinct</code>.</li></ul>
<p>Place three orders, then read the totals for each item.</p>`,
    fns: [{
      name: "sales",
      db: true,
      py: `import lemmas_db

orders = lemmas_db.table("Orders")
sales = lemmas_db.rollup("Sales")


def handle(request):
    orders.set_field("Total", formula='fields["Price"] * fields["Qty"]')
    sales.define({"from": "Orders", "by": ["Item"], "sum": ["Total"]})

    if request.method == "POST":
        return orders.create(request.json()), 201

    return sales.totals()
`,
      js: `export default {
  async fetch(request, env) {
    const orders = env.TABLES.Orders;
    const sales = env.DB.rollup("Sales");
    await orders.setField("Total", { formula: 'fields["Price"] * fields["Qty"]' });
    await sales.define({ from: "Orders", by: ["Item"], sum: ["Total"] });

    if (request.method === "POST") {
      return Response.json(await orders.create(await request.json()), { status: 201 });
    }

    return Response.json(await sales.totals());
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://sales.lab.test/", body: `{"Item": "tea", "Price": 3, "Qty": 2}` },
      { method: "POST", url: "http://sales.lab.test/", body: `{"Item": "cake", "Price": 4, "Qty": 1}` },
      { method: "POST", url: "http://sales.lab.test/", body: `{"Item": "tea", "Price": 3, "Qty": 1}` },
      { url: "http://sales.lab.test/" },
    ],
  },
  {
    id: "attachments",
    title: "Fields: attachments",
    text: `<p>A field can hold files. <code>upload(id, "File", bytes, { filename, contentType })</code> adds a file of up to 3 MB to a record's field. The field then lists it as <code>{ id, filename, size, type }</code>.</p>
<p><code>env.DB.attachment(file)</code> reads a file back as a Response, which you can return as it is. In Python, <code>lemmas_db.attachment(file)</code> gives you its bytes.</p>
<p>Ask for the logo before there is one, upload it, then look at it.</p>`,
    fns: [{
      name: "files",
      db: true,
      py: `import lemmas_db
from wasi_http import Response

docs = lemmas_db.table("Docs")


def handle(request):
    if request.method == "PUT":
        doc = docs.create({"Name": "logo"})
        return docs.upload(doc["id"], "File", request.body, "logo.svg", "image/svg+xml"), 201

    doc = docs.where("Name", "=", "logo").first()
    if doc is None:
        return {"error": "no logo yet"}, 404
    file = doc["fields"]["File"][0]
    return Response(lemmas_db.attachment(file), 200, [("content-type", file["type"])])
`,
      js: `export default {
  async fetch(request, env) {
    const docs = env.TABLES.Docs;

    if (request.method === "PUT") {
      const doc = await docs.create({ Name: "logo" });
      const bytes = await request.bytes();
      return Response.json(await docs.upload(doc.id, "File", bytes, { filename: "logo.svg", contentType: "image/svg+xml" }), { status: 201 });
    }

    const doc = await docs.where("Name", "=", "logo").first();
    if (!doc) return Response.json({ error: "no logo yet" }, { status: 404 });
    return env.DB.attachment(doc.fields.File[0]);
  },
};
`,
    }],
    tries: [
      { url: "http://files.lab.test/" },
      { method: "PUT", url: "http://files.lab.test/", body: `<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120"><circle cx="60" cy="60" r="50" fill="#7a5cff"/><text x="60" y="72" font-size="36" text-anchor="middle" fill="#fff">AL</text></svg>` },
      { url: "http://files.lab.test/" },
    ],
  },
  {
    id: "singletons",
    title: "Singletons: counters and sequences",
    text: `<p>A <b>singleton</b> is one small piece of state with a kind and a name, such as the visit counter for a page. Calls on one singleton run <b>one at a time, in order</b>, so two requests can never both read 41 and both write 42.</p>
<ul><li><code>counter("visits").add()</code> adds one and gives back the new count.</li>
<li><code>sequence("orders").next()</code> gives 1, 2, 3 and so on, never the same number twice.</li></ul>
<p>They live in the function's database: <code>env.SINGLETONS</code> in JavaScript, <code>lemmas_db.counter(...)</code> and <code>lemmas_db.sequence(...)</code> in Python.</p>
<p>Visit twice, then place two orders. The Databases tab shows each singleton.</p>`,
    fns: [{
      name: "shop",
      db: true,
      py: `import lemmas_db


def handle(request):
    if request.method == "POST":
        return {"order": lemmas_db.sequence("orders").next()}, 201

    return {"visits": lemmas_db.counter("visits").add()}
`,
      js: `export default {
  async fetch(request, env) {
    if (request.method === "POST") {
      const order = await env.SINGLETONS.sequence("orders").next();
      return Response.json({ order }, { status: 201 });
    }

    const visits = await env.SINGLETONS.counter("visits").add();
    return Response.json({ visits });
  },
};
`,
    }],
    tries: [
      { url: "http://shop.lab.test/" },
      { url: "http://shop.lab.test/" },
      { method: "POST", url: "http://shop.lab.test/orders", body: "" },
      { method: "POST", url: "http://shop.lab.test/orders", body: "" },
    ],
  },
  {
    id: "limits",
    title: "Singletons: rate limits",
    text: `<p>A <b>limiter</b> is a token bucket: <code>limiter(name, { capacity: 30, perSecond: 1 })</code> (<code>capacity=30, per_second=1</code> in Python) holds up to 30 tokens, and they refill at one a second. <code>take(cost)</code> answers <code>{ allowed, remaining }</code>.</p>
<p>Name one limiter per caller, such as <code>"ip:1.2.3.4"</code>, and each caller gets its own bucket.</p>
<p>Here a search costs 10 tokens, so an address gets three searches, then one every 10 seconds. Search four times: the fourth is refused with a 429.</p>`,
    fns: [{
      name: "search",
      db: true,
      py: `import lemmas_db


def handle(request):
    ip = request.query.get("ip", "0.0.0.0")
    limit = lemmas_db.limiter(f"ip:{ip}", capacity=30, per_second=1)

    r = limit.take(10)
    if not r["allowed"]:
        return {"error": "too many searches, try again soon"}, 429
    return {"results": ["dune", "piranesi"], "remaining": r["remaining"]}
`,
      js: `export default {
  async fetch(request, env) {
    const ip = new URL(request.url).searchParams.get("ip") ?? "0.0.0.0";
    const limit = env.SINGLETONS.limiter("ip:" + ip, { capacity: 30, perSecond: 1 });

    const r = await limit.take(10);
    if (!r.allowed) return Response.json({ error: "too many searches, try again soon" }, { status: 429 });
    return Response.json({ results: ["dune", "piranesi"], remaining: r.remaining });
  },
};
`,
    }],
    tries: [
      { url: "http://search.lab.test/?ip=1.2.3.4" },
      { url: "http://search.lab.test/?ip=1.2.3.4" },
      { url: "http://search.lab.test/?ip=1.2.3.4" },
      { url: "http://search.lab.test/?ip=1.2.3.4" },
    ],
  },
  {
    id: "singletons2",
    title: "Singletons: state",
    text: `<p><code>get("game", "g1")</code> (<code>lemmas_db.singleton("game", "g1")</code>) is a singleton of your own kind, holding any JSON state.</p>
<p><code>apply(update, { when })</code> changes the state with MongoDB's update operators (<code>$inc</code>, <code>$set</code>, <code>$push</code>, ...), but only if <code>when</code>, a filter on the state, matches. It answers <code>{ applied, state }</code>. Calls run in turn, so nothing can sneak in between the check and the change.</p>
<p>Score twice, finish the game, then try to score again: <code>when: { done: { $ne: true } }</code> refuses it.</p>`,
    fns: [{
      name: "game",
      db: true,
      py: `import lemmas_db

game = lemmas_db.singleton("game", "g1")


def handle(request):
    if request.path == "/finish":
        return game.apply({"$set": {"done": True}})

    points = int(request.query.get("points", "1"))
    r = game.apply({"$inc": {"score": points}}, when={"done": {"$ne": True}})
    if not r["applied"]:
        return {"error": "the game is over", "state": r["state"]}, 409
    return r
`,
      js: `export default {
  async fetch(request, env) {
    const game = env.SINGLETONS.get("game", "g1");
    const url = new URL(request.url);

    if (url.pathname === "/finish") {
      return Response.json(await game.apply({ $set: { done: true } }));
    }

    const points = Number(url.searchParams.get("points") ?? 1);
    const r = await game.apply({ $inc: { score: points } }, { when: { done: { $ne: true } } });
    if (!r.applied) return Response.json({ error: "the game is over", state: r.state }, { status: 409 });
    return Response.json(r);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://game.lab.test/score?points=3", body: "" },
      { method: "POST", url: "http://game.lab.test/score?points=4", body: "" },
      { method: "POST", url: "http://game.lab.test/finish", body: "" },
      { method: "POST", url: "http://game.lab.test/score?points=5", body: "" },
    ],
  },
  {
    id: "lobby",
    title: "Singletons: rooms",
    text: `<p>A <b>room</b> is a shared map of keys. <code>room("lobby").merge({ ada: "here" })</code> sets keys, and a key set to <code>null</code> (<code>None</code>) is removed. <code>get()</code> reads <code>{ state }</code>.</p>
<p>Use a room for presence: who is online, and what they are doing.</p>
<p>Let ada and grace join, then ada leave, then see who is still in the lobby.</p>`,
    fns: [{
      name: "lobby",
      db: true,
      py: `import lemmas_db

lobby = lemmas_db.room("lobby")


def handle(request):
    user = request.query.get("user")
    if request.method == "PUT":
        return lobby.merge({user: request.query.get("status", "here")})
    if request.method == "DELETE":
        return lobby.merge({user: None})
    return lobby.get()["state"]
`,
      js: `export default {
  async fetch(request, env) {
    const lobby = env.SINGLETONS.room("lobby");
    const url = new URL(request.url);
    const user = url.searchParams.get("user");

    if (request.method === "PUT") {
      return Response.json(await lobby.merge({ [user]: url.searchParams.get("status") ?? "here" }));
    }
    if (request.method === "DELETE") {
      return Response.json(await lobby.merge({ [user]: null }));
    }
    return Response.json((await lobby.get()).state);
  },
};
`,
    }],
    tries: [
      { method: "PUT", url: "http://lobby.lab.test/?user=ada", body: "" },
      { method: "PUT", url: "http://lobby.lab.test/?user=grace&status=away", body: "" },
      { method: "DELETE", url: "http://lobby.lab.test/?user=ada", body: "" },
      { url: "http://lobby.lab.test/" },
    ],
  },
  {
    id: "locks",
    title: "Singletons: locks",
    text: `<p>A <b>lock</b> lets one worker at a time do a job. <code>lock("nightly").acquire({ holder, leaseMs })</code> (<code>holder=..., lease_ms=...</code> in Python) answers <code>{ ok, holder, until }</code>.</p>
<p>The holder keeps the lock until it calls <code>release(holder)</code> or the lease runs out. That way a worker that crashes can't hold the lock forever.</p>
<p>Have two workers race for the lock, then let the first one finish so the second one gets it.</p>`,
    fns: [{
      name: "jobs",
      db: true,
      py: `import lemmas_db

lock = lemmas_db.lock("nightly")


def handle(request):
    worker = request.query.get("worker", "w1")
    if request.path == "/done":
        return lock.release(worker)

    r = lock.acquire(holder=worker, lease_ms=60_000)
    if not r["ok"]:
        return {"error": f'{r["holder"]} is running it'}, 409
    return r
`,
      js: `export default {
  async fetch(request, env) {
    const lock = env.SINGLETONS.lock("nightly");
    const url = new URL(request.url);
    const worker = url.searchParams.get("worker") ?? "w1";

    if (url.pathname === "/done") {
      return Response.json(await lock.release(worker));
    }

    const r = await lock.acquire({ holder: worker, leaseMs: 60000 });
    if (!r.ok) return Response.json({ error: r.holder + " is running it" }, { status: 409 });
    return Response.json(r);
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://jobs.lab.test/run?worker=w1", body: "" },
      { method: "POST", url: "http://jobs.lab.test/run?worker=w2", body: "" },
      { method: "POST", url: "http://jobs.lab.test/done?worker=w1", body: "" },
      { method: "POST", url: "http://jobs.lab.test/run?worker=w2", body: "" },
    ],
  },
  {
    id: "automations",
    title: "Automations",
    text: `<p>An <b>automation</b> runs a function when something happens in a database. <code>env.AUTOMATIONS.set("welcome", { table: "Users", on: "created", function: "signup" })</code> (<code>lemmas_db.automations().set(...)</code> in Python) runs <code>signup</code> once for each new user, after the write is stored.</p>
<p>The function gets each event in its <code>automation(event, env)</code> handler (<code>automation(event)</code> in Python). <code>event.record</code> is the record. If the handler throws, the event is sent again later.</p>
<p>Besides <code>created</code>, an automation can fire on <code>updated</code> and <code>deleted</code>, on <code>matches</code> (a filter), and on a schedule: <code>{ every: "15m" }</code> or <code>{ cron: "0 2 * * *" }</code>. A function can only be called for a database on its own line.</p>
<p>Sign up two users, then read the welcome emails the automation wrote. The Log shows each event under the request that caused it.</p>`,
    fns: [{
      name: "signup",
      db: true,
      py: `import lemmas_db

users = lemmas_db.table("Users")
emails = lemmas_db.table("Emails")


def handle(request):
    lemmas_db.automations().set("welcome", {"table": "Users", "on": "created", "function": "signup"})

    if request.method == "POST":
        return users.create(request.json()), 201
    return [e["fields"] for e in emails.all()]


def automation(event):
    name = event["record"]["fields"]["Name"]
    emails.create({"To": name, "Text": f"Welcome, {name}!"})
`,
      js: `export default {
  async fetch(request, env) {
    await env.AUTOMATIONS.set("welcome", { table: "Users", on: "created", function: "signup" });

    if (request.method === "POST") {
      return Response.json(await env.TABLES.Users.create(await request.json()), { status: 201 });
    }
    const emails = await env.TABLES.Emails.select().all();
    return Response.json(emails.map((e) => e.fields));
  },

  // Called once for each new user, after the write is stored.
  async automation(event, env) {
    const name = event.record.fields.Name;
    await env.TABLES.Emails.create({ To: name, Text: "Welcome, " + name + "!" });
  },
};
`,
    }],
    tries: [
      { method: "POST", url: "http://signup.lab.test/", body: `{"Name": "ada"}` },
      { method: "POST", url: "http://signup.lab.test/", body: `{"Name": "grace"}` },
      { url: "http://signup.lab.test/" },
    ],
  },
];
export const LESSONS = [...COURSE, ...EXAMPLES];

export const LANGS = {
  python: { title: "Python", file: "app.py", key: "py", mode: "python", program: "python", size: "25 MB" },
  javascript: { title: "JavaScript", file: "app.js", key: "js", mode: "javascript", program: "qjs", size: "1.5 MB" },
};
