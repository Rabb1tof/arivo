#!/usr/bin/env python3
"""Real 3x-ui-controlled Xray and an installed Arivo, on isolated guests only.

Use one fresh, offline Ubuntu amd64 VM for each placement, as in tests/README.
No public DNS, real account, hand-edited route or pre-existing container.
The test owner alone controls 3x-ui via its own API and creates a short-lived
client that can only reach the guest's private test response.
"""

import hashlib
import http.server
import json
import os
import re
import secrets
import socket
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import uuid
import zipfile
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing
from http.client import HTTPSConnection
from ipaddress import ip_address
from pathlib import Path
from urllib.parse import urlencode

from lab_deploy import place
from lab_proxy_acme import HOST, WINDOW, authority, broker, issued, preflight
from lab_proxy_reality import Payload, output, request
from lab_proxy_wire import LOOPBACK, PANEL, SITE, TCP, eventually, read_exact
from lab_route_editor import draft, save, serve
from lab_route_guard import authorize, change, info, revoked
from lab_services import connect, mutate, require_guest, root, stoppable

UI = "vpn:prod"
UNIT = "x-ui-lab.service"
WEB = 25001
INBOUND = 9443
CHECK = "198.51.100.70"
PUBLIC = "192.0.2.7"
CLIENT = "192.0.2.8"
SINK = 24600
NS = "arivo-real-client"
IMAGE = "ghcr.io/mhsanaei/3x-ui:v3.13.0"
MANIFEST = "sha256:434065bbc1afa3554e27dd0363d4a9b43db7e91e0d8cf6c7a299875dca28c9b5"
CONFIG = "sha256:87680ef660a904a65e359ca7983335598a5012001410884e28d6deb4e87e49ec"
ARCHIVES = {
    "x-ui-linux-amd64.tar.gz": "7aa3b6126dc28e72605965e239cdb18fff87d065f555ac634694713b74ce3086",
    "Xray-linux-64.zip": "70d9c5eaee8950b117c1a00ee118ae1e65d3bfd4217c7447a4b37b0cb9d7d34e",
}
HERE = Path(__file__).parent


def ns(*args):
    return root("ip", "netns", "exec", NS, *args)


def network(stack):
    assert not root("ip", "route", "show", "default")
    assert not root("ip", "-6", "route", "show", "default")
    assert set(os.listdir("/sys/class/net")) <= {"lo", "docker0"}
    assert not root("ip", "netns", "list")
    root("ip", "netns", "add", NS)
    stack.callback(root, "ip", "netns", "del", NS)
    root("ip", "link", "add", "app0", "type", "veth", "peer", "name", "test0")
    root("ip", "link", "set", "test0", "netns", NS)
    root("ip", "addr", "add", PUBLIC + "/24", "dev", "app0")
    root("ip", "link", "set", "app0", "up")
    root("ip", "addr", "add", CHECK + "/32", "dev", "lo")
    stack.callback(root, "ip", "addr", "del", CHECK + "/32", "dev", "lo")
    ns("ip", "addr", "add", CLIENT + "/24", "dev", "test0")
    ns("ip", "link", "set", "test0", "up")
    ns("ip", "link", "set", "lo", "up")
    assert not ns("ip", "route", "show", "default")
    blocked = subprocess.run(
        check=False,
        args=["sudo", "-n", "ip", "netns", "exec", NS, "ip", "route", "get", CHECK],
        capture_output=True,
        timeout=5,
    )
    assert blocked.returncode and b"unreachable" in blocked.stderr
    service = http.server.ThreadingHTTPServer((CHECK, SINK), Payload)
    stack.callback(service.server_close)
    worker = threading.Thread(target=service.serve_forever, daemon=True)
    worker.start()
    stack.callback(worker.join, 5)
    stack.callback(service.shutdown)
    return service


def prepare(kit, work, managed):
    for name, expected in ARCHIVES.items():
        with (kit / name).open("rb") as f:
            assert hashlib.file_digest(f, "sha256").hexdigest() == expected
    with zipfile.ZipFile(kit / "Xray-linux-64.zip") as archive:
        (work / "xray").write_bytes(archive.read("xray"))
    (work / "xray").chmod(0o700)
    with tarfile.open(kit / "x-ui-linux-amd64.tar.gz", "r:gz") as archive:
        archive.extractall(work, filter="data")
    for binary in ("x-ui/x-ui", "x-ui/bin/xray-linux-amd64"):
        (work / binary).chmod(0o700)
    assert "3.13.0" in output(work / "x-ui/x-ui", "-v")
    if managed:
        details = json.loads(root("docker", "image", "inspect", IMAGE))[0]
        assert details["Id"] in (MANIFEST, CONFIG) and details["Architecture"] == "amd64"
    print("ok  pinned client, 3x-ui and placement prerequisites")


