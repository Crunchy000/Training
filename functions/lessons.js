// The functions course: each lesson is a small app of one or more
// functions, in Python and in JavaScript, with requests to try in the
// browser. `fns[].db` is `db` on the function's tenant line (its own
// database: a durable object), `databases` is `db=NAME,...` (shared ones,
// as D1's are), `calls` is `call=NAME,...`, and a lesson with `hidden` is kept but not
// shown. `part` is the part of the course a lesson belongs to (PARTS, at the
// end). In a lesson's text, an element with class `py` or `js` is shown in
// that language only, and a try's `say` is what the request does, in plain
// words. The lessons use fixed data: none writes what a request sends
// into a table. The example apps (../examples/) are not lessons: they are
// on GitHub, and the checks run them (test.mjs).

const COURSE = [
  {
    id: "hello",
    part: "functions",
    title: "A function",
    text: `<p>A <b>function</b> is a small program that answers web requests. A request comes in, your code runs, and what it returns goes back.</p>
<ul><li class="py">The code is <code>handle(request)</code> in <code>app.py</code>. Return a <code>dict</code> and it goes out as JSON.</li>
<li class="js">The code is <code>fetch(request)</code> in <code>app.js</code>, as on Cloudflare Workers. It returns a <code>Response</code>.</li>
<li>Each function has an address, <code>http://NAME.lab.test/</code>. This one is <code>hello</code>.</li>
<li>The <b>tenant line</b> above the code is how Lab knows the function: its name, who owns it (the tenant), its language, and later what it may use.</li></ul>
<p>Press the requests under Try it, in order, and read each answer. Then change the code and press one again: your change runs straight away.</p>`,
    fns: [{
      name: "hello",
      py: `def handle(request):
    name = request.query.get("name", "world")
    print("hello was asked for", request.path)  # goes to the Log
    return {
        "hello": name,
        "path": request.path,
        "query": request.query,
    }
`,
      js: `export default {
  async fetch(request) {
    const url = new URL(request.url);
    const name = url.searchParams.get("name") ?? "world";
    console.log("hello was asked for", url.pathname); // goes to the Log
    return Response.json({
      hello: name,
      path: url.pathname,
      query: Object.fromEntries(url.searchParams),
    });
  },
};
`,
    }],
    tries: [
      { say: "Say hello", url: "http://hello.lab.test/" },
      { say: "Say hello to Ada", url: "http://hello.lab.test/greet?name=Ada" },
    ],
  },
  {
    id: "routes",
    part: "functions",
    title: "Routes and status codes",
    text: `<p>One function can answer many paths. Look at the path, and choose what to return.</p>
<p>Every answer has a <b>status code</b>. It is 200 (fine) unless you say otherwise, and 404 means there is nothing at that address.</p>
<p class="py">To set the status, return it after the body: <code>return body, 404</code>.</p>
<p class="js">To set the status, pass it to the response: <code>Response.json(body, { status: 404 })</code>.</p>`,
    fns: [{
      name: "books",
      py: `BOOKS = {
    "1": {"title": "The Hobbit", "year": 1937},
    "2": {"title": "Dune", "year": 1965},
}


def handle(request):
    if request.path == "/books":
        return BOOKS

    if request.path.startswith("/books/"):
        book_id = request.path.removeprefix("/books/")
        if book_id in BOOKS:
            return BOOKS[book_id]
        return {"error": f"no book {book_id}"}, 404

    return {"error": "try /books"}, 404
`,
      js: `const BOOKS = {
  1: { title: "The Hobbit", year: 1937 },
  2: { title: "Dune", year: 1965 },
};

export default {
  async fetch(request) {
    const path = new URL(request.url).pathname;

    if (path === "/books") {
      return Response.json(BOOKS);
    }

    if (path.startsWith("/books/")) {
      const id = path.slice("/books/".length);
      if (id in BOOKS) return Response.json(BOOKS[id]);
      return Response.json({ error: "no book " + id }, { status: 404 });
    }

    return Response.json({ error: "try /books" }, { status: 404 });
  },
};
`,
    }],
    tries: [
      { say: "List the books", url: "http://books.lab.test/books" },
      { say: "Read one book", url: "http://books.lab.test/books/2" },
      { say: "A book that isn't there: 404", url: "http://books.lab.test/books/9" },
      { say: "A path with no route: 404", url: "http://books.lab.test/films" },
    ],
  },
  {
    id: "bodies",
    part: "functions",
    title: "Methods and JSON bodies",
    text: `<p>A request has a <b>method</b>: <code>GET</code> reads, and <code>POST</code> sends something new. A <code>POST</code> carries a <b>body</b>, usually JSON, which <code>request.json()</code> reads.</p>
<p>Check what you were sent before you use it. Two more status codes help: 201 means something was made, and 400 means the request was wrong.</p>
<p>This function only sends the book back. You can also choose a method and write a body yourself, in the browser's bar.</p>`,
    fns: [{
      name: "books",
      py: `def handle(request):
    if request.method != "POST":
        return {"hint": "send a book with POST"}

    book = request.json()
    if "title" not in book:
        return {"error": "a book needs a title"}, 400

    return {"made": book}, 201
`,
      js: `export default {
  async fetch(request) {
    if (request.method !== "POST") {
      return Response.json({ hint: "send a book with POST" });
    }

    const book = await request.json();
    if (!("title" in book)) {
      return Response.json({ error: "a book needs a title" }, { status: 400 });
    }

    return Response.json({ made: book }, { status: 201 });
  },
};
`,
    }],
    tries: [
      { say: "Ask with GET", url: "http://books.lab.test/" },
      { say: "Send a book with POST: 201", method: "POST", url: "http://books.lab.test/", body: `{"title": "Emma", "year": 1815}` },
      { say: "A book with no title: 400", method: "POST", url: "http://books.lab.test/", body: `{"year": 1815}` },
    ],
  },
  {
    id: "calls",
    part: "functions",
    title: "Calling another function",
    text: `<p>One function can ask another for something. Here <code>shop</code> adds up a basket, and asks <code>prices</code> what each item costs. The two tabs above the code show both.</p>
<ul><li><code>call("prices", "/apple")</code> sends a request to the function named <code>prices</code> and gives back its response.</li>
<li>A function may only call the ones its tenant line names: <code>call=prices</code>.</li></ul>
<p>The Log under the browser shows each call that <code>shop</code> makes.</p>`,
    fns: [{
      name: "shop",
      calls: ["prices"],
      py: `from wasi_http import call


def handle(request):
    items = request.query["items"].split(",")
    total = 0
    for item in items:
        answer = call("prices", "/" + item)
        if answer.status_code == 404:
            return {"error": f"we do not sell {item}"}, 404
        total += answer.json()["pence"]
    return {"items": items, "total_pence": total}
`,
      js: `export default {
  async fetch(request) {
    const url = new URL(request.url);
    const items = url.searchParams.get("items").split(",");
    let total = 0;
    for (const item of items) {
      const answer = await call("prices", "/" + item);
      if (answer.status === 404) {
        return Response.json({ error: "we do not sell " + item }, { status: 404 });
      }
      total += (await answer.json()).pence;
    }
    return Response.json({ items, total_pence: total });
  },
};
`,
    }, {
      name: "prices",
      py: `PRICES = {"apple": 35, "pear": 40, "mango": 120}


def handle(request):
    item = request.path.strip("/")
    if item not in PRICES:
        return {"error": "no such item"}, 404
    return {"item": item, "pence": PRICES[item]}
`,
      js: `const PRICES = { apple: 35, pear: 40, mango: 120 };

export default {
  async fetch(request) {
    const item = new URL(request.url).pathname.slice(1);
    if (!(item in PRICES)) {
      return Response.json({ error: "no such item" }, { status: 404 });
    }
    return Response.json({ item, pence: PRICES[item] });
  },
};
`,
    }],
    tries: [
      { say: "Ask prices for one price", url: "http://prices.lab.test/apple" },
      { say: "Ask shop to add up a basket", url: "http://shop.lab.test/?items=apple,pear,mango" },
      { say: "An item that isn't sold: 404", url: "http://shop.lab.test/?items=apple,kiwi" },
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
    part: "tables",
    title: "Records",
    text: `<p>A function forgets everything between requests. To keep something, put it in a <b>table</b>. A table holds <b>records</b>, and a record is an id, the time it was made, and your own fields.</p>
<p>The word <code>db</code> on the tenant line gives this function its own database. You don't have to create the table: it appears with its first record.</p>
<ul><li><code>create(fields)</code> stores a record and gives it back with its new <code>id</code>.</li>
<li class="py"><code>all()</code> reads every record.</li>
<li class="js"><code>select().all()</code> reads every record.</li>
<li><code>find(id)</code> reads one record. If there isn't one, it fails with the code <code>LEMMAS_NOT_FOUND</code>.</li></ul>
<p>The Databases tab, beside the Log, shows what is stored. To start a lesson again, press <b>Clear this lesson's data</b>.</p>`,
    fns: [{
      name: "tasks",
      db: true,
      py: `import lemmas_db

tasks = lemmas_db.table("Tasks")


def handle(request):
    if request.path == "/add":
        return tasks.create({"Name": "Write the docs", "Points": 3}), 201

    if request.path == "/":
        return tasks.all()

    task_id = request.path.strip("/")
    try:
        return tasks.find(task_id)
    except lemmas_db.DbError as e:
        if e.code != "LEMMAS_NOT_FOUND":
            raise
        return {"error": "no such task"}, 404
`,
      js: `export default {
  async fetch(request, env) {
    const tasks = env.TABLES.Tasks;
    const path = new URL(request.url).pathname;

    if (path === "/add") {
      const task = await tasks.create({ Name: "Write the docs", Points: 3 });
      return Response.json(task, { status: 201 });
    }

    if (path === "/") {
      return Response.json(await tasks.select().all());
    }

    const id = path.slice(1);
    try {
      return Response.json(await tasks.find(id));
    } catch (e) {
      if (e.code !== "LEMMAS_NOT_FOUND") throw e;
      return Response.json({ error: "no such task" }, { status: 404 });
    }
  },
};
`,
    }],
    tries: [
      { say: "Add a task", method: "POST", url: "http://tasks.lab.test/add", body: "" },
      { say: "Add it again: a second record, with its own id", method: "POST", url: "http://tasks.lab.test/add", body: "" },
      { say: "List every task", url: "http://tasks.lab.test/" },
      { say: "Read a task that isn't there: 404", url: "http://tasks.lab.test/rec00000000000000" },
    ],
  },
  {
    id: "queries",
    part: "tables",
    title: "Queries",
    text: `<p>A <b>query</b> picks out some of a table's records. You build it a step at a time, and <code>all()</code> runs it.</p>
<ul><li><code>where(field, op, value)</code> finds records by one field: <code>=</code>, <code>&gt;</code>, <code>&gt;=</code>, <code>&lt;</code>, <code>&lt;=</code> or <code>in</code>. It is quick on a big table, and a query can have one.</li>
<li><code>filter(field, op, value)</code> narrows what <code>where</code> found. Add as many as you like, and use any test, such as <code>!=</code> or <code>contains</code>.</li>
<li><code>order("desc")</code> puts the highest value of the <code>where</code> field first, and <code>order("asc")</code> the lowest.</li>
<li><code>limit(n)</code> stops after <code>n</code> records.</li></ul>
<p>A query sorts only by its <code>where</code> field. To sort by another, sort the answer in your own code.</p>`,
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
    if request.path == "/add":
        return books.create(BOOKS), 201

    if request.path == "/sf":
        query = books.where("Genre", "=", "sf")
    elif request.path == "/newest":
        query = books.where("Year", ">", 1966).order("desc").limit(2)
    else:
        query = books.where("Year", ">", 1966).filter("Genre", "=", "sf")

    return [book["fields"] for book in query.all()]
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
    const path = new URL(request.url).pathname;

    if (path === "/add") {
      return Response.json(await books.create(BOOKS), { status: 201 });
    }

    let query;
    if (path === "/sf") {
      query = books.where("Genre", "=", "sf");
    } else if (path === "/newest") {
      query = books.where("Year", ">", 1966).order("desc").limit(2);
    } else {
      query = books.where("Year", ">", 1966).filter("Genre", "=", "sf");
    }

    const found = await query.all();
    return Response.json(found.map((book) => book.fields));
  },
};
`,
    }],
    tries: [
      { say: "Add the four books", method: "POST", url: "http://books.lab.test/add", body: "" },
      { say: "The science fiction", url: "http://books.lab.test/sf" },
      { say: "The two newest", url: "http://books.lab.test/newest" },
      { say: "Science fiction since 1966", url: "http://books.lab.test/new-sf" },
    ],
  },
  {
    id: "changes",
    part: "tables",
    title: "Changing records",
    text: `<p>Three calls change a record that is already there. Each takes the record's id.</p>
<ul><li><code>update(id, fields)</code> changes the fields you give and leaves the rest alone.</li>
<li><code>increment(id, fields)</code> adds to a number. Two votes at the same moment are both counted, which reading the number and writing it back can't promise.</li>
<li class="py"><code>delete(id)</code> removes the record.</li>
<li class="js"><code>destroy(id)</code> removes the record.</li></ul>
<p>This function finds the task by its name first, to get the id.</p>`,
    fns: [{
      name: "tasks",
      db: true,
      py: `import lemmas_db

tasks = lemmas_db.table("Tasks")


def handle(request):
    if request.path == "/add":
        return tasks.create({"Name": "Ship it", "Votes": 0}), 201

    task = tasks.where("Name", "=", "Ship it").first()
    if task is None:
        return {"error": "no such task"}, 404

    if request.path == "/vote":
        return tasks.increment(task["id"], {"Votes": 1})
    if request.path == "/finish":
        return tasks.update(task["id"], {"Done": True})
    if request.path == "/remove":
        return tasks.delete(task["id"])
    return task
`,
      js: `export default {
  async fetch(request, env) {
    const tasks = env.TABLES.Tasks;
    const path = new URL(request.url).pathname;

    if (path === "/add") {
      const made = await tasks.create({ Name: "Ship it", Votes: 0 });
      return Response.json(made, { status: 201 });
    }

    const task = await tasks.where("Name", "=", "Ship it").first();
    if (!task) {
      return Response.json({ error: "no such task" }, { status: 404 });
    }

    if (path === "/vote") {
      return Response.json(await tasks.increment(task.id, { Votes: 1 }));
    }
    if (path === "/finish") {
      return Response.json(await tasks.update(task.id, { Done: true }));
    }
    if (path === "/remove") {
      return Response.json(await tasks.destroy(task.id));
    }
    return Response.json(task);
  },
};
`,
    }],
    tries: [
      { say: "Add a task", method: "POST", url: "http://tasks.lab.test/add", body: "" },
      { say: "Vote for it", method: "POST", url: "http://tasks.lab.test/vote", body: "" },
      { say: "Vote again", method: "POST", url: "http://tasks.lab.test/vote", body: "" },
      { say: "Mark it done: the votes stay", method: "POST", url: "http://tasks.lab.test/finish", body: "" },
      { say: "Remove it", method: "POST", url: "http://tasks.lab.test/remove", body: "" },
    ],
  },
  {
    id: "claims",
    part: "tables",
    title: "Change it only if",
    text: `<p>Two people click "book this seat" at the same moment. If your code reads the seat, sees it is free, and then writes, both can win.</p>
<p>Give <code>update</code> a <b>condition</b> instead: <span class="py"><code>when={"Holder": {"empty": True}}</code></span><span class="js"><code>{ when: { Holder: { empty: true } } }</code></span>. The database checks it and makes the change in one step, so only one of them can win.</p>
<p>If the condition isn't true, nothing changes and the call fails with the code <code>LEMMAS_CONDITION</code>.</p>`,
    fns: [{
      name: "seats",
      db: true,
      py: `import lemmas_db

seats = lemmas_db.table("Seats")

PEOPLE = {"/ada": "Ada", "/grace": "Grace"}


def handle(request):
    if request.path == "/add":
        return seats.create({"Seat": "A1"}), 201

    seat = seats.where("Seat", "=", "A1").first()
    if seat is None or request.path not in PEOPLE:
        return {"error": "not found"}, 404

    try:
        return seats.update(
            seat["id"],
            {"Holder": PEOPLE[request.path]},
            when={"Holder": {"empty": True}},
        )
    except lemmas_db.DbError as e:
        if e.code != "LEMMAS_CONDITION":
            raise
        return {"error": "seat A1 is taken"}, 409
`,
      js: `const PEOPLE = { "/ada": "Ada", "/grace": "Grace" };

export default {
  async fetch(request, env) {
    const seats = env.TABLES.Seats;
    const path = new URL(request.url).pathname;

    if (path === "/add") {
      return Response.json(await seats.create({ Seat: "A1" }), { status: 201 });
    }

    const seat = await seats.where("Seat", "=", "A1").first();
    if (!seat || !(path in PEOPLE)) {
      return Response.json({ error: "not found" }, { status: 404 });
    }

    try {
      const booked = await seats.update(
        seat.id,
        { Holder: PEOPLE[path] },
        { when: { Holder: { empty: true } } },
      );
      return Response.json(booked);
    } catch (e) {
      if (e.code !== "LEMMAS_CONDITION") throw e;
      return Response.json({ error: "seat A1 is taken" }, { status: 409 });
    }
  },
};
`,
    }],
    tries: [
      { say: "Add seat A1", method: "POST", url: "http://seats.lab.test/add", body: "" },
      { say: "Ada books it", method: "POST", url: "http://seats.lab.test/ada", body: "" },
      { say: "Grace tries to book it: 409", method: "POST", url: "http://seats.lab.test/grace", body: "" },
    ],
  },
  {
    id: "rules",
    part: "tables",
    title: "Field rules",
    text: `<p>A field can hold anything until you give it a <b>rule</b>. Then the database checks every write, whichever function makes it.</p>
<ul><li class="py"><code>schema={"type": "string"}</code> says what kind of value it holds.</li>
<li class="js"><code>schema: { type: "string" }</code> says what kind of value it holds.</li>
<li><code>required</code> means every record must have the field.</li>
<li><code>unique</code> means no two records can have the same value.</li></ul>
<p>A write that breaks a rule fails, and nothing is stored. The code is <code>LEMMAS_DUPLICATE</code> for a value that is taken, and <code>LEMMAS_RULE</code> for the rest.</p>
<p>The function sets its rule on every request. That is fine: setting the same rule again changes nothing.</p>`,
    fns: [{
      name: "users",
      db: true,
      py: `import lemmas_db

users = lemmas_db.table("Users")

USERS = {
    "/ada": {"Name": "Ada", "Email": "ada@example.com"},
    "/bob": {"Name": "Bob", "Email": "ada@example.com"},  # Ada's email
    "/grace": {"Name": "Grace"},  # no email
    "/alan": {"Name": "Alan", "Email": 42},  # not text
}


def handle(request):
    users.set_field(
        "Email",
        schema={"type": "string"},
        required=True,
        unique=True,
    )

    if request.path not in USERS:
        return users.all()

    try:
        return users.create(USERS[request.path]), 201
    except lemmas_db.DbError as e:
        return {"error": str(e), "code": e.code}, 422
`,
      js: `const USERS = {
  "/ada": { Name: "Ada", Email: "ada@example.com" },
  "/bob": { Name: "Bob", Email: "ada@example.com" }, // Ada's email
  "/grace": { Name: "Grace" }, // no email
  "/alan": { Name: "Alan", Email: 42 }, // not text
};

export default {
  async fetch(request, env) {
    const users = env.TABLES.Users;
    const path = new URL(request.url).pathname;
    await users.setField("Email", {
      schema: { type: "string" },
      required: true,
      unique: true,
    });

    if (!(path in USERS)) {
      return Response.json(await users.select().all());
    }

    try {
      const user = await users.create(USERS[path]);
      return Response.json(user, { status: 201 });
    } catch (e) {
      return Response.json({ error: e.message, code: e.code }, { status: 422 });
    }
  },
};
`,
    }],
    tries: [
      { say: "Add Ada", method: "POST", url: "http://users.lab.test/ada", body: "" },
      { say: "Add Bob with Ada's email: refused", method: "POST", url: "http://users.lab.test/bob", body: "" },
      { say: "Add Grace with no email: refused", method: "POST", url: "http://users.lab.test/grace", body: "" },
      { say: "Add Alan with a number for an email: refused", method: "POST", url: "http://users.lab.test/alan", body: "" },
      { say: "List the users: only Ada", url: "http://users.lab.test/" },
    ],
  },
  {
    id: "links",
    part: "tables",
    title: "Links",
    text: `<p>A <b>link</b> joins a record to one in another table. Here each order links to the customer who placed it.</p>
<ul><li>The rule <span class="py"><code>link={"table": "Customers"}</code></span><span class="js"><code>link: { table: "Customers" }</code></span> makes <code>Customer</code> a link field. It holds a list of customer ids.</li>
<li>The database keeps links true. An order can't link to a customer that isn't there, and a customer with orders can't be deleted.</li>
<li><code>expand</code> brings the customer's record along with each order, under <code>linked</code>, so you don't have to look it up yourself.</li></ul>`,
    fns: [{
      name: "shop",
      db: true,
      py: `import lemmas_db

customers = lemmas_db.table("Customers")
orders = lemmas_db.table("Orders")


def handle(request):
    orders.set_field("Customer", link={"table": "Customers"})

    if request.path == "/add":
        ada = customers.create({"Name": "Ada", "City": "London"})
        return orders.create({"Item": "tea", "Customer": [ada["id"]]}), 201

    if request.path == "/nobody":
        try:
            return orders.create({"Item": "cake", "Customer": ["rec00000000000000"]})
        except lemmas_db.DbError as e:
            return {"error": str(e), "code": e.code}, 422

    return orders.all(expand=["Customer"])
`,
      js: `export default {
  async fetch(request, env) {
    const customers = env.TABLES.Customers;
    const orders = env.TABLES.Orders;
    const path = new URL(request.url).pathname;
    await orders.setField("Customer", { link: { table: "Customers" } });

    if (path === "/add") {
      const ada = await customers.create({ Name: "Ada", City: "London" });
      const order = await orders.create({ Item: "tea", Customer: [ada.id] });
      return Response.json(order, { status: 201 });
    }

    if (path === "/nobody") {
      try {
        const order = { Item: "cake", Customer: ["rec00000000000000"] };
        return Response.json(await orders.create(order));
      } catch (e) {
        return Response.json({ error: e.message, code: e.code }, { status: 422 });
      }
    }

    return Response.json(await orders.select({ expand: ["Customer"] }).all());
  },
};
`,
    }],
    tries: [
      { say: "Add Ada and her order for tea", method: "POST", url: "http://shop.lab.test/add", body: "" },
      { say: "An order for a customer that isn't there: refused", method: "POST", url: "http://shop.lab.test/nobody", body: "" },
      { say: "List the orders, each with its customer", url: "http://shop.lab.test/" },
    ],
  },
  {
    id: "lookups",
    part: "tables",
    title: "Lookups",
    text: `<p>A <b>lookup</b> field shows a field of the linked record. Here each order has a <code>CustomerName</code>, taken from the customer it links to.</p>
<p>You never write a lookup field. The database fills it in, and when the customer's name changes, it changes in their orders too.</p>
<p>The rule names the link to follow and the field to copy: <span class="py"><code>lookup={"link": "Customer", "field": "Name"}</code></span><span class="js"><code>lookup: { link: "Customer", field: "Name" }</code></span>. The value is a list, because a link can hold more than one record.</p>`,
    fns: [{
      name: "shop",
      db: true,
      py: `import lemmas_db

customers = lemmas_db.table("Customers")
orders = lemmas_db.table("Orders")


def handle(request):
    orders.set_field("Customer", link={"table": "Customers"})
    orders.set_field("CustomerName", lookup={"link": "Customer", "field": "Name"})

    if request.path == "/add":
        ada = customers.create({"Name": "Ada"})
        return orders.create({"Item": "tea", "Customer": [ada["id"]]}), 201

    if request.path == "/rename":
        ada = customers.where("Name", "=", "Ada").first()
        if ada is None:
            return {"error": "no customer called Ada"}, 404
        return customers.update(ada["id"], {"Name": "Ada Lovelace"})

    return orders.all()
`,
      js: `export default {
  async fetch(request, env) {
    const customers = env.TABLES.Customers;
    const orders = env.TABLES.Orders;
    const path = new URL(request.url).pathname;
    await orders.setField("Customer", { link: { table: "Customers" } });
    await orders.setField("CustomerName", {
      lookup: { link: "Customer", field: "Name" },
    });

    if (path === "/add") {
      const ada = await customers.create({ Name: "Ada" });
      const order = await orders.create({ Item: "tea", Customer: [ada.id] });
      return Response.json(order, { status: 201 });
    }

    if (path === "/rename") {
      const ada = await customers.where("Name", "=", "Ada").first();
      if (!ada) {
        return Response.json({ error: "no customer called Ada" }, { status: 404 });
      }
      const renamed = await customers.update(ada.id, { Name: "Ada Lovelace" });
      return Response.json(renamed);
    }

    return Response.json(await orders.select().all());
  },
};
`,
    }],
    tries: [
      { say: "Add Ada and her order: see CustomerName", method: "POST", url: "http://shop.lab.test/add", body: "" },
      { say: "Rename Ada", method: "POST", url: "http://shop.lab.test/rename", body: "" },
      { say: "List the orders: the name has changed", url: "http://shop.lab.test/" },
    ],
  },
  {
    id: "formulas",
    part: "tables",
    title: "Formulas",
    text: `<p>A <b>formula</b> field is worked out from the record's other fields. Here <code>Total</code> is the price times the quantity.</p>
<p>The database works it out each time the record is written, so you never set it yourself and it can't be out of date. You can query it like any other field.</p>
<p>Inside a formula, <code>fields["Price"]</code> means this record's <code>Price</code>.</p>`,
    fns: [{
      name: "orders",
      db: true,
      py: `import lemmas_db

orders = lemmas_db.table("Orders")

ORDERS = {
    "/tea": {"Item": "tea", "Price": 3, "Qty": 2},
    "/cake": {"Item": "cake", "Price": 4, "Qty": 1},
}


def handle(request):
    orders.set_field("Total", formula='fields["Price"] * fields["Qty"]')

    if request.path in ORDERS:
        return orders.create(ORDERS[request.path]), 201

    return orders.where("Total", ">", 5).all()
`,
      js: `const ORDERS = {
  "/tea": { Item: "tea", Price: 3, Qty: 2 },
  "/cake": { Item: "cake", Price: 4, Qty: 1 },
};

export default {
  async fetch(request, env) {
    const orders = env.TABLES.Orders;
    const path = new URL(request.url).pathname;
    await orders.setField("Total", {
      formula: 'fields["Price"] * fields["Qty"]',
    });

    if (path in ORDERS) {
      const order = await orders.create(ORDERS[path]);
      return Response.json(order, { status: 201 });
    }

    return Response.json(await orders.where("Total", ">", 5).all());
  },
};
`,
    }],
    tries: [
      { say: "Order two teas: see the Total", method: "POST", url: "http://orders.lab.test/tea", body: "" },
      { say: "Order one cake", method: "POST", url: "http://orders.lab.test/cake", body: "" },
      { say: "Orders with a Total over 5: only the tea", url: "http://orders.lab.test/" },
    ],
  },
  {
    id: "attachments",
    part: "tables",
    title: "Attachments",
    text: `<p>A field can hold files as well as values. Make the record first, then upload the file to one of its fields.</p>
<ul><li><code>upload(id, field, bytes, …)</code> stores a file of up to 3 MB. The field then lists its id, filename, size and type.</li>
<li class="py"><code>lemmas_db.attachment(file)</code> gives you the file's bytes. The function sends them back with their type, so the browser shows a picture.</li>
<li class="js"><code>env.DB.attachment(file)</code> gives you the file as a <code>Response</code>, ready to return, so the browser shows a picture.</li></ul>
<p>The file here is a small picture, written out in the code as SVG.</p>`,
    fns: [{
      name: "files",
      db: true,
      py: `import lemmas_db
from wasi_http import Response

docs = lemmas_db.table("Docs")

LOGO = b"""<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
  <circle cx="60" cy="60" r="50" fill="#7a5cff"/>
</svg>"""


def handle(request):
    if request.path == "/add":
        doc = docs.create({"Name": "logo"})
        return docs.upload(doc["id"], "File", LOGO, "logo.svg", "image/svg+xml"), 201

    doc = docs.where("Name", "=", "logo").first()
    if doc is None:
        return {"error": "no logo yet"}, 404

    file = doc["fields"]["File"][0]
    return Response(lemmas_db.attachment(file), 200, [("content-type", file["type"])])
`,
      js: `const LOGO = \`<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
  <circle cx="60" cy="60" r="50" fill="#7a5cff"/>
</svg>\`;

export default {
  async fetch(request, env) {
    const docs = env.TABLES.Docs;

    if (new URL(request.url).pathname === "/add") {
      const doc = await docs.create({ Name: "logo" });
      const saved = await docs.upload(doc.id, "File", LOGO, {
        filename: "logo.svg",
        contentType: "image/svg+xml",
      });
      return Response.json(saved, { status: 201 });
    }

    const doc = await docs.where("Name", "=", "logo").first();
    if (!doc) {
      return Response.json({ error: "no logo yet" }, { status: 404 });
    }

    const file = doc.fields.File[0];
    return env.DB.attachment(file);
  },
};
`,
    }],
    tries: [
      { say: "Ask for the logo before there is one: 404", url: "http://files.lab.test/" },
      { say: "Add the logo", method: "POST", url: "http://files.lab.test/add", body: "" },
      { say: "See the logo", url: "http://files.lab.test/" },
    ],
  },
  {
    id: "totals",
    part: "tables",
    title: "Totals",
    text: `<p>How many teas were sold? You could read every order and add them up, but that gets slow as orders pile up. A <b>rollup</b> keeps the answer ready instead: the database updates it with each order.</p>
<p>The definition says:</p>
<ul><li><code>from</code>: the table to add up.</li>
<li><code>by</code>: the fields to group by. Here there is one total for each item.</li>
<li><code>sum</code>: the fields to add up. There are also <code>average</code>, <code>min</code>, <code>max</code> and <code>distinct</code>.</li></ul>
<p><code>totals()</code> reads the result. Each group also has a <code>count</code> of its records.</p>`,
    fns: [{
      name: "sales",
      db: true,
      py: `import lemmas_db

orders = lemmas_db.table("Orders")
sales = lemmas_db.rollup("Sales")

ORDERS = {
    "/tea": {"Item": "tea", "Qty": 2},
    "/cake": {"Item": "cake", "Qty": 1},
}


def handle(request):
    sales.define({"from": "Orders", "by": ["Item"], "sum": ["Qty"]})

    if request.path in ORDERS:
        return orders.create(ORDERS[request.path]), 201

    return sales.totals()
`,
      js: `const ORDERS = {
  "/tea": { Item: "tea", Qty: 2 },
  "/cake": { Item: "cake", Qty: 1 },
};

export default {
  async fetch(request, env) {
    const orders = env.TABLES.Orders;
    const sales = env.DB.rollup("Sales");
    const path = new URL(request.url).pathname;
    await sales.define({ from: "Orders", by: ["Item"], sum: ["Qty"] });

    if (path in ORDERS) {
      const order = await orders.create(ORDERS[path]);
      return Response.json(order, { status: 201 });
    }

    return Response.json(await sales.totals());
  },
};
`,
    }],
    tries: [
      { say: "Sell two teas", method: "POST", url: "http://sales.lab.test/tea", body: "" },
      { say: "Sell a cake", method: "POST", url: "http://sales.lab.test/cake", body: "" },
      { say: "Sell two more teas", method: "POST", url: "http://sales.lab.test/tea", body: "" },
      { say: "The totals: four teas, one cake", url: "http://sales.lab.test/" },
    ],
  },
  {
    id: "automations",
    part: "tables",
    title: "Automations",
    text: `<p>An <b>automation</b> runs a function for you when something happens in the database. Here, each new user gets a welcome email, written to a second table.</p>
<ul><li>The definition says what to wait for and what to run: when a record is <code>created</code> in <code>Users</code>, run the function <code>signup</code>.</li>
<li class="py">The function's <code>automation(event)</code> is what runs. The new user is <code>event["record"]</code>.</li>
<li class="js">The function's <code>automation(event, env)</code> is what runs. The new user is <code>event.record</code>.</li>
<li>If it fails, Lab tries again later. So it can run more than once for one user.</li></ul>
<p>An automation can also wait for a record to be <code>updated</code> or <code>deleted</code>, or run on a timer: <span class="py"><code>{"every": "15m", "function": "signup"}</code></span><span class="js"><code>{ every: "15m", function: "signup" }</code></span>.</p>
<p>The Log shows each automation under the request that set it off.</p>`,
    fns: [{
      name: "signup",
      db: true,
      py: `import lemmas_db

users = lemmas_db.table("Users")
emails = lemmas_db.table("Emails")

USERS = {"/ada": {"Name": "Ada"}, "/grace": {"Name": "Grace"}}


def handle(request):
    lemmas_db.automations().set("welcome", {
        "table": "Users",
        "on": "created",
        "function": "signup",
    })

    if request.path in USERS:
        return users.create(USERS[request.path]), 201

    return [email["fields"] for email in emails.all()]


# Runs after each new user is stored.
def automation(event):
    name = event["record"]["fields"]["Name"]
    emails.create({"To": name, "Text": f"Welcome, {name}!"})
`,
      js: `const USERS = { "/ada": { Name: "Ada" }, "/grace": { Name: "Grace" } };

export default {
  async fetch(request, env) {
    const path = new URL(request.url).pathname;
    await env.AUTOMATIONS.set("welcome", {
      table: "Users",
      on: "created",
      function: "signup",
    });

    if (path in USERS) {
      const user = await env.TABLES.Users.create(USERS[path]);
      return Response.json(user, { status: 201 });
    }

    const emails = await env.TABLES.Emails.select().all();
    return Response.json(emails.map((email) => email.fields));
  },

  // Runs after each new user is stored.
  async automation(event, env) {
    const name = event.record.fields.Name;
    await env.TABLES.Emails.create({ To: name, Text: "Welcome, " + name + "!" });
  },
};
`,
    }],
    tries: [
      { say: "Ada signs up", method: "POST", url: "http://signup.lab.test/ada", body: "" },
      { say: "Grace signs up", method: "POST", url: "http://signup.lab.test/grace", body: "" },
      { say: "Read the welcome emails", url: "http://signup.lab.test/" },
    ],
  },
  {
    id: "singletons",
    part: "singletons",
    title: "Counters and sequences",
    text: `<p>A <b>singleton</b> is one small thing with a name that every request shares, such as a visit counter. Requests take turns with it, one at a time, so it never loses count.</p>
<ul><li class="py"><code>lemmas_db.counter("visits").add()</code> adds one and gives back the new count.</li>
<li class="py"><code>lemmas_db.sequence("orders").next()</code> gives 1, then 2, then 3. It never gives the same number twice, so it suits order numbers.</li>
<li class="js"><code>env.SINGLETONS.counter("visits").add()</code> adds one and gives back the new count.</li>
<li class="js"><code>env.SINGLETONS.sequence("orders").next()</code> gives 1, then 2, then 3. It never gives the same number twice, so it suits order numbers.</li></ul>
<p>Singletons are kept in the function's database, so the function needs <code>db</code> on its tenant line. The Databases tab, beside the Log, shows them.</p>`,
    fns: [{
      name: "shop",
      db: true,
      py: `import lemmas_db


def handle(request):
    if request.path == "/order":
        number = lemmas_db.sequence("orders").next()
        return {"order_number": number}, 201

    visits = lemmas_db.counter("visits").add()
    return {"visits": visits}
`,
      js: `export default {
  async fetch(request, env) {
    if (new URL(request.url).pathname === "/order") {
      const number = await env.SINGLETONS.sequence("orders").next();
      return Response.json({ order_number: number }, { status: 201 });
    }

    const visits = await env.SINGLETONS.counter("visits").add();
    return Response.json({ visits });
  },
};
`,
    }],
    tries: [
      { say: "Visit the shop", url: "http://shop.lab.test/" },
      { say: "Visit again: the count goes up", url: "http://shop.lab.test/" },
      { say: "Place an order", method: "POST", url: "http://shop.lab.test/order", body: "" },
      { say: "Place another: the next number", method: "POST", url: "http://shop.lab.test/order", body: "" },
    ],
  },
  {
    id: "limits",
    part: "singletons",
    title: "Rate limits",
    text: `<p>A <b>limiter</b> stops one caller asking too often. Think of a jar of tokens: each search takes some out, and when there aren't enough left the caller has to wait.</p>
<ul><li><code>capacity</code> is how many tokens the jar holds. Here it is 600.</li>
<li class="py"><code>per_second</code> is how many tokens go back in each second. Here it is 1.</li>
<li class="js"><code>perSecond</code> is how many tokens go back in each second. Here it is 1.</li>
<li><code>take(200)</code> takes 200 tokens, the cost of one search here, and says whether there were enough: <code>allowed</code>.</li></ul>
<p>So a caller can search three times, and then once more every 200 seconds.</p>
<p>Each caller gets a limiter of their own, named after them, so one person's searches don't use up another's. A refused search answers 429, which means too many requests.</p>`,
    fns: [{
      name: "search",
      db: true,
      py: `import lemmas_db

LIMITERS = {"/ada": "search:ada", "/grace": "search:grace"}


def handle(request):
    if request.path not in LIMITERS:
        return {"error": "not found"}, 404

    name = LIMITERS[request.path]
    limiter = lemmas_db.limiter(name, capacity=600, per_second=1)

    if not limiter.take(200)["allowed"]:
        return {"error": "too many searches, try again soon"}, 429

    return {"results": ["Dune", "Piranesi"]}
`,
      js: `const LIMITERS = { "/ada": "search:ada", "/grace": "search:grace" };

export default {
  async fetch(request, env) {
    const path = new URL(request.url).pathname;
    if (!(path in LIMITERS)) {
      return Response.json({ error: "not found" }, { status: 404 });
    }

    const limiter = env.SINGLETONS.limiter(LIMITERS[path], {
      capacity: 600,
      perSecond: 1,
    });

    const { allowed } = await limiter.take(200);
    if (!allowed) {
      const error = "too many searches, try again soon";
      return Response.json({ error }, { status: 429 });
    }

    return Response.json({ results: ["Dune", "Piranesi"] });
  },
};
`,
    }],
    tries: [
      { say: "Ada searches", url: "http://search.lab.test/ada" },
      { say: "Ada searches again", url: "http://search.lab.test/ada" },
      { say: "And a third time", url: "http://search.lab.test/ada" },
      { say: "A fourth, too soon: 429", url: "http://search.lab.test/ada" },
      { say: "Grace searches: she has her own limit", url: "http://search.lab.test/grace" },
    ],
  },
  {
    id: "singletons2",
    part: "singletons",
    title: "Your own state",
    text: `<p>When a counter isn't enough, make a singleton of your own that holds any JSON. This one is a game with a score.</p>
<ul><li class="py"><code>lemmas_db.singleton("game", "g1")</code> is the game called <code>g1</code>.</li>
<li class="js"><code>env.SINGLETONS.get("game", "g1")</code> is the game called <code>g1</code>.</li>
<li><code>apply(change)</code> changes it. <code>$inc</code> adds to a number and <code>$set</code> sets a value.</li>
<li><code>when</code> is a condition: the change is made only if it is true. Here a goal counts only if the game isn't over (<code>$ne</code> means "not equal").</li></ul>
<p>The answer has the new <code>state</code>, and <code>applied</code> says whether the change was made.</p>`,
    fns: [{
      name: "game",
      db: true,
      py: `import lemmas_db

game = lemmas_db.singleton("game", "g1")


def handle(request):
    if request.path == "/finish":
        return game.apply({"$set": {"over": True}})

    result = game.apply({"$inc": {"score": 1}}, when={"over": {"$ne": True}})
    if not result["applied"]:
        return {"error": "the game is over", "state": result["state"]}, 409
    return result
`,
      js: `export default {
  async fetch(request, env) {
    const game = env.SINGLETONS.get("game", "g1");

    if (new URL(request.url).pathname === "/finish") {
      return Response.json(await game.apply({ $set: { over: true } }));
    }

    const result = await game.apply(
      { $inc: { score: 1 } },
      { when: { over: { $ne: true } } },
    );
    if (!result.applied) {
      const { state } = result;
      return Response.json({ error: "the game is over", state }, { status: 409 });
    }
    return Response.json(result);
  },
};
`,
    }],
    tries: [
      { say: "Score a goal", method: "POST", url: "http://game.lab.test/goal", body: "" },
      { say: "Score another", method: "POST", url: "http://game.lab.test/goal", body: "" },
      { say: "Finish the game", method: "POST", url: "http://game.lab.test/finish", body: "" },
      { say: "Score after the end: 409", method: "POST", url: "http://game.lab.test/goal", body: "" },
    ],
  },
  {
    id: "lobby",
    part: "singletons",
    title: "Rooms",
    text: `<p>A <b>room</b> is a shared set of names and values. It suits things like who is online.</p>
<ul><li class="py"><code>merge({"ada": "here"})</code> adds or changes a name, and leaves the others alone.</li>
<li class="py"><code>merge({"ada": None})</code> removes it.</li>
<li class="js"><code>merge({ ada: "here" })</code> adds or changes a name, and leaves the others alone.</li>
<li class="js"><code>merge({ ada: null })</code> removes it.</li>
<li><code>get()</code> reads the room. The names are under <code>state</code>.</li></ul>
<p>Many people can join and leave at once, and nobody's change overwrites another's.</p>`,
    fns: [{
      name: "lobby",
      db: true,
      py: `import lemmas_db

lobby = lemmas_db.room("lobby")


def handle(request):
    if request.path == "/ada/join":
        return lobby.merge({"ada": "here"})

    if request.path == "/grace/join":
        return lobby.merge({"grace": "here"})

    if request.path == "/ada/leave":
        return lobby.merge({"ada": None})

    return lobby.get()["state"]
`,
      js: `export default {
  async fetch(request, env) {
    const lobby = env.SINGLETONS.room("lobby");
    const path = new URL(request.url).pathname;

    if (path === "/ada/join") {
      return Response.json(await lobby.merge({ ada: "here" }));
    }

    if (path === "/grace/join") {
      return Response.json(await lobby.merge({ grace: "here" }));
    }

    if (path === "/ada/leave") {
      return Response.json(await lobby.merge({ ada: null }));
    }

    const { state } = await lobby.get();
    return Response.json(state);
  },
};
`,
    }],
    tries: [
      { say: "Ada joins", method: "POST", url: "http://lobby.lab.test/ada/join", body: "" },
      { say: "Grace joins", method: "POST", url: "http://lobby.lab.test/grace/join", body: "" },
      { say: "Ada leaves", method: "POST", url: "http://lobby.lab.test/ada/leave", body: "" },
      { say: "Who is in the lobby? Only Grace", url: "http://lobby.lab.test/" },
    ],
  },
  {
    id: "locks",
    part: "singletons",
    title: "Locks",
    text: `<p>Some jobs must not run twice at once, such as a nightly report. A <b>lock</b> lets one worker in and turns the others away.</p>
<ul><li><code>acquire</code> asks for the lock. <code>ok</code> says whether you got it, and <code>holder</code> says who has it.</li>
<li><code>release(holder)</code> gives it back when the job is done.</li>
<li class="py"><code>lease_ms</code> is how long the lock lasts if it is never given back. Here it is a minute, so a worker that crashes can't block the job for ever.</li>
<li class="js"><code>leaseMs</code> is how long the lock lasts if it is never given back. Here it is a minute, so a worker that crashes can't block the job for ever.</li></ul>`,
    fns: [{
      name: "report",
      db: true,
      py: `import lemmas_db

lock = lemmas_db.lock("nightly-report")

WORKERS = ["worker1", "worker2"]


def handle(request):
    worker, _, action = request.path.strip("/").partition("/")
    if worker not in WORKERS:
        return {"error": "not found"}, 404

    if action == "done":
        return lock.release(worker)

    result = lock.acquire(holder=worker, lease_ms=60_000)
    if not result["ok"]:
        return {"error": f'{result["holder"]} is running it'}, 409
    return result
`,
      js: `const WORKERS = ["worker1", "worker2"];

export default {
  async fetch(request, env) {
    const lock = env.SINGLETONS.lock("nightly-report");
    const [worker, action] = new URL(request.url).pathname.slice(1).split("/");
    if (!WORKERS.includes(worker)) {
      return Response.json({ error: "not found" }, { status: 404 });
    }

    if (action === "done") {
      return Response.json(await lock.release(worker));
    }

    const result = await lock.acquire({ holder: worker, leaseMs: 60_000 });
    if (!result.ok) {
      const error = result.holder + " is running it";
      return Response.json({ error }, { status: 409 });
    }
    return Response.json(result);
  },
};
`,
    }],
    tries: [
      { say: "Worker 1 starts the report", method: "POST", url: "http://report.lab.test/worker1/start", body: "" },
      { say: "Worker 2 tries too: 409", method: "POST", url: "http://report.lab.test/worker2/start", body: "" },
      { say: "Worker 1 is done", method: "POST", url: "http://report.lab.test/worker1/done", body: "" },
      { say: "Now worker 2 gets the lock", method: "POST", url: "http://report.lab.test/worker2/start", body: "" },
    ],
  },
];

// The course's parts, each a short course of its own on the page.
export const PARTS = [
  { id: "functions", title: "Functions" },
  { id: "tables", title: "Tables" },
  { id: "singletons", title: "Singletons" },
];
export const LESSONS = COURSE;

export const LANGS = {
  python: { title: "Python", file: "app.py", key: "py", mode: "python", program: "python", size: "25 MB" },
  javascript: { title: "JavaScript", file: "app.js", key: "js", mode: "javascript", program: "qjs", size: "1.5 MB" },
};
