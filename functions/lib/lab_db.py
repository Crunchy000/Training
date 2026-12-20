# Lab's lab_db.py (core/guest/linux/python/cap/lib), for the functions
# course: only its transport (_open) is the simulation's.
"""The function's own SQL database (SQLSHARD.md; CAPABI.md, "Databases").

Each call is one batch on a link to the machine's db task (`db_open`, call
89), which runs it on this function's database (SQLite, on the node that
holds its lease, from any node) and answers once its commit is stored in the
database's log in object storage. No transaction is held open between
calls: a batch is all or nothing. The function's line must say `db`;
each request it serves may make 32 calls. In the shape of a D1 binding:

    import lab_db as db

    def handle(request):
        db.prepare("CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v)").run()
        r = db.prepare("INSERT INTO kv VALUES (?, ?)").bind("a", "apple").run()
        r.meta["changes"], r.meta["last_row_id"]
        db.prepare("SELECT * FROM kv WHERE k = ?").bind("a").first()   # a dict, or None
        db.prepare("SELECT v FROM kv WHERE k = ?").bind("a").first("v")
        db.prepare("SELECT * FROM kv").all().results                   # a list of dicts
        db.prepare("SELECT k, v FROM kv").raw(column_names=True)       # lists
        ins = db.prepare("INSERT INTO kv VALUES (?, ?)")
        db.batch([ins.bind("b", 1), ins.bind("c", 2)])                 # one transaction

A line with `db=NAME,...` has its tenant's databases by name, shared by
the tenant's functions that name them: `db.database("users")` has the same
calls (the module's own are the function's first database). `exec(sql)`
runs SQL text of several statements, with no parameters, as one
transaction (a migration's file) and gives `{"count": N, "duration": MS}`:

    users = db.database("users")
    users.exec("CREATE TABLE IF NOT EXISTS u (id INTEGER PRIMARY KEY); CREATE INDEX IF NOT EXISTS ...")
    users.prepare("SELECT * FROM u").all()

Collections of JSON documents, with no schema, in the shape of pymongo's
(`Collection`, below; SQLSHARD.md, "Documents"), in the same databases:

    people = db.collection("people")            # or db.database("users")["people"]
    people.insert_one({"name": "ada", "age": 36})
    people.find({"age": {"$gt": 30}}, sort=[("age", -1)])

A value is None, an int, a float, a str, or bytes (a blob); True and False
are 1 and 0. A call that fails raises `DbError`: `.kind` is "sql" (the
batch's own error; nothing of it kept), "retry" (certainly not applied:
no node could serve the database just now; tried twice more
here first, then raised, with `.retryable` true) or "unknown" (the store
did not confirm the commit: it may or may not have been applied). From
the db task, `.code` names the error, stably, to match on
("SQLITE_CONSTRAINT_UNIQUE", "LAB_TOO_LONG", ...; db/src/fail.rs),
`.statement` is the batch's statement it failed on (from 1, or None) and
`.hint` what to do about it, which the message ends with too:

    try:
        db.prepare("INSERT INTO users (email) VALUES (?)").bind(email).run()
    except db.DbError as e:
        if e.code == "SQLITE_CONSTRAINT_UNIQUE":
            ...  # that email is taken
"""

import base64 as _b64
import json as _json
import time as _time

import wasi_http as _http

__all__ = ["DbError", "Result", "Statement", "Database", "Collection", "prepare", "batch", "exec", "database", "collection"]

_EAGAIN, _EBUSY, _EDQUOT, _ENOTCAPABLE = 6, 10, 19, 76


class DbError(Exception):
    """A batch the db task refused, or could not confirm: `kind` says
    which ("sql", "retry", "unknown")."""

    def __init__(self, message, kind, code=None, statement=None, hint=None):
        super().__init__(f"{message}. Hint: {hint}" if hint else message)
        self.kind = kind
        self.retryable = kind == "retry"
        self.code = code
        self.statement = statement
        self.hint = hint