def tls_request(ctx, host, path, body=None, headers=None, status=200):
    with (
        closing(HTTPSConnection(host, context=ctx, timeout=10)) as conn,
        socket.create_connection((LOOPBACK, 443), timeout=12) as raw,
    ):
        conn.sock = ctx.wrap_socket(raw, server_hostname=host)
        conn.request(
            "GET" if body is None else "POST",
            path,
            body=None if body is None else json.dumps(body),
            headers={
                "X-Arivo": "1",
                "Content-Type": "application/json",
                "Origin": "https://" + host,
                **(headers or {}),
            },
        )
        resp = conn.getresponse()
        assert resp.status == status, (resp.status, status)
        return resp.read(), resp.headers


def panel_domain(panel, tls):
    staged = panel.send("panel/access-stage", {"domain": PANEL})
    assert not staged["external"]
    eventually(lambda: tls_request(tls, PANEL, "/healthz"))
    login, _ = tls_request(tls, PANEL, "/api/v1/auth/handoff", {"code": staged["code"]})
    tls_request(
        tls,
        PANEL,
        "/api/v1/panel/access-confirm",
        {},
        {"Authorization": "Bearer " + json.loads(login)["token"]},
    )
    assert info(panel)["panel_domain"] == PANEL


def app(panel, key):
    return next(row for row in panel.node("projects") if row["id"] == key)


def container(panel, key):
    return app(panel, key)["runtime"]["primary"].removeprefix("docker:")


def address(panel, key):
    return root(
        "docker",
        "inspect",
        "-f",
        "{{.Id}} {{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
        container(panel, key),
    ).split()


def landing(panel, name, marker, replace=False):
    key = "site:" + name
    cmd = f"/bin/busybox mkdir -p /tmp/site; echo {marker} >/tmp/site/index.html; " + stoppable(
        "/bin/busybox httpd -f -p 8088 -h /tmp/site"
    )
    cfg = {
        "project": "site",
        "instance": name,
        "method": "docker",
        "source": "arivo-test:local",
        "start": cmd,
        "port": 8088,
        "health": "/",
    }
    options = {"edit": True, "expected_config": app(panel, key)["config_version"]} if replace else {}
    row = mutate(panel, "deploy", config=cfg, **options)
    assert row["id"] == key and row["runtime"]["running"] and not row["domains"]


def other_site(panel):
    place("other.py", (HERE / "lab_proxy_service.py").read_text())
    row = mutate(
        panel,
        "deploy",
        config={
            "project": "other",
            "instance": "web",
            "method": "systemd",
            "source": "other.py",
            "health": "/ready",
            "port": 25225,
            "domains": [SITE],
            "env": {"LABEL": "other"},
        },
    )
    assert row["runtime"]["running"]
    tls = ssl.create_default_context(cadata=panel.node("proxy-ca")["pem"])
    panel_domain(panel, tls)
    return tls


def siblings(ctx):
    assert b"/app.js" in tls_request(ctx, PANEL, "/")[0]
    assert json.loads(tls_request(ctx, SITE, "/ready")[0])["version"] == "other"


def deploy_ui(panel):
    cfg = {
        "project": "vpn",
        "instance": "prod",
        "method": "compose",
        "service": "app",
        "template": "3x-ui",
        "source": "templates/3x-ui/compose.yaml",
        "port": 2053,
        "bind": WEB,
        "ports": [{"host": INBOUND, "target": INBOUND, "protocol": "tcp", "public": False}],
        "env": {"ADMIN_PASSWORD": secrets.token_urlsafe(27)},
    }
    preview = mutate(panel, "preview", config=cfg)
    assert preview["hash"] == hashlib.sha256(Path(cfg["source"]).read_bytes()).hexdigest()
    item = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
    assert item["template"] == "3x-ui" and item["id"] == UI and item["runtime"]["running"]
    name = container(panel, UI)
    assert root("docker", "inspect", "-f", "{{.Image}}", name) in (MANIFEST, CONFIG)
    assert root("docker", "port", name, f"{INBOUND}/tcp") == f"{LOOPBACK}:{INBOUND}"
    assert root("docker", "port", name, "2053/tcp") == f"{LOOPBACK}:{WEB}"
    return root("docker", "exec", name, "/app/x-ui", "setting", "-getApiToken")


