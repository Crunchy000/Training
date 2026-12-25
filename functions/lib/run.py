"""Run a Python function for one request, as Lab's serve.py does for each
connection: load /app/app.py, call its `handle(request)` or
`handle(request, env)` (sync or async; `env` as JS's: wasi_http.Env),
and turn what it returns into a response (wasi_http.to_response). An
automation's event (a POST with Lemmas-Event) goes to its
`automation(event)` or `automation(event, env)` if it has one, checked
first (lemmas_db.event_of), as serve.py does.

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


def automation(auto, req):
    """An automation's event to the app's automation(event[, env]): 204
    once it returns, 500 if it raises (the event is sent again later), 403
    for one that is not real (serve.py's own)."""
    import lemmas_db

    ev = lemmas_db.event_of(req)
    if ev is None:
        return Response("not an event of this function's databases\n", 403)
    try:
        n = auto.__code__.co_argcount
    except AttributeError:
        n = 1
    return auto(ev, wasi_http.env) if n >= 2 else auto(ev)


def main():
    r = json.load(sys.stdin)
    req = Request(r["method"], r["path"], r["headers"], base64.b64decode(r["body"]))
    try:
        app = load_app()
        handle = getattr(app, "handle", None)
        auto = getattr(app, "automation", None)
        if callable(auto) and req.method == "POST" and req.headers.get("lemmas-event"):
            result = automation(auto, req)
            if result is None:
                result = Response(b"", 204)
        elif handle is None and callable(auto):
            result = Response("this function takes only its automations' events\n", 404)
        elif handle is None:
            raise RuntimeError("app.py defines no handle(request) (nor automation(event))")
        else:
            result = handle(req, wasi_http.env) if wasi_http._wants_env(handle) else handle(req)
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
