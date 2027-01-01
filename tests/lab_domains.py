"""Caddy end-to-end using a reserved .test name, no public certificate issuance."""
from http.client import HTTPConnection
import os
import socket
import time
import uuid
import subprocess
from lab_services import connect, root, mutate, stoppable
from lab_deploy import place
from lab_access import request

def free_port():
    with socket.socket() as sock:
        sock.bind(("0.0.0.0", 0))
        return sock.getsockname()[1]


def fetch_ip(app, path, host=None, headers=None):
    connection = HTTPConnection(host or app["server_ip"], app["publish"], timeout=4)
    try:
        connection.request("GET", path, headers=headers or {})
        response = connection.getresponse()
        assert response.status == 200, (path, response.status)
        return response.read().decode().strip()
    finally:
        connection.close()


def assert_closed(port):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1):
                time.sleep(0.1)
        except ConnectionRefusedError:
            return
    raise AssertionError("Listener was not released")


def check_native(p, other):
    place("http-check", """#!/usr/bin/python3
import os, http.server
class App(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(self.headers.get("Cookie", "ready").encode())
http.server.HTTPServer(("127.0.0.1", int(os.environ["PORT"])), App).serve_forever()
""")
    local = free_port()
    public = free_port()
    while public == local:
        public = free_port()
    config = dict(project="native" + uuid.uuid4().hex[:6], instance="prod", method="systemd",
                  source="http-check", port=local, publish=public, health="/probe")
    native = mutate(p, "deploy", config=config)
    try:
        assert native["runtime"]["endpoint"] == "127.0.0.1:" + str(local)
        assert fetch_ip(native, "/") == "ready"
        # The public port caption changes language. The two bindings and their IDs stay fixed.
        query = dict(node="local", target=native["id"], target_type="instance")
        original = None
        for tag, suffix in [("en", "published on the IP address"), ("ru", "публикация по IP")]:
            graph = p.send("panel/infrastructure", query, **{"X-Arivo-Language": tag})
            owned = {k: v for k, v in graph["objects"].items() if v["owner"] == native["id"]}
            assert not any(v["kind"] == "domain" for v in owned.values())
            ports = {v["label"]: k for k, v in owned.items() if v["kind"] == "port"}
            loopback, published = f"TCP {local} · localhost", f"TCP {public} · {suffix}"
            assert {loopback, published} <= ports.keys()
            ids = ports[loopback], ports[published]
            if original is not None:
                assert ids == original
            original = ids
            assert owned[ports[published]]["labels"]["label"] == {
                "key": "server.map.published", "args": {"port": str(public)}
            }
        print("ok  native_port_map_distinguishes_loopback_and_ip_publication_without_a_domain")
        cookies = "app=ok; arivo_" + "a" * 24 + "=hidden; lang=ru"
        sent = fetch_ip(native, "/api/v1/", headers={"Cookie": cookies})
        assert "app=ok" in sent and "lang=ru" in sent and "hidden" not in sent
        for conflict in (local, public):
            mutate(p, "bind-domains", id=other, publish=conflict, expected=400)
        print("ok  native_http_listener_reserves_both_ports_and_filters_panel_cookies")
    finally:
        mutate(p, "lifecycle", id=native["id"], action="stop")
    assert_closed(public)