def external_ui(stack, work):
    ui = work / "x-ui" / "x-ui"
    env = {
        "XUI_BIN_FOLDER": str(work / "x-ui/bin"),
        "XUI_DB_FOLDER": str(work),
        "XUI_DB_TYPE": "sqlite",
        "XUI_LOG_FOLDER": str(work / "logs"),
    }
    raw = subprocess.check_output(
        [ui, "setting", "-webBasePath", "/", "-listenIP", LOOPBACK, "-port", str(WEB), "-getApiToken"],
        env=os.environ | env,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    definition = work / UNIT
    lines = [
        "[Unit]",
        "Description=Isolated 3x-ui acceptance fixture",
        "[Service]",
        f"User={os.getuid()}",
        f"Group={os.getgid()}",
        f"WorkingDirectory={work}",
        "NoNewPrivileges=yes",
        "PrivateTmp=yes",
        "ExecStart=" + str(ui),
    ]
    lines.extend("Environment=" + k + "=" + v for k, v in env.items())
    definition.write_text("\n".join(lines) + "\n")
    dest = "/etc/systemd/system/" + UNIT
    root("test", "!", "-e", dest)
    root("test", "!", "-L", dest)
    root("install", "-m", "0644", str(definition), dest)
    stack.callback(root, "systemctl", "daemon-reload")
    stack.callback(root, "unlink", dest)
    root("systemctl", "daemon-reload")
    root("systemctl", "start", UNIT)
    stack.callback(root, "systemctl", "stop", UNIT)
    return raw


class Owner:
    """The authority for this new 3x-ui database never leaves the guest fixture."""

    def __init__(self, raw, work, managed):
        token = re.search(r"(?m)^apiToken:\s*(\S+)", raw)
        assert token, "3x-ui did not issue the local test token"
        self.header = {"Authorization": "Bearer " + token[1]}
        eventually(lambda: request(WEB, "/"), 25)
        template = self.call("xray/", form={})
        if isinstance(template, str):
            template = json.loads(template)
        config = template["xraySetting"]
        # Deny any destination except this guest's one echo endpoint.
        allow = {"action": "allow", "network": "tcp", "ip": [CHECK + "/32"], "port": SINK}
        config["outbounds"].append(
            {"tag": "test-echo", "protocol": "freedom", "settings": {"firewall": [allow, {"action": "block"}]}}
        )
        config["routing"]["rules"][1:1] = [
            {
                "type": "field",
                "network": "tcp",
                "ip": [CHECK + "/32"],
                "port": str(SINK),
                "outboundTag": "test-echo",
            },
            {"type": "field", "network": "tcp,udp", "outboundTag": "blocked"},
        ]
        self.call("xray/update", form={"xraySetting": json.dumps(config)})
        keys = dict(
            line.split(": ", 1)
            for line in output(work / "x-ui/bin/xray-linux-amd64", "x25519").splitlines()
            if ": " in line
        )
        self.client_id = str(uuid.uuid4())
        short = secrets.token_hex(8)
        self.stream = {
            "network": "tcp",
            "security": "reality",
            "realitySettings": {"serverNames": [HOST], "shortIds": [short], "privateKey": keys["PrivateKey"]},
        }
        self.inbound = {
            "protocol": "vless",
            "enable": True,
            "listen": "0.0.0.0" if managed else LOOPBACK,
            "port": INBOUND,
            "remark": "test",
            "tag": f"inbound-{INBOUND}",
            "settings": json.dumps(
                {
                    "decryption": "none",
                    "clients": [
                        {
                            "id": self.client_id,
                            "email": "offline",
                            "enable": True,
                            "subId": secrets.token_hex(8),
                        }
                    ],
                }
            ),
            "sniffing": json.dumps({"enabled": False}),
        }
        self.client = work / "client.json"
        client = {
            "inbounds": [
                {
                    "listen": LOOPBACK,
                    "port": 24080,
                    "protocol": "tunnel",
                    "settings": {"address": CHECK, "port": SINK, "network": "tcp"},
                }
            ],
            "outbounds": [
                {
                    "protocol": "vless",
                    "settings": {"address": PUBLIC, "port": 443, "id": self.client_id, "encryption": "none"},
                    "streamSettings": {
                        "network": "raw",
                        "security": "reality",
                        "realitySettings": {
                            "serverName": HOST,
                            "shortId": short,
                            "fingerprint": "chrome",
                            "password": keys["Password (PublicKey)"],
                        },
                    },
                }
            ],
        }
        self.client.write_text(json.dumps(client))
        self.digest = hashlib.sha256(self.client.read_bytes()).digest()

    def call(self, operation, *, form=None, body=None):
        data = None
        headers = self.header.copy()
        if form is not None:
            data = urlencode(form)
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        if body is not None:
            data = json.dumps(body)
            headers["Content-Type"] = "application/json"
        raw = request(WEB, "/panel/api/" + operation, data=data, headers=headers)
        reply = json.loads(raw)
        assert reply["success"], "3x-ui rejected test operation " + operation
        return reply.get("obj")

    def record(self):
        (row,) = [v for v in self.call("inbounds/list") if v["port"] == INBOUND]
        return row

    def configure(self, target, update=False):
        self.stream["realitySettings"]["target"] = target
        operation = "inbounds/add"
        if update:
            operation = "inbounds/update/" + str(self.record()["id"])
        self.call(operation, body=self.inbound | {"streamSettings": json.dumps(self.stream)})

    def verify(self, target):
        row = self.record()
        assert row["protocol"] == "vless" and row["enable"]

        def document(value):
            return json.loads(value) if isinstance(value, str) else value

        current = document(row["streamSettings"])
        assert current["network"] == "tcp" and current["security"] == "reality"
        assert all(current["realitySettings"].get(k) == v for k, v in self.stream["realitySettings"].items())
        assert self.stream["realitySettings"]["target"] == target
        users = document(row["settings"])["clients"]
        assert len(users) == 1 and users[0]["id"] == self.client_id
        assert hashlib.sha256(self.client.read_bytes()).digest() == self.digest
        # Compare actual saved settings, including the whole client list.
        # Leave traffic counters and connection timestamps out of the proof.
        saved = {k: row[k] for k in ("listen", "port", "protocol", "tag", "enable")}
        for key in ("settings", "streamSettings", "sniffing"):
            saved[key] = document(row[key])
        saved["policy"] = document(self.call("xray/", form={}))["xraySetting"]
        return hashlib.sha256(json.dumps(saved, sort_keys=True).encode()).digest()


def running(panel, managed):
    request(WEB, "/")
    if managed:
        pid = root("docker", "inspect", "--format", "{{.State.Pid}}", container(panel, UI))
        assert int(pid) > 1
        listener = root(
            "nsenter",
            "--net=/proc/" + pid + "/ns/net",
            "--",
            "ss",
            "-H",
            "-ltnpe",
            "--cgroup",
            "sport",
            "=",
            ":" + str(INBOUND),
        )
        assert len(listener.splitlines()) == 1 and "xray" in listener
        owner = int(re.search(r"pid=(\d+)", listener)[1])
        assert owner != int(pid) and root("cat", f"/proc/{owner}/cgroup") == root("cat", f"/proc/{pid}/cgroup")
        return pid
    listener = root("ss", "-H", "-ltnpe", "--cgroup", "sport", "=", ":" + str(INBOUND))
    assert len(listener.splitlines()) == 1 and "xray" in listener and LOOPBACK in listener
    child = int(re.search(r"pid=(\d+)", listener)[1])
    main = int(root("systemctl", "show", UNIT, "--property=MainPID", "--value"))
    assert main > 1 and child != main and UNIT in root("cat", f"/proc/{child}/cgroup")


def configure(panel, owner, target, managed, update=False):
    owner.configure(target, update)
    # The fixture owner restarts their own isolated service to ensure
    # the saved, test-only policy is loaded. Arivo never receives the token.
    if managed:
        root("docker", "restart", container(panel, UI))
    else:
        root("systemctl", "restart", UNIT)
    eventually(lambda: running(panel, managed), 30)
    owner.verify(target)


def route(panel):
    (row,) = [r for r in info(panel)["rules"] if r["source"] == "custom" and r["rule"]["host"] == HOST]
    assert row["enabled"] and row["reachable"] and row["rule"]["kind"] == "reality"
    assert row["tls"] == "passthrough" and row["listen"] == 443
    ip, port = row["target_address"].split(":")
    assert ip_address(ip).is_private and 31000 <= int(port) < 32000
    return row


def external_rule(panel, stack, work):
    raw = Owner(external_ui(stack, work), work, False)
    # The service already has an inbound before Arivo knows about it.
    # This temporary local target is deliberately not the public entry.
    configure(panel, raw, "127.0.0.1:24433", False)
    grant = authorize(panel, "systemd:" + UNIT, INBOUND)
    current = next(g for g in info(panel)["grants"] if g["id"] == grant)
    assert current["xray"]
    record = next(s for s in panel.node("services", {"refresh": True})["items"] if s["id"] == "systemd:" + UNIT)
    assert not record["manage"] and not record["restart"]
    change(panel, {"op": "grant", "target": "systemd:" + UNIT, "port": WEB, "protocol": "tcp"}, True)
    rule = {
        "kind": "reality",
        "host": HOST,
        "path": "",
        "target": "grant:" + grant,
        "port": INBOUND,
        "listen": 0,
        "priority": 0,
        "strip": False,
        "redirect": "",
        "enabled": True,
        "landing": "site:first",
    }
    change(panel, {"op": "save", "id": "", "rule": rule})
    row = route(panel)
    target = row["target_address"]
    assert target.startswith(LOOPBACK + ":")
    configure(panel, raw, target, False, update=True)
    print("ok  external 3x-ui granted only its child Xray listener, no management grant or admin route")
    return raw, grant


def browser(panel, previous=None):
    owner = json.loads((Path(os.environ["RUNNER_TEMP"]) / ".owner-fixture").read_text())
    cfg = {
        "owner": {k: owner[k] for k in ("secret", "password")},
        "host": HOST,
        "ui": UI,
        "port": INBOUND,
        "landing": "site:second" if previous else "site:first",
        "existing": previous["id"] if previous else "",
        "target": previous["target_address"] if previous else "",
        "dashboard": previous is None,
    }
    subprocess.run(
        ["node", str(HERE / "lab_node_routes.cjs")], input=json.dumps(cfg), text=True, timeout=360, check=True
    )
    updated = route(panel)
    assert updated["rule"]["target"] == "app:" + UI and updated["rule"]["landing"] == cfg["landing"]
    if previous:
        assert previous["id"] == updated["id"] and cfg["target"] == updated["target_address"]
    return updated


def client(stack, work):
    unit = "arivo-check-client"
    root(
        "systemd-run",
        "--unit=" + unit,
        "--uid=" + str(os.getuid()),
        "--gid=" + str(os.getgid()),
        "--collect",
        "--quiet",
        "--working-directory=" + str(work),
        "-p",
        "NetworkNamespacePath=/run/netns/" + NS,
        "-p",
        "NoNewPrivileges=yes",
        str(work / "xray"),
        "run",
        "-c",
        "client.json",
    )
    stack.callback(root, "systemctl", "stop", unit)

    def ready():
        assert "24080" in ns("ss", "-H", "-ltn", "sport", "=", ":24080")

    eventually(ready, 15)


def private_check(target, pid, expected, work, leaf):
    address, port = target.split(":")
    base = ["nsenter", "--net=/proc/" + pid + "/ns/net", "--"] if pid else []
    response = root(
        *base,
        "/usr/bin/curl",
        "-qfsS",
        "--max-time",
        "6",
        "--noproxy",
        "*",
        "--http2",
        "--tlsv1.3",
        "--cacert",
        str(work / "issued.pem"),
        "--connect-to",
        f"{HOST}:443:{address}:{port}",
        "--write-out",
        " H%{http_version}\n%{certs}",
        f"https://{HOST}/",
    )
    prefix, details = response.split(" H2\n", 1)
    assert prefix.strip() == expected
    pem = re.search("-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----", details, re.DOTALL)
    assert pem and hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem[0])).digest() == leaf[2]
    ports = [INBOUND, WEB, 2053, int(port), 8088, 8731, 28731, 28732, 25225]
    check = """import socket,sys
for port in sys.argv[1:]:
    with socket.socket() as test:
        test.settimeout(1)
        assert test.connect_ex(('192.0.2.7',int(port)))!=0
"""
    ns("python3", "-I", "-B", "-c", check, *map(str, ports))
    if pid:
        assert address != LOOPBACK
        # The client namespace has no route to Docker's private bridge.
        direct = subprocess.run(
            ["sudo", "-n", "ip", "netns", "exec", NS, "ip", "route", "get", address],
            check=False,
            capture_output=True,
            timeout=4,
        )
        assert direct.returncode
    else:
        assert address == LOOPBACK


