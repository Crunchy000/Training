"""site: a stand-in for the sites you'd watch, and for a chat webhook, so
the example runs where the internet can't be reached (the course's checks).
On Lab, point SITES and ALERT_URL at real ones instead.

  GET  /ok         200
  GET  /down       503
  GET  /moved      301 to /ok (fetch follows it)
  POST /webhook    an alert: printed to the log, 204
"""

from wasi_http import Response


def handle(request):
    if request.path == "/ok":
        return "ok\n"
    if request.path == "/down":
        return "down for maintenance\n", 503
    if request.path == "/moved":
        return Response(b"", 301, {"location": "/ok"})
    if request.path == "/webhook" and request.method == "POST":
        print("webhook:", request.json()["text"])
        return Response(b"", 204)
    return "not found\n", 404
