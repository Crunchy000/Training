"""Durable objects on documents: a PROTOTYPE of what Lab is building, for
the functions course (its names may change).

A namespace (`do=COUNTER:Counter` on the function's tenant line) holds
objects by name. Each method call on an object runs its class (`Counter`,
in the same app.py) with the object's state, one call at a time for each
object, so an object's state never sees two writers:

    import lab_do

    class Counter(lab_do.DurableObject):
        def increment(self, by=1):
            return self.state.update({"$inc": {"n": by}})["n"]

    COUNTER = lab_do.namespace("COUNTER")

    def handle(request):
        return {"n": COUNTER.get("page:home").increment()}

The state is one JSON document, keyed by the object's name, in the
namespace's database: `state.get()` (a dict, or None), `state.put(doc)`,
`state.update({"$set": ..., "$inc": ...})` (the document after it), and
`state.delete()`. Arguments and results travel as JSON.
"""

import json as _json

import lab_db as _db

__all__ = ["DurableObject", "State", "ObjectError", "namespace"]


class ObjectError(Exception):
    """A call the platform refused, or a method that raised: `code` says
    which (LAB_DO, LAB_DO_BUSY, LAB_DO_FAILED)."""

    def __init__(self, message, code):
        super().__init__(message)
        self.code = code


class State:
    """An object's state: one document in its namespace's database."""

    def __init__(self, name, db):
        self.id = name
        self._c = _db.database(db).collection("objects")

    def get(self):
        d = self._c.find_one({"_id": self.id})
        if d is not None:
            d.pop("_id", None)
        return d

    def put(self, doc):
        self._c.replace_one({"_id": self.id}, doc, upsert=True)

    def update(self, update):
        self._c.update_one({"_id": self.id}, update, upsert=True)
        return self.get()

    def delete(self):
        return self._c.delete_one({"_id": self.id}).deleted_count == 1


class DurableObject:
    """A base for an object's class: `self.state` is its State."""

    def __init__(self, state):
        self.state = state


class _Stub:
    def __init__(self, ns, name):
        self._ns, self.name = ns, name

    def __getattr__(self, method):
        if method.startswith("_"):
            raise AttributeError(method)

        def call(*args):
            body = _json.dumps({"ns": self._ns, "name": self.name, "method": method, "args": list(args)})
            with open("/dev/lab/do", "w") as f:
                f.write(body)
            with open("/dev/lab/do") as f:
                r = _json.load(f)
            if "error" in r:
                raise ObjectError(r["error"], r.get("code"))
            return r["result"]

        return call

    def __repr__(self):
        return f"<{self._ns} object {self.name!r}>"


class _Namespace:
    def __init__(self, ns):
        self.ns = ns

    def get(self, name):
        """The object called `name` (a stub: its methods are calls)."""
        if not isinstance(name, str) or not name:
            raise TypeError(f"{self.ns}.get takes the object's name, a non-empty str")
        return _Stub(self.ns, name)


def namespace(ns):
    """The namespace `ns` (one `do=NS:CLASS` on the line names)."""
    return _Namespace(ns)