def exchange(work, marker, payload):
    # A barrier starts two independent real clients on the same address,
    # same TLS server name and TCP port. Both use a fresh connection.
    start = threading.Barrier(2)

    def website():
        start.wait(timeout=5)
        response = ns(
            "/usr/bin/curl",
            "-qfsS",
            "--max-time",
            "14",
            "--noproxy",
            "*",
            "--http2",
            "--tlsv1.3",
            "--cacert",
            str(work / "issued.pem"),
            "--resolve",
            f"{HOST}:443:{PUBLIC}",
            "--write-out",
            " H%{http_version}",
            f"https://{HOST}/",
        )
        assert response.split() == [marker, "H2"], "unexpected website or ALPN"

    def authenticated():
        start.wait(timeout=5)
        data = os.urandom(8192)
        reply = subprocess.run(
            [
                "sudo",
                "-n",
                "ip",
                "netns",
                "exec",
                NS,
                "curl",
                "-qfsS",
                "--noproxy",
                "*",
                "--max-time",
                "14",
                "--data-binary",
                "@-",
                "http://127.0.0.1:24080/check",
            ],
            capture_output=True,
            input=data,
            check=False,
            timeout=20,
        )
        assert reply.returncode == 0 and reply.stdout == data == payload.received, "VLESS exchange failed"

    with ThreadPoolExecutor(max_workers=2) as pool:
        a, b = pool.submit(website), pool.submit(authenticated)
        a.result(timeout=22)
        b.result(timeout=22)


