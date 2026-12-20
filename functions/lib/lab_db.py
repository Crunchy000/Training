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

    def table(self, name):
        """A table of records in this database (`Table`)."""
        return Table(name, self.name)

    def transaction(self, calls):
        """Several tables' calls in one transaction, all or nothing (each
        {"table", "create" | "update" | "upsert" | "delete" | "find" |
        "select", ...}, DOCSTORE.md): their answers, in order."""
        return _transaction(calls, self.name)

    def singleton(self, kind, name):
        """A singleton of this database (`Singleton`)."""
        return Singleton(kind, name, self.name)

    def __repr__(self):
        return f"Database({self.name!r})"


# ---- Collections of JSON documents (SQLSHARD.md, "Documents"), in the
# shape of pymongo's: `db.collection("users")` (the function's first
# database), or `db.database("shop")["orders"]`. A collection is made on
# its first write; each call is one database call, kept by the db task's
# native document store (DOCSTORE.md), all or nothing.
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


# From Lab PR 402's lab_db.py (its transport the page's, as above).
# ---- Tables of records (DOCSTORE.md, "The API"), in the shape of
# Airtable's API: each call one REST request on the db link
# (/v0/BASE/TABLE...), run on the native store and answered once stored.
# A record is {"id", "createdTime", "fields"}; a field set to None is
# emptied.
#
#     tasks = db.table("Tasks")                 # or db.database("shop").table("Tasks")
#     r = tasks.create({"Name": "ship", "Points": 3})
#     tasks.update(r["id"], {"Points": 5})
#     tasks.find(r["id"])
#     tasks.all(filter={"Points": {">": 2}}, sort=[{"field": "Points", "direction": "desc"}])
#     for page in tasks.iterate(page_size=50): ...
#     tasks.upsert([{"fields": {"Name": "ship", "Points": 8}}], fields_to_merge_on=["Name"])
#     tasks.delete(r["id"])
#     db.transaction([{"table": "Tasks", "create": [...]}, {"table": "Log", "create": [...]}])

def _base(db):
    return "/v0/" + ("_" if db is None else _quote(db))


def _quote(s):
    from urllib.parse import quote
    return quote(s, safe="")


def _rest(method, path, body=None, timeout=60):
    b = b"" if body is None else _json.dumps(body, separators=(",", ":")).encode("utf-8")
    wire = f"{method} {path} HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: {len(b)}\r\n\r\n".encode("utf-8") + b
    tries = 0
    while True:
        status, _, answer = _http._down(_http._exchange(wire, timeout, opener=_open))
        try:
            j = _json.loads(answer)
        except ValueError:
            raise DbError(f"db: an answer that is not JSON ({status})", "unknown") from None
        if status == 200:
            return j
        if j.get("kind") == "retry" and tries < 2:
            tries += 1
            continue
        raise DbError(f"db: {j.get('error')}", j.get("kind", "unknown"), j.get("code"), j.get("statement"), j.get("hint"))


def _transaction(calls, db=None):
    if not isinstance(calls, list) or not calls:
        raise TypeError("db: transaction takes a non-empty list of calls")
    return _rest("POST", _base(db) + "/batch", {"calls": calls})["results"]


class Table:
    """A table of records: create, find, update, replace, upsert, delete,
    select (a page), iterate (every page) and all."""

    def __init__(self, name, db=None):
        if not isinstance(name, str) or not 0 < len(name.encode("utf-8")) <= 64 or "\0" in name:
            raise TypeError("db: a table's name is 1 to 64 bytes")
        self.name = name
        self.db = db
        self.path = f"{_base(db)}/{_quote(name)}"

    def create(self, x):
        """create(fields) -> the record; create([fields, ...]) -> records (10 at most)."""
        if isinstance(x, list):
            recs = [{"fields": r["fields"]} if isinstance(r, dict) and isinstance(r.get("fields"), dict) and len(r) == 1 else {"fields": r} for r in x]
            return _rest("POST", self.path, {"records": recs})["records"]
        if not isinstance(x, dict):
            raise TypeError("db: create takes a record's fields, or a list of them")
        return _rest("POST", self.path, {"fields": x})

    def find(self, record_id):
        return _rest("GET", f"{self.path}/{_quote(record_id)}")

    def _change(self, method, a, b):
        if isinstance(a, list):
            return _rest(method, self.path, {"records": a})["records"]
        if not isinstance(a, str) or not isinstance(b, dict):
            raise TypeError("db: update takes (id, fields) or [{id, fields}, ...]")
        return _rest(method, f"{self.path}/{_quote(a)}", {"fields": b})

    def update(self, a, b=None):
        """update(id, fields) -> the record; update([{"id", "fields"}, ...]) -> records."""
        return self._change("PATCH", a, b)

    def replace(self, a, b=None):
        return self._change("PUT", a, b)

    def upsert(self, records, fields_to_merge_on, replace=False):
        """-> {"records", "createdRecords", "updatedRecords"}"""
        return _rest("PUT" if replace else "PATCH", self.path, {"records": records, "performUpsert": {"fieldsToMergeOn": list(fields_to_merge_on)}})

    def delete(self, x):
        """delete(id) -> {"id", "deleted"}; delete([ids]) -> a list of them."""
        if isinstance(x, list):
            return _rest("DELETE", self.path + "?" + "&".join("records[]=" + _quote(i) for i in x))["records"]
        return _rest("DELETE", f"{self.path}/{_quote(x)}")

    def select(self, filter=None, sort=None, fields=None, max_records=None, page_size=None, offset=None):
        """One page: {"records": [...], "offset"} (no offset: the last)."""
        q = {}
        for k, v in (("filter", filter), ("sort", sort), ("fields", fields), ("maxRecords", max_records), ("pageSize", page_size), ("offset", offset)):
            if v is not None:
                q[k] = v
        return _rest("POST", self.path + "/listRecords", q)

    def iterate(self, **kw):
        """Each page's records, in turn."""
        off = None
        while True:
            p = self.select(offset=off, **kw)
            yield p["records"]
            off = p.get("offset")
            if off is None:
                return

    def all(self, **kw):
        return [r for page in self.iterate(**kw) for r in page]

    def __repr__(self):
        return f"Table({self.name!r}{'' if self.db is None else ', db=' + repr(self.db)})"