class Result:
    """A statement's rows (`results`, a dict for each), and `meta`:
    changes, last_row_id, changed_db, duration (ms), rows_read,
    rows_written."""

    def __init__(self, x, ms):
        cols = x["columns"]
        self.results = [dict(zip(cols, map(_value, row))) for row in x["rows"]]
        self.success = True
        self.meta = {
            "changes": x["changes"],
            "last_row_id": x["last_row_id"],
            "changed_db": x["changes"] > 0,
            "duration": ms,
            "rows_read": len(x["rows"]),
            "rows_written": x["changes"],
        }

    def __repr__(self):
        return f"Result({len(self.results)} rows, {self.meta['changes']} changes)"


def _param(v):
    if v is None or isinstance(v, (str, float)):
        return v
    if isinstance(v, bool):
        return int(v)
    if isinstance(v, int):
        if not -(1 << 63) <= v < (1 << 63):
            raise ValueError("db: an int parameter beyond 64 bits")
        return v
    if isinstance(v, (bytes, bytearray, memoryview)):
        return {"blob": _b64.b64encode(bytes(v)).decode("ascii")}
    raise TypeError(f"db: a parameter is None, an int, a float, a str, a bool or bytes, not {type(v).__name__}")


def _value(v):
    if isinstance(v, dict) and isinstance(v.get("blob"), str):
        return _b64.b64decode(v["blob"])
    return v


def _open():
    pass


_open.device = "/dev/lab/db"  # the simulation's device for the db task


def _run(stmts, db=None, timeout=60):
    req = {"batch": [s.docs if getattr(s, "docs", None) else {"sql": s.sql, "exec": True} if s.exec else {"sql": s.sql, "params": s.params} for s in stmts]}
    if db is not None:
        req["db"] = db
    body = _json.dumps(req, separators=(",", ":")).encode("utf-8")
    wire = f"POST / HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: {len(body)}\r\n\r\n".encode("ascii") + body
    tries = 0
    while True:
        t0 = _time.monotonic()
        _, _, answer = _http._down(_http._exchange(wire, timeout, opener=_open))
        ms = int((_time.monotonic() - t0) * 1000)
        try:
            j = _json.loads(answer)
        except ValueError:
            raise DbError("db: an answer that is not JSON", "unknown") from None
        if "results" in j:
            return [(x, ms) for x in j["results"]]
        if j.get("kind") == "retry" and tries < 2:
            tries += 1
            _time.sleep(0.25)
            continue
        raise DbError(f"db: {j.get('error')}", j.get("kind", "unknown"), j.get("code"), j.get("statement"), j.get("hint"))


class Statement:
    """A statement and its parameters (`bind` gives a new one)."""

    exec = False

    def __init__(self, sql, params=(), db=None):
        if not isinstance(sql, str) or not sql:
            raise TypeError("db: prepare takes the statement's SQL, a non-empty str")
        self.sql = sql
        self.params = [*params]
        self.db = db

    def bind(self, *values):
        return Statement(self.sql, [_param(v) for v in values], self.db)

    def all(self):
        return Result(*_run([self], self.db)[0])

    def run(self):
        return self.all()

    def first(self, column=None):
        x, _ = _run([self], self.db)[0]
        if not x["rows"]:
            return None
        row = dict(zip(x["columns"], map(_value, x["rows"][0])))
        if column is None:
            return row
        if column not in row:
            raise DbError(f"db: no column {column}", "sql", "LAB_NO_COLUMN", None, f"the statement's columns are {', '.join(x['columns']) or 'none'}")
        return row[column]

    def raw(self, column_names=False):
        x, _ = _run([self], self.db)[0]
        rows = [[*map(_value, r)] for r in x["rows"]]
        return [x["columns"], *rows] if column_names else rows

    def __repr__(self):
        return f"Statement({self.sql!r}, {self.params!r})"


class _Exec:
    exec = True

    def __init__(self, sql):
        self.sql = sql


