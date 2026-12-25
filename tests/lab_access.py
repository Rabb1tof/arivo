"""Only run on a disposable Arivo installation with its own local Caddy CA."""
from http.client import HTTPSConnection
import os
import json
import socket
import ssl
import time
from lab_services import connect, root, mutate
from lab_lan import endpoint, Client

CA = "/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local/root.crt"


def request(host, path, body=None, token=None, expected=200, source=None, forwarded=None):
    port = int(os.environ.get("TEST_HTTPS", "443"))
    # Always use the actual name for SNI, Host, and Origin. No global DNS override.
    for attempt in range(25):
        try:
            ctx = ssl.create_default_context(cadata=root("cat", CA))
            client = HTTPSConnection(host, timeout=10, context=ctx)
            client.sock = ctx.wrap_socket(socket.create_connection(("127.0.0.1", port), timeout=5,
                                           source_address=(source, 0) if source else None),
                                          server_hostname=host)
            break
        except (ssl.SSLError, ConnectionRefusedError):
            if attempt == 24:
                raise
            time.sleep(.2)
    try:
        headers = {"Content-Type": "application/json", "Origin": "https://" + host, "X-Arivo": "1"}
        if forwarded:
            headers.update(forwarded)
        if token:
            headers["Authorization"] = "Bearer " + token
        if body is None:
            client.request("GET", path, headers=headers)
        else:
            client.request("POST", "/api/v1/" + path, json.dumps(body), headers)
        r = client.getresponse()
        assert r.status == expected, (host, path, r.status, expected)
        if expected == 307:
            return r.getheader("Location")
        if body is None or expected == 405:
            return r.read()
        return json.load(r)
    finally:
        client.close()


def attach(p, host):
    result = p.send("panel/access-stage", {"domain": host})
    assert not result["external"]
    assert request(host, "auth/status", {})["handoff"]
    p.send("auth/handoff", {"code": result["code"]}, expected=400)
    p.send("panel/access-confirm", {}, expected=400)
    state = request(host, "auth/handoff", {"code": result["code"]})
    token = state["token"]
    assert not request(host, "auth/status", {})["handoff"]
    request(host, "panel/access-confirm", {}, token)
    return token


def check_audit_ip(p, host):
    """Two clients through Caddy, plus a local caller pretending to be Caddy."""
    headers = {"Host": host, "Origin": "https://" + host,
               "X-Forwarded-Host": host, "X-Forwarded-Proto": "https",
               "X-Forwarded-For": "203.0.113.99", "X-Arivo": "1", "Content-Type": "application/json"}
    for i, peer in enumerate(("127.0.0.2", "127.0.0.3", "127.0.0.1")):
        name = "probe-client-" + str(i)
        if i < 2:
            request(host, "auth/login", {"name": name, "password": "invalid-test-value"},
                    expected=400, source=peer, forwarded=headers)
        else:
            p.send("auth/login", {"name": name, "password": "invalid-test-value"}, 400, **headers)
        entry = next(row for row in p.node("events") if row.get("login") == name)
        assert entry["ip"] == peer, (peer, entry.get("ip"))
    print("ok  caddy_audit_uses_actual_peer_rejects_spoofing_and_local_header_injection")


def main():
    p = connect()
    first, second = "admin.arivo.test", "panel.arivo.test"
    p.send("panel/access-lan", {"enabled": True})
    lan = Client(endpoint())
    assert lan.send("auth/status")["registered"]
    one = attach(p, first)
    assert request(first, "panel/access", {}, one)["domain"] == first
    print("ok  domain_change_requires_verified_origin")
    check_audit_ip(p, first)
    two = attach(p, second)
    request(second, "panel/access", {}, one, 401)
    request(first, "panel/access", {}, two, 401)
    for name, token in [(first, one), (second, two)]:
        current = request(name, "panel/access", {}, token)
        assert current["domains"] == [first, second] and current["private"]
        assert b"/app.js" in request(name, "/")
        assert mutate(p, "domain-check", domain=name)["local"]
    assert lan.send("auth/status")["registered"]
    assert p.send("panel/access")["private"]
    p.send("panel/access-stage", {"domain": second}, 400)
    p.send("panel/access-stage", {"domain": "pending.arivo.test"})
    p.send("panel/access-mode", {"mode": "cancel"})
    assert p.send("panel/access")["domains"] == [first, second]
    print("ok  verified_panel_aliases_private_ip_localhost_and_isolated_sessions")
    p.send("panel/access-domain", {"domain": second, "action": "primary"})
    assert p.send("panel/access")["domains"] == [second, first]
    data = {"action": "redirect", "enabled": True, "domain": second}
    p.send("panel/access-domain", data, 400)
    request(second, "panel/access-domain", data, two)
    assert request(first, "/demo?x=1", expected=307) == "https://" + second + "/demo?x=1"
    request(first, "auth/status", {}, expected=405)
    assert b"/app.js" in request(second, "/")
    request(second, "panel/access-domain", data | {"enabled": False}, two)
    request(first, "panel/access", {}, one, 401)
    assert b"/app.js" in request(first, "/")
    request(second, "panel/access-domain", {"action": "remove", "domain": first}, two)
    current = p.send("panel/access")
    assert current["domains"] == [second] and not current["redirect_aliases"]
    print("ok  panel_redirect_preserves_uri_refuses_post_and_revokes_alias_sessions")
    p.send("panel/access-lan", {"enabled": False})
    assert not p.send("panel/access")["private"]
    assert request(second, "panel/access", {}, two)["domain"] == second
    root("arivo", "lan")
    assert Client(endpoint()).send("auth/status")["registered"]
    assert b"/app.js" in request(second, "/")
    root("arivo", "lan", "--off")
    assert "https://" not in root("arivo", "lan", "--status")
    assert b"/app.js" in request(second, "/")
    p = connect()
    assert p.send("panel/access")["domains"] == [second]
    print("ok  explicit_lan_toggle_preserves_confirmed_panel_domain_across_restart")
    p.send("panel/access-mode", {"mode": "local"})
    assert p.send("panel/access")["mode"] == "local"
    print("ok  ssh_recovery_remains_available")


if __name__ == "__main__":
    main()