def table(name):
    """A table of records in the function's first database."""
    return Table(name)


def transaction(calls):
    """Tables' calls in one transaction, on the function's first database."""
    return _transaction(calls)


# ---- Singletons (like Cloudflare's Durable Objects; DOCSTORE.md): one piece
# of state per kind and name, in the function's database, whose calls run one
# at a time, in order, wherever they come from. Answered once stored, or with
# answer="memory" as soon as they have run (a crash can lose those).
#
#     db.counter("hits").add()                                 # 1, 2, 3, ...
#     db.sequence("orders").next()                             # never the same number twice
#     db.limiter(ip, capacity=10, per_second=1).take()         # {"allowed", "remaining"}
#     lk = db.lock("nightly")
#     if lk.acquire(holder=me, lease_ms=60000)["ok"]: ...; lk.release(me)
#     db.room("lobby").merge({user: "here"})
#     db.singleton("game", "g1").apply({"$inc": {"score": 3}}, when={"over": {"$ne": True}})

class Singleton:
    """A singleton: add, next, take, acquire, release, merge, apply,
    set_alarm and get, each run after every call on it before."""

    def __init__(self, kind, name, db=None, capacity=None, per_second=None):
        for w, v in (("kind", kind), ("name", name)):
            if not isinstance(v, str) or not 0 < len(v.encode("utf-8")) <= 255 or "\0" in v:
                raise TypeError(f"db: a singleton's {w} is 1 to 255 bytes")
        self.kind, self.name, self.db = kind, name, db
        self.path = f"/singleton/{'_' if db is None else _quote(db)}/{_quote(kind)}/{_quote(name)}"
        self._limit = {"capacity": capacity, "perSecond": per_second}

    def call(self, op, answer=None, **args):
        body = {"op": op, **args}
        if answer is not None:
            body["answer"] = answer
        return _rest("POST", self.path, body)

    def get(self):
        """{"state", "alarm"}, in turn with the other calls."""
        return _rest("GET", self.path)

    def add(self, n=1, answer=None):
        return self.call("add", answer, n=n)

    def next(self, answer=None):
        return self.call("next", answer)

    def take(self, cost=1, answer=None):
        return self.call("take", answer, cost=cost, **self._limit)

    def acquire(self, holder, lease_ms, answer=None):
        return self.call("acquire", answer, holder=holder, leaseMs=lease_ms)

    def release(self, holder, answer=None):
        return self.call("release", answer, holder=holder)

    def merge(self, patch, answer=None):
        return self.call("merge", answer, patch=patch)

    def apply(self, update, when=None, answer=None):
        """Update operators ($set, $inc, $push, ...) on the state, if it
        matches `when`: {"applied", "state"}."""
        return self.call("apply", answer, update=update, when=when)

    def set_alarm(self, at, answer=None):
        """at: unix ms, or None to clear it."""
        return self.call("setAlarm", answer, at=at)

    def __repr__(self):
        return f"Singleton({self.kind!r}, {self.name!r}{'' if self.db is None else ', db=' + repr(self.db)})"


def singleton(kind, name):
    return Singleton(kind, name)


def counter(name):
    return Singleton("counter", name)


def sequence(name):
    return Singleton("sequence", name)


def limiter(name, capacity, per_second):
    return Singleton("limiter", name, capacity=capacity, per_second=per_second)


def lock(name):
    return Singleton("lock", name)


def room(name):
    return Singleton("room", name)