class Database:
    """One of the function's databases (`database(name)`; `None`: its
    first): `prepare`, `batch` and `exec`, as the module's own."""

    def __init__(self, name=None):
        if name is not None and not (isinstance(name, str) and 0 < len(name) <= 64 and all(c in "abcdefghijklmnopqrstuvwxyz0123456789-" for c in name)):
            raise TypeError("db: a database's name is 1 to 64 of a-z, 0-9 and -")
        self.name = name

    def prepare(self, sql):
        """A statement to `bind`, then `all`, `run`, `first` or `raw`."""
        return Statement(sql, (), self.name)

    def batch(self, statements):
        """Run `statements` (from `prepare`) as one transaction: a Result
        for each, or DbError and none of them kept."""
        statements = [*statements]
        if not statements or not all(isinstance(s, Statement) for s in statements):
            raise TypeError("db: batch takes a non-empty list of statements (prepare)")
        if any(s.db != self.name for s in statements):
            raise TypeError("db: a batch's statements are all prepared on the database it runs on")
        return [Result(x, ms) for x, ms in _run(statements, self.name)]

    def exec(self, sql):
        """SQL text of one or more statements, no parameters, run as one
        transaction: {"count": statements run, "duration": ms}."""
        if not isinstance(sql, str) or not sql.strip():
            raise TypeError("db: exec takes SQL text, a non-empty str")
        x, ms = _run([_Exec(sql)], self.name)[0]
        return {"count": x.get("count"), "duration": ms}

    def database(self, name):
        return database(name)

    def collection(self, name):
        """A collection of JSON documents in this database (`Collection`)."""
        return Collection(name, self.name)

    def __getitem__(self, name):
        return self.collection(name)

    def docs_sql(self, sql, *params):
        """SQL over this database's collections (a PROTOTYPE, in the course
        only: the name may change): a read-only SELECT on one collection,
        its columns field paths. A list of dicts, one for each row; for
        `SELECT *`, the documents."""
        if not isinstance(sql, str) or not sql.strip():
            raise TypeError("db: docs_sql takes a SELECT, a non-empty str")
        x, _ = _run([_Entry({"docs_sql": sql, "params": [_param(v) for v in params]})], self.name)[0]
        rows = [dict(zip(x["columns"], map(_value, r))) for r in x["rows"]]
        return [r["*"] if list(r) == ["*"] else r for r in rows]

    @property
    def durable(self):
        """This database's durable objects (`Durable`)."""
        return Durable(self.name)

    def __repr__(self):
        return f"Database({self.name!r})"


# ---- Collections of JSON documents (SQLSHARD.md, "Documents"), in the
# shape of pymongo's: `db.collection("users")` (the function's first
# database), or `db.database("shop")["orders"]`. A collection is a table of
# the database (_id, doc), made on its first write; each call is one
# database call, run in the db task as SQL, all or nothing.
#
#     users = db.collection("users")
#     uid = users.insert_one({"name": "ada", "age": 36}).inserted_id
#     users.find({"age": {"$gt": 30}}, sort=[("age", -1)], limit=10)   # a list of dicts
#     users.find_one({"_id": uid})
#     users.update_one({"name": "ada"}, {"$inc": {"visits": 1}}, upsert=True)
#     users.create_index("age")


class _Entry:
    exec = False

    def __init__(self, docs):
        self.docs = docs


class InsertOneResult:
    acknowledged = True

    def __init__(self, inserted_id):
        self.inserted_id = inserted_id

    def __repr__(self):
        return f"InsertOneResult({self.inserted_id!r})"


class InsertManyResult:
    acknowledged = True

    def __init__(self, inserted_ids):
        self.inserted_ids = inserted_ids

    def __repr__(self):
        return f"InsertManyResult({self.inserted_ids!r})"


class UpdateResult:
    acknowledged = True

    def __init__(self, matched_count, modified_count, upserted_id):
        self.matched_count = matched_count
        self.modified_count = modified_count
        self.upserted_id = upserted_id

    def __repr__(self):
        return f"UpdateResult(matched={self.matched_count}, modified={self.modified_count}, upserted_id={self.upserted_id!r})"


class DeleteResult:
    acknowledged = True

    def __init__(self, deleted_count):
        self.deleted_count = deleted_count

    def __repr__(self):
        return f"DeleteResult({self.deleted_count})"


def _keys(k, what):
    """"age", [("age", -1), ("name", 1)], or {"age": -1} (in its order)."""
    if isinstance(k, str):
        return [[k, 1]]
    if isinstance(k, dict):
        k = list(k.items())
    if isinstance(k, (list, tuple)) and len(k) == 2 and isinstance(k[0], str) and k[1] in (1, -1):
        k = [k]
    try:
        return [[f if isinstance(f, str) else None, d] for f, d in k]
    except (TypeError, ValueError):
        raise TypeError(f"db: {what} is a field, or a list of (field, 1 or -1)") from None