def public_certificate(tls):
    tls.set_alpn_protocols(["h2"])
    with (
        socket.create_connection((PUBLIC, 443), timeout=6) as sock,
        tls.wrap_socket(sock, server_hostname=HOST) as conn,
    ):
        assert conn.version() == "TLSv1.3" and conn.selected_alpn_protocol() == "h2"
        leaf = conn.getpeercert()
        return (
            leaf["serialNumber"],
            ssl.cert_time_to_seconds(leaf["notAfter"]),
            hashlib.sha256(conn.getpeercert(binary_form=True)).digest(),
        )


def renew(first, tls, log):
    remaining = first[1] - WINDOW - time.time() + 3
    assert remaining < 150
    if remaining > 0:
        time.sleep(remaining)
    root("systemctl", "restart", "arivo-traefik.service")

    def check():
        next_cert = public_certificate(tls)
        assert (
            next_cert[0] != first[0]
            and next_cert[1] > first[1]
            and next_cert[2] != first[2]
            and len(issued(log)) >= 2
        )
        return next_cert

    result = eventually(check, 60)
    print("ok  automatic renewal from the isolated ACME authority, new trusted leaf and later expiry")
    return result


def recreate(panel, stack):
    before = {id: address(panel, id) for id in (UI, "site:second")}
    for id in before:
        mutate(panel, "lifecycle", id=id, action="stop")
    # Keep the freed leases in use while Arivo issues the new containers.
    # No address is manually assigned to either application.
    network = root("docker", "network", "create", "lease-" + secrets.token_hex(4))
    stack.callback(root, "docker", "network", "rm", network)
    held = root(
        "docker",
        "run",
        "-d",
        "--read-only",
        "--cap-drop=ALL",
        "arivo-test:local",
        "/bin/busybox",
        "sleep",
        "900",
    )
    stack.callback(root, "docker", "rm", "-f", held)
    for id in reversed(before):
        mutate(panel, "lifecycle", id=id, action="start")
        new = address(panel, id)
        assert new[0] != before[id][0] and new[1] != before[id][1], "container address did not change"
    eventually(lambda: running(panel, True), 30)
    print("ok  recreated both containers with new Docker IDs and addresses through Arivo lifecycle")


