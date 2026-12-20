"""Run a Python function for one request, as Lab's serve.py does for each
connection: load /app/app.py, call its `handle(request)` (sync or async),
and turn what it returns into a response (wasi_http.to_response).

The course's simulation gives the request on stdin (JSON) and takes the
response from the device /dev/lab/respond. A handler's exception is a 500,
with the traceback in the log, as on Lab.
"""

import base64
import json
import sys
import traceback

sys.path[:0] = ["/app", "/lab"]
sys.dont_write_bytecode = True

import wasi_http  # noqa: E402
from wasi_http import Request, Response, to_response  # noqa: E402


def drive(coro):
    """Run an async handler to its end: the course has no event loop to
    wait on, as everything a handler awaits answers at once."""
    try:
        while True:
            coro.send(None)
    except StopIteration as e:
        return e.value


def respond(resp):
    body = resp.body if isinstance(resp.body, bytes) else bytes(resp.body)
    with open("/dev/lab/respond", "w") as f:
        json.dump({"status": resp.status_code, "headers": resp.headers.items(), "body": base64.b64encode(body).decode()}, f)


def load_app():
    import importlib.util

    spec = importlib.util.spec_from_file_location("app", "/app/app.py")
    app = importlib.util.module_from_spec(spec)
    sys.modules["app"] = app
    spec.loader.exec_module(app)
    return app


def rpc(r):
    """A durable object's method (a PROTOTYPE): the class named on the
    line, made with the object's state, and the method called; its result
    goes back to the caller as JSON."""
    import lab_do

    cls, method = r["cls"], r["method"]
    try:
        C = getattr(load_app(), cls, None)
        if not isinstance(C, type):
            raise TypeError(f"app.py has no class {cls} (do=...:{cls} on the line)")
        obj = C(lab_do.State(r["name"], r["db"]))
        f = getattr(obj, method, None)
        if method.startswith("_") or not callable(f):
            raise TypeError(f"{cls} has no method {method}")
        v = f(*r["args"])
        if hasattr(v, "send") and hasattr(v, "throw"):
            v = drive(v)
        out, status = {"result": json.loads(json.dumps(v))}, 200
    except Exception as e:
        traceback.print_exc()
        out, status = {"error": f"{type(e).__name__}: {e}", "code": getattr(e, "code", None) or "LAB_DO_FAILED"}, 500
    respond(Response(out, status))


def main():
    r = json.load(sys.stdin)
    if "rpc" in r:
        return rpc(r["rpc"])
    req = Request(r["method"], r["path"], r["headers"], base64.b64decode(r["body"]))
    try:
        app = load_app()
        handle = getattr(app, "handle", None)
        if handle is None:
            raise RuntimeError("app.py defines no handle(request)")
        result = handle(req)
        if hasattr(result, "send") and hasattr(result, "throw"):
            result = drive(result)
        resp = to_response(result)
        if not isinstance(resp, Response):
            raise TypeError("a WebSocket is not part of the course's simulation")
    except Exception:
        traceback.print_exc()
        resp = Response("Internal Server Error\n", 500)
    respond(resp)


main()
