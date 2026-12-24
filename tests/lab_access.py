import os
import json
import socket
import ssl
import time
import urllib.request
from lab_services import connect, root, mutate


def main():
    p = connect()
    cert = "/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local/root.crt"
    hp = "admin.arivo.test"
    result = p.send("panel/access-stage", {"domain": hp})
    assert not result["external"]
    old_dns = socket.getaddrinfo
    def resolve(host, port, *a, **k):
        if host == hp:
            return old_dns("127.0.0.1", int(os.environ.get("TEST_HTTPS", "443")), *a, **k)
        return old_dns(host, port, *a, **k)
    socket.getaddrinfo = resolve
    origin = "https://" + hp
    time.sleep(2)
    ctx = ssl.create_default_context(cadata=root("cat", cert))
    headers = {"Content-Type": "application/json", "Origin": origin, "X-Arivo": "1"}

    def send(action, body):
        req = urllib.request.Request(origin + "/api/v1/" + action, data=json.dumps(body).encode(), headers=headers)
        with urllib.request.urlopen(req, context=ctx, timeout=20) as r:
            return json.load(r)

    assert send("auth/status", {})["handoff"]
    p.send("auth/handoff", {"code": result["code"]}, expected=400)
    state = send("auth/handoff", {"code": result["code"]})
    headers["Authorization"] = "Bearer " + state["token"]
    assert not send("auth/status", {})["handoff"]
    send("panel/access-confirm", {})
    assert send("panel/access", {})["domain"] == hp
    print("ok  domain_change_requires_verified_origin")
    p = connect()
    p.send("panel/access-mode", {"mode": "local"})
    assert p.send("panel/access", {})["mode"] == "local"
    print("ok  ssh_recovery_remains_available")


if __name__ == "__main__":
    main()