def published_browser(panel, work, marker):
    # Trust only the guest authorities, and only in this temporary profile.
    # Chromium's TLS checks stay enabled. No host files or global trust change.
    with tempfile.TemporaryDirectory(dir=work) as fresh:
        home = Path(fresh)
        db = home / ".local/share/pki/nssdb"
        db.mkdir(parents=True)
        output("certutil", "-N", "-d", "sql:" + str(db), "--empty-password")
        (home / "arivo.pem").write_text(panel.node("proxy-ca")["pem"])
        for name, path in [("arivo", home / "arivo.pem"), ("pebble", work / "issued.pem")]:
            output("certutil", "-A", "-n", name, "-t", "C,,", "-d", "sql:" + str(db), "-i", str(path))
        env = dict(os.environ, HOME=fresh)
        env.setdefault("XDG_CACHE_HOME", str(Path.home() / ".cache"))
        subprocess.run(
            ["node", str(HERE / "lab_public_sites.cjs")],
            input=json.dumps({"host": HOST, "marker": marker}),
            text=True,
            check=True,
            env=env,
            timeout=75,
        )


def separate_name(panel, work, stack, marker):
    unit, port = serve(stack, work, "echo")
    grant = authorize(panel, "systemd:" + unit, port)
    cert = root("cat", "/var/lib/" + unit.removesuffix(".service") + "/echo.crt")
    tls = ssl.create_default_context(cadata=cert)
    target = save(panel, draft("grant:" + grant, port, "", kind="sni", host=TCP, priority=0))

    def check():
        with (
            socket.create_connection((PUBLIC, 443), timeout=5) as conn,
            tls.wrap_socket(conn, server_hostname=TCP) as wrapped,
        ):
            assert wrapped.getpeercert(binary_form=True) == ssl.PEM_cert_to_DER_cert(cert)
            with wrapped.makefile("rb") as stream:
                assert stream.readline(256).decode().split() == [TCP, LOOPBACK]
            payload = os.urandom(16384)
            wrapped.sendall(payload)
            assert read_exact(wrapped, len(payload)) == payload

    with ThreadPoolExecutor(max_workers=1) as pool:
        connection = pool.submit(check)
        published_browser(panel, work, marker)
        connection.result()
    change(panel, {"op": "delete", "id": target})
    revoked(panel, grant)
    assert root("systemctl", "is-active", unit) == "active"
    print("ok  separate external SNI verified by a real TLS client on public TCP 443")