def _filter(f):
    if f is None:
        return {}
    if not isinstance(f, dict):
        raise TypeError("db: a filter is a dict: {} for every document, {'age': 36}, {'age': {'$gt': 30}}")
    return f


def _text(d, what):
    if not isinstance(d, dict):
        raise TypeError(f"db: {what} is a dict")
    try:
        return _json.dumps(d, separators=(",", ":"), allow_nan=False)
    except (TypeError, ValueError) as e:
        raise TypeError(f"db: {what} holds what JSON cannot ({e}): dicts, lists, str, int, float, bool and None") from None


def _doc(row):
    d = {"_id": row[0]}
    d.update(_json.loads(row[1]))
    return d


class Collection:
    """A collection of JSON documents: `insert_one`, `insert_many`, `find`,
    `find_one`, `count_documents`, `update_one`, `update_many`,
    `replace_one`, `delete_one`, `delete_many`, `create_index`,
    `drop_index`, `drop`."""

    def __init__(self, name, db=None):
        if not (isinstance(name, str) and 0 < len(name) <= 64 and (name[0].isascii() and (name[0].isalpha() or name[0] == "_")) and all(c.isascii() and (c.isalnum() or c == "_") for c in name)):
            raise TypeError("db: a collection's name is a letter or _, then letters, digits and _ (at most 64)")
        self.name = name
        self.db = db

    def _call(self, e):
        e = {"docs": self.name, **e}
        return _run([_Entry(e)], self.db)[0][0]

    def insert_one(self, doc):
        x = self._call({"insert": f"[{_text(doc, 'a document')}]"})
        return InsertOneResult(x["rows"][0][0])

    def insert_many(self, docs):
        docs = [*docs]
        if not docs:
            raise TypeError("db: insert_many takes a non-empty list of documents")
        x = self._call({"insert": "[" + ",".join(_text(d, "a document") for d in docs) + "]"})
        return InsertManyResult([r[0] for r in x["rows"]])

    def find(self, filter=None, sort=None, skip=0, limit=0):
        """The documents that match, a list of dicts (each with its _id)."""
        e = {"find": _filter(filter)}
        if sort is not None:
            e["sort"] = _keys(sort, "sort")
        if skip:
            e["skip"] = skip
        if limit:
            e["limit"] = limit
        return [_doc(r) for r in self._call(e)["rows"]]

    def find_one(self, filter=None, sort=None):
        r = self.find(filter, sort=sort, limit=1)
        return r[0] if r else None

    def count_documents(self, filter=None):
        return self._call({"count": _filter(filter)})["rows"][0][0]

    def _update(self, filter, update, upsert, many):
        if not isinstance(update, dict):
            raise TypeError("db: an update is a dict of operators: {'$set': {...}}")
        m, n, uid = self._call({"update": _filter(filter), "with": update, "many": many, "upsert": bool(upsert)})["rows"][0]
        return UpdateResult(m, n, uid)

    def update_one(self, filter, update, upsert=False):
        return self._update(filter, update, upsert, False)

    def update_many(self, filter, update, upsert=False):
        return self._update(filter, update, upsert, True)

    def replace_one(self, filter, doc, upsert=False):
        m, n, uid = self._call({"replace": _filter(filter), "with": _text(doc, "a document"), "upsert": bool(upsert)})["rows"][0]
        return UpdateResult(m, n, uid)

    def delete_one(self, filter):
        return DeleteResult(self._call({"delete": _filter(filter), "many": False})["rows"][0][0])

    def delete_many(self, filter):
        return DeleteResult(self._call({"delete": _filter(filter), "many": True})["rows"][0][0])

    def create_index(self, keys, unique=False):
        """The index's name, as MongoDB makes it ("age_1")."""
        return self._call({"index": _keys(keys, "an index"), "unique": bool(unique)})["rows"][0][0]

    def drop_index(self, name):
        return self._call({"drop_index": name})["rows"][0][0] == 1

    def drop(self):
        return self._call({"drop": True})["rows"][0][0] == 1

    def __repr__(self):
        return f"Collection({self.name!r}, {self.db!r})"