def main():
    p = connect()
    name = "route" + uuid.uuid4().hex[:6]
    c = dict(project=name, instance="prod", method="docker", source="arivo-test:local",
             start="/bin/busybox mkdir -p /tmp; echo verified >/tmp/probe; " +
                   stoppable("/bin/busybox httpd -f -h /tmp -p 8088"),
             port=8088, health="/probe")
    host = name + ".test"
    app = mutate(p, "deploy", config=c)
    key = app["id"]
    try:
        assert app["publish"] == 0 and not app.get("server_ip")
        target = app["runtime"]["primary"].split(":", 1)[1]
        pid = root("docker", "inspect", "-f", "{{.State.Pid}}", target)
        first = free_port()
        exposed = mutate(p, "bind-domains", id=key, publish=first)
        assert exposed["publish"] == first and exposed["runtime"] == app["runtime"]
        assert fetch_ip(exposed, "/probe") == "verified"
        assert fetch_ip(exposed, "/probe", "127.0.0.1") == "verified"
        assert not any(rule["instance"] == key for rule in p.node("domains"))
        for reserved in (22, 8731, 19080, 19443):
            mutate(p, "bind-domains", id=key, publish=reserved, expected=400)
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            busy.listen()
            occupied = busy.getsockname()[1]
            check = mutate(p, "port-status", id=key, port=occupied, preferred=8081)
            assert not check["available"] and str(occupied) in check["message"]
            assert check["suggestion"] and check["suggestion"] != occupied
            assert mutate(p, "port-status", id=key, port=check["suggestion"])["available"]
            assert mutate(p, "port-status", id=key, port=first)["available"]
            print("ok  busy_loopback_port_reports_conflict_and_offers_free_public_port")
            mutate(p, "bind-domains", id=key, publish=occupied, expected=400)
            busy_result=mutate(p, "deploy", config=c | {"publish": occupied}, edit=True,
                               expected_config=exposed["config_version"], expected=400)
            assert busy_result["error"] and busy_result.get("presentation", {}).get("key") != "server.deploy.stale"
            assert fetch_ip(exposed, "/probe") == "verified"
        assert pid == root("docker", "inspect", "-f", "{{.State.Pid}}", target)
        print("ok  publish_running_docker_on_server_ip_without_restart_or_port_takeover")
        check_native(p, key)
        port = int(os.environ.get("TEST_HTTPS", "443"))
        if port > 1024:
            with socket.socket() as busy:
                busy.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                busy.bind(("127.0.0.1", port))
                busy.listen()
                mutate(p, "bind-domains", id=key, domains=[host])
                external = next(x for x in p.node("domains") if x["host"] == host)
                assert external["external"] and external["enabled"]
                params = dict(domain=host, id=key, release=app["runtime"]["release"])
                dns = p.node("domain-dns", params)
                assert dns["external"] and dns["enabled"] and dns["expected"] is None
                assert not any(field in dns for field in ("http_status", "tls", "ready"))
                assert next(x for x in p.node("domains") if x["host"] == host) == external
                mutate(p, "domain-check", **params, report=True, expected=400)
                mutate(p, "bind-domains", id=key, domains=[host, "alias.arivo.test"], redirect_aliases=True, expected=400)
                assert fetch_ip(exposed, "/probe") == "verified"
                with socket.create_connection(("127.0.0.1", port), timeout=2) as caller:
                    client, _ = busy.accept()
                    caller.shutdown(socket.SHUT_WR)
                    with client:
                        client.settimeout(2)
                        assert client.recv(1) == b""
                mutate(p, "bind-domains", id=key, domains=[])
                print("ok  existing_listener_not_replaced")
        mutate(p, "bind-domains", id=key, domains=[host])
        r = next(x for x in p.node("domains") if x["host"] == host)
        assert r["enabled"] and not r["external"]
        ca = "/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local/root.crt"
        for _ in range(25):
            time.sleep(.25)
            response = subprocess.run(["sudo", "-n", "curl", "--max-time", "2", "--noproxy", "*",
                                       "--connect-to", f"{host}:443:127.0.0.1:{port}", "--cacert", ca,
                                       "-fsS", f"https://{host}/probe"], capture_output=True)
            if response.returncode == 0:
                break
        assert response.returncode == 0 and response.stdout.strip() == b"verified", response.stderr[:200]
        print("ok  caddy_managed_tls_to_internal_container")
        alias = "www." + host
        pair = mutate(p, "bind-domains", id=key, domains=[host, alias])
        assert pair["domains"] == [host, alias] and pair["publish"] == first
        for name in pair["domains"]:
            assert request(name, "/probe").strip() == b"verified"
            params = dict(domain=name, id=key, release=app["runtime"]["release"])
            dns = p.node("domain-dns", params)
            assert dns["enabled"] and not dns["external"] and dns["expected"] is None
            assert "tls" not in dns and dns["observed"] and dns["resolver"]
            check = mutate(p, "domain-check", **params, report=True)
            assert check["local"] and check["tls"] and check["http_status"] < 500
        mutate(p, "domain-check", domain="unregistered.arivo.test", expected=400)
        mutate(p, "bind-domains", id=key, domains=[host, host], expected=400)
        p.send("panel/access-stage", {"domain": alias}, expected=400)
        panel = "reserved.arivo.test"
        p.send("panel/access-stage", {"domain": panel})
        mutate(p, "bind-domains", id=key, domains=[panel], expected=400)
        refused=mutate(p, "deploy", config=c | {"domains": [panel]}, edit=True,
                       expected_config=pair["config_version"], expected=400)
        assert refused["error"] and refused.get("presentation", {}).get("key") != "server.deploy.stale"
        assert request(alias, "/probe").strip() == b"verified"
        assert pid == root("docker", "inspect", "-f", "{{.State.Pid}}", target)
        p.send("panel/access-mode", {"mode": "cancel"})
        print("ok  alias_conflicts_do_not_stop_the_app_or_take_over_panel")
        updated = mutate(p, "bind-domains", id=key, domains=[alias, host], redirect_aliases=True)
        assert updated["redirect_aliases"] and updated["domains"][0] == alias
        assert request(host, "/probe?k=v", expected=307) == "https://" + alias + "/probe?k=v"
        assert request(alias, "/probe").strip() == "verified".encode()
        assert fetch_ip(exposed, "/probe") == "verified"
        single = mutate(p, "bind-domains", id=key, domains=[host])
        assert not single.get("redirect_aliases") and request(host, "/probe").strip() == b"verified"
        print("ok  application_aliases_redirect_and_local_certificate_check_without_public_dns")
        addresses = [f"alias-{i:03d}.{host}" for i in range(100)]
        book = p.send("panel/domain-catalog", {"action": "add", "names": addresses})
        assert set(addresses) <= set(book["names"])
        assert [x["host"] for x in p.node("domains") if x["instance"] == key] == [host]
        assigned = mutate(p, "bind-domains", id=key, domains=[host, *addresses],
                          previous_domains=[host])
        assert assigned["domains"] == [host, *addresses] and assigned["publish"] == first
        stale = mutate(p, "bind-domains", id=key, domains=[host], previous_domains=[host], expected=400)
        assert stale["presentation"]["key"] == "server.deploy.domains_changed"
        routes = [x["host"] for x in p.node("domains") if x["instance"] == key]
        assert sorted(routes) == sorted([host, *addresses])
        for address in addresses:
            assert request(address, "/probe").strip() == b"verified"
        assert pid == root("docker", "inspect", "-f", "{{.State.Pid}}", target)
        assert fetch_ip(assigned, "/probe") == "verified"
        mutate(p, "bind-domains", id=key, domains=[host], previous_domains=assigned["domains"])
        assert set(addresses) <= set(p.send("panel/domain-catalog")["names"])
        assert request(host, "/probe").strip() == b"verified"
        p.send("panel/domain-catalog", {"action":"forget", "names":addresses})
        print("ok  one_hundred_tls_addresses_preserve_main_route_pid_and_reject_stale_edits")
        second = free_port()
        exposed = mutate(p, "bind-domains", id=key, publish=second)
        assert exposed["domains"] == [host] and fetch_ip(exposed, "/probe") == "verified"
        assert_closed(first)
        private = mutate(p, "bind-domains", id=key, publish=0)
        assert private["publish"] == 0 and private["domains"] == [host]
        assert_closed(second)
        assert pid == root("docker", "inspect", "-f", "{{.State.Pid}}", target)
        assert subprocess.check_output(response.args, timeout=5).strip() == b"verified"
        print("ok  change_and_close_ip_listener_preserves_domain_and_application")
        # The previous release still references host. Detaching it after the
        # next deployment must survive a rollback to that release.
        old_version = private["config_version"]
        assert old_version != exposed["config_version"]
        conflict=mutate(p, "deploy", config=c | {"domains":[host],"publish":second},
                        expected_config=exposed["config_version"], edit=True, expected=400)
        assert conflict["presentation"]["key"] == "server.deploy.stale" and "Instance settings changed" in conflict["error"]
        assert_closed(second)
        current = mutate(p, "deploy", config=c | {"domains": [host]}, edit=True, expected_config=old_version)
        assert current["runtime"]["previous"] == app["runtime"]["release"]
        mutate(p, "bind-domains", id=key, domains=[])
        assert all(r["host"] != host for r in p.node("domains"))
        print("ok  detach_domain_without_stopping_application")
        restored = mutate(p, "lifecycle", id=key, action="rollback")
        assert restored["runtime"]["release"] == app["runtime"]["release"]
        assert restored["runtime"]["running"] and not restored["domains"]
        assert all(r["host"] != host for r in p.node("domains"))
        print("ok  rollback_preserves_detached_domains")
    finally:
        mutate(p, "lifecycle", id=key, action="stop")

if __name__ == "__main__":
    main()