def failed_switch(panel):
    # Health succeeds on /ready. The requested root page is deliberately
    # unavailable, so only a real HTTPS probe of the new route can catch it.
    place(
        "unavailable.py",
        """#!/usr/bin/python3
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200 if self.path == '/ready' else 503)
        self.send_header('Content-Length', '0')
        self.end_headers()
    do_HEAD = do_GET
ThreadingHTTPServer(('127.0.0.1', int(os.environ['PORT'])), Site).serve_forever()
""",
    )
    broken = mutate(
        panel,
        "deploy",
        config={
            "project": "site",
            "instance": "broken",
            "method": "systemd",
            "source": "unavailable.py",
            "port": 25227,
            "health": "/ready",
        },
    )
    assert broken["runtime"]["running"]
    before = route(panel)
    review = panel.node(
        "traefik-plan",
        {
            "revision": info(panel)["revision"],
            "change": {"op": "save", "id": before["id"], "rule": before["rule"] | {"landing": "site:broken"}},
        },
    )
    assert review["target_address"] == before["target_address"] and not review["restart"]
    chosen = {k: review[k] for k in ("change", "revision", "plan", "expires")}
    refusal = mutate(panel, "traefik-apply", **chosen, confirm=True, expected=400)
    assert refusal["presentation"]["key"] == "server.node_routes.origin"
    assert route(panel) == before
    print("ok  failed private HTTPS check restored the previously selected website")