_dbs = {}


def database(name=None):
    """The function's database `name` (one its line's `db=` names, or its
    own name for its own database); `None`: its first."""
    if name not in _dbs:
        _dbs[name] = Database(name)
    return _dbs[name]


def prepare(sql):
    """A statement to `bind`, then `all`, `run`, `first` or `raw`."""
    return database().prepare(sql)


def collection(name):
    """A collection of JSON documents in the function's first database."""
    return database().collection(name)


def docs_sql(sql, *params):
    """SQL over the first database's collections (Database.docs_sql)."""
    return database().docs_sql(sql, *params)


def batch(statements):
    """Run `statements` (from `prepare`) as one transaction: a Result for
    each, or DbError and none of them kept."""
    return database().batch(statements)


def exec(sql):
    """SQL text of one or more statements, run as one transaction."""
    return database().exec(sql)


# ---- Durable objects, in the shape of Lab's (Lab PR 396, a PREVIEW: its
# bindings aren't wired yet). `lab_db.durable` is the function's first
# database's, `lab_db.database("shop").durable` another's. Each call is one
# database call; calls for one object's name run one at a time, in order.
#
#     lab_db.durable.counter("hits").add(1)           .get()
#     lab_db.durable.sequence("orders").next()
#     lab_db.durable.limiter("ip:1.2.3.4", capacity=5, per_second=1).take(1)   # {"allowed", "remaining"}
#     lab_db.durable.lock("job").acquire(holder="w1", lease_ms=30000)        # {"ok", "holder", "until"}; .release("w1")
#     lab_db.durable.room("lobby").merge({"alice": "here"})                 # None removes a key; .get()
#     lab_db.durable.object("game", "g1").apply({"$inc": {"score": 3}}, when={"score": {"$lt": 10}})   # {"applied", "state"}
#     .set_alarm(unix_ms or None) on any; answer="durable" (default) or "memory".


class _Handle:
    def __init__(self, db, kind, name, opts):
        if not isinstance(name, str) or not name:
            raise TypeError("durable: an object's name is a non-empty str")
        self._db, self._kind, self.name, self._opts = db, kind, name, opts

    def _call(self, op, *args):
        e = {"durable": self._kind, "name": self.name, "op": op, "args": list(args), "opts": self._opts}
        x, _ = _run([_Entry(e)], self._db)[0]
        return x["rows"][0][0]

    def get(self):
        return self._call("get")

    def set_alarm(self, at):
        return self._call("setAlarm", at)

    def __repr__(self):
        return f"<durable {self._kind} {self.name!r}>"


class Counter(_Handle):
    def add(self, by=1):
        return self._call("add", by)


class Sequence(_Handle):
    def next(self):
        return self._call("next")


class Limiter(_Handle):
    def take(self, n=1):
        return self._call("take", n)


class Lock(_Handle):
    def acquire(self, holder, lease_ms):
        return self._call("acquire", {"holder": holder, "leaseMs": lease_ms})

    def release(self, holder):
        return self._call("release", holder)


class Room(_Handle):
    def merge(self, changes):
        return self._call("merge", changes)


class Object(_Handle):
    def apply(self, update, when=None):
        return self._call("apply", update, {} if when is None else {"when": when})


class Durable:
    """A database's durable objects: counter, sequence, limiter, lock,
    room and object."""

    def __init__(self, db=None):
        self.db = db

    @staticmethod
    def _o(answer, **more):
        o = {k: v for k, v in more.items() if v is not None}
        if answer is not None:
            o["answer"] = answer
        return o

    def counter(self, name, answer=None):
        return Counter(self.db, "counter", name, self._o(answer))

    def sequence(self, name, answer=None):
        return Sequence(self.db, "sequence", name, self._o(answer))

    def limiter(self, name, capacity, per_second, answer=None):
        return Limiter(self.db, "limiter", name, self._o(answer, capacity=capacity, perSecond=per_second))

    def lock(self, name, answer=None):
        return Lock(self.db, "lock", name, self._o(answer))

    def room(self, name, answer=None):
        return Room(self.db, "room", name, self._o(answer))

    def object(self, kind, name, answer=None):
        return Object(self.db, "object", name, self._o(answer, kind=kind))


durable = Durable()