def scenario(work, kit, stack, managed):
    prepare(kit, work, managed)
    response = network(stack)
    archive = preflight()
    directory, tls, dns, log = stack.enter_context(authority(work, archive))
    stack.enter_context(broker(work, directory))
    panel = connect()
    assert not panel.node("proxy")["dashboard"]
    other = other_site(panel)
    siblings(other)
    markers = [secrets.token_hex(12), secrets.token_hex(12)]
    landing(panel, "first", markers[0])
    if managed:
        landing(panel, "second", markers[1])
        raw = deploy_ui(panel)
        first = browser(panel)
        owner = Owner(raw, work, True)
        configure(panel, owner, first["target_address"], True)
        grant = None
    else:
        owner, grant = external_rule(panel, stack, work)
    # The fixture owner just restarted 3x-ui. Discovery can briefly withdraw
    # the route during that operation. Observe its return without resending it.
    panel.node("services", {"refresh": True})
    target = eventually(lambda: route(panel), 45)["target_address"]
    snapshot = owner.verify(target)
    client(stack, work)

    def verify(marker):
        pid = running(panel, managed)
        assert owner.verify(target) == snapshot, "3x-ui settings or client list changed"
        assert route(panel)["target_address"] == target
        private_check(target, pid, marker, work, public_certificate(tls))
        exchange(work, marker, response)
        siblings(other)
        print(
            "ok  simultaneous trusted website and real VLESS exchange on one IP, SNI and TCP 443,"
            " verified private target, siblings and external port isolation"
        )

    verify(markers[0])
    leaf = public_certificate(tls)
    assert len(issued(log)) == 1 and dns.lookups > 0
    if not managed:
        separate_name(panel, work, stack, markers[0])
        failed_switch(panel)
        verify(markers[0])
        before = root("systemctl", "show", "arivo-traefik.service", "-p", "MainPID", "--value")
        root("systemctl", "stop", UNIT)
        try:

            def unavailable():
                state = info(panel)
                assert not next(g["reachable"] for g in state["grants"] if g["id"] == grant)
                rule = next(r for r in state["rules"] if r["source"] == "custom" and r["rule"]["host"] == HOST)
                assert rule["enabled"] and not rule["reachable"] and rule["target_address"] == target

            eventually(unavailable, 15)
            try:
                public_certificate(tls)
            except OSError:
                pass
            else:
                raise AssertionError("an unavailable Xray SNI reached an unrelated HTTPS site")
            # Observe past the service discovery debounce interval. The
            # gateway must keep serving other names during the outage.
            for _ in range(8):
                siblings(other)
                assert root("systemctl", "show", "arivo-traefik.service", "-p", "MainPID", "--value") == before
                time.sleep(0.5)
        finally:
            root("systemctl", "start", UNIT)
        eventually(lambda: running(panel, False), 30)
        verify(markers[0])
        assert root("systemctl", "show", "arivo-traefik.service", "-p", "MainPID", "--value") == before
        print("ok  Xray outage preserved the Traefik process and both other domains")
    if managed:
        before = root("systemctl", "show", "arivo-traefik.service", "-p", "MainPID", "--value")
        browser(panel, first)
        assert root("systemctl", "show", "arivo-traefik.service", "-p", "MainPID", "--value") == before
        verify(markers[1])
        # A release approved while the other endpoint is offline still
        # belongs to this rule. No reconfiguration of Xray is required.
        old_site = address(panel, "site:second")
        mutate(panel, "lifecycle", id=UI, action="stop")
        markers[1] = secrets.token_hex(12)
        landing(panel, "second", markers[1], replace=True)
        assert address(panel, "site:second")[0] != old_site[0]
        assert not next(r for r in info(panel)["rules"] if r["id"] == first["id"])["reachable"]
        siblings(other)
        mutate(panel, "lifecycle", id=UI, action="start")
        eventually(lambda: running(panel, True), 30)
        eventually(lambda: route(panel), 30)
        verify(markers[1])
        print("ok  the approved website release followed an offline 3x-ui without another route edit")
        recreate(panel, stack)
    else:
        previous = address(panel, "site:first")
        landing(panel, "first", markers[1], replace=True)
        assert address(panel, "site:first")[0] != previous[0]
    verify(markers[1])
    renew(leaf, tls, log)
    verify(markers[1])
    published_browser(panel, work, markers[1])
    current = route(panel)
    change(panel, {"op": "delete", "id": current["id"]})
    if grant:
        revoked(panel, grant)
        assert root("systemctl", "is-active", UNIT) == "active"
    running(panel, managed)
    siblings(other)
    print(
        "ok  "
        + ("managed" if managed else "external")
        + " 3x-ui scenario completed without changing VPN profile"
    )


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("external", "managed"):
        raise SystemExit("Pass external|managed and the directory of verified archives")
    require_guest()
    if (
        not __debug__
        or os.environ.get("ARIVO_LAB_VM") != "yes"
        or not socket.gethostname().startswith("arivo-lab-")
    ):
        raise SystemExit("Run in a fresh offline lab VM with assertions enabled")
    kit = Path(sys.argv[2]).resolve(strict=True)
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=Path.cwd()) as temp, ExitStack() as cleanup:
        scenario(Path(temp), kit, cleanup, sys.argv[1] == "managed")


if __name__ == "__main__":
    main()
