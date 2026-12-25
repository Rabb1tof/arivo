#!/usr/bin/python3
"""Optional 3x-ui and Xray integration in a loopback-only systemd namespace.

The guest's Arivo routes terminate at three unprivileged byte relays. Unix
sockets cross the namespace boundary. Only the test supervisor can bind :443.
No executable is fetched, installed globally or run with administrator rights.
"""

import base64
import contextlib
import http.client
import http.server
import json
import os
import re
import secrets
import select
import shutil
import socket
import socketserver
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from collections import Counter
from pathlib import Path

LOCAL = "127.0.0.1"
SNI, UI, SUB = "reality.proxy.test", "ui.proxy.test", "sub.proxy.test"
WEB, LINKS, XRAY, CLIENT, ORIGIN, PAYLOAD = range(25001, 25007)
BASE = "/fixture/"


def note(stage, **numeric):
    """Keep process output, paths, request data, tokens and credentials private."""
    assert all(isinstance(value, (int, float)) for value in numeric.values())
    print("reality_lab", stage, json.dumps(numeric, sort_keys=True), file=sys.stderr, flush=True)


class Relay(socketserver.BaseRequestHandler):
    """Forward only between one fixed loopback port and one filesystem socket."""

    def handle(self):
        counts = self.server.counts
        counts["opened"] += 1
        destination = self.server.destination
        family = socket.AF_INET if isinstance(destination, tuple) else socket.AF_UNIX
        with socket.socket(family) as peer:
            peer.settimeout(8)
            self.request.settimeout(8)
            try:
                peer.connect(destination)
                counts["connected"] += 1
                peers = {self.request: peer, peer: self.request}
                while peers:
                    ready = select.select(list(peers), [], [], 30)[0]
                    if not ready:
                        return
                    for stream in ready:
                        chunk = stream.recv(65536)
                        if chunk:
                            peers[stream].sendall(chunk)
                            counts["forward" if stream is self.request else "reply"] += len(chunk)
                        else:
                            peers.pop(stream).shutdown(socket.SHUT_WR)
            except OSError:
                # Health probes and the deliberate server outage close early.
                counts["closed_early"] += 1
                return


@contextlib.contextmanager
def relay(address, destination):
    tcp = isinstance(address, tuple)
    cls = socketserver.ThreadingTCPServer if tcp else socketserver.ThreadingUnixStreamServer
    with cls(address, Relay) as server:
        server.daemon_threads = True
        server.destination = destination
        server.counts = Counter()
        if not tcp:
            os.chmod(address, 0o600)
        thread = threading.Thread(target=server.serve_forever, args=(0.1,), daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(3)
            if not tcp:
                os.unlink(address)


def wait_listener(port, process):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"fixture process stopped before :{port}")
        # A TCP connect to a tunnel is itself a connection attempt upstream.
        # Do not let readiness probes start an unauthenticated REALITY session.
        if any(row.split()[3] == f"{LOCAL}:{port}" for row in output("ss", "-H", "-ltn").splitlines()):
            return
        time.sleep(0.15)
    raise TimeoutError(f"no listener on :{port}")


def command(*args):
    # Drop the single capability used by the supervisor to listen on loopback:443.
    return ["/usr/bin/setpriv", "--inh-caps=-all", "--ambient-caps=-all", "--no-new-privs", *args]


def output(*args):
    return subprocess.check_output(command(*args), text=True, timeout=30, stdin=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL)


def summarize(stream, counts):
    # Match only known categories. No part of a child log line is ever printed.
    markers = {
        b"failed to dial": "dial_failed", b"refused": "refused", b"timeout": "timed_out",
        b"invalid connection": "invalid_connection", b"handshake": "handshake",
        b"failed to process": "process_error", b"x509:": "certificate",
        b"server name mismatch": "wrong_sni", b"invalid user": "invalid_user",
        b"received real certificate": "fallback", b"accepted": "accepted",
        b"tunneling request": "tunnel", b"taking detour": "detour",
        b"opening connection": "open", b"failed to find": "missing",
        b"failed to read": "read_error", b"failed to write": "write_error",
        b"denied": "denied", b"rejected": "rejected", b"blocked": "blocked",
        b"failed to decode": "decode_error", b"failed to encode": "encode_error",
        b"retry": "retry", b"invalid request": "bad_request", b"unreachable": "unreachable",
        b"unexpected eof": "eof", b"panic:": "panic",
    }
    with stream:
        for line in stream:
            data = line.lower()
            counts["lines"] += 1
            for pattern, category in markers.items():
                if pattern in data:
                    counts[category] += 1


def launch(stack, port, *args, counts=None, env=None):
    process = subprocess.Popen(command(*args), stdin=subprocess.DEVNULL, env=env,
                               stdout=subprocess.DEVNULL if counts is None else subprocess.PIPE,
                               stderr=subprocess.STDOUT)
    if counts is not None:
        threading.Thread(target=summarize, args=(process.stdout, counts), daemon=True).start()

    def stop():
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(5)

    stack.callback(stop)
    wait_listener(port, process)
    status = Path(f"/proc/{process.pid}/status").read_text()
    assert int(status.split("CapEff:")[1].split()[0], 16) == 0
    return process


def request(port, path, *, host=None, ctx=None, data=None, headers=None, timeout=8):
    if ctx:
        conn = http.client.HTTPSConnection(host, context=ctx)
        with socket.create_connection((LOCAL, port), timeout=8) as sock:
            conn.sock = ctx.wrap_socket(sock, server_hostname=host)
    else:
        conn = http.client.HTTPConnection(LOCAL, port, timeout=timeout)
    with contextlib.closing(conn):
        conn.request("GET" if data is None else "POST", path, body=data, headers=headers or {})
        response = conn.getresponse()
        assert response.status == 200, response.status
        return response.read()


def start_ui(stack, kit, work):
    ui = kit / "x-ui" / "x-ui"
    assert "3.13.0" in output(ui, "-v")
    shutil.copytree(kit / "x-ui" / "bin", work / "bin")
    os.environ.update(XUI_BIN_FOLDER=str(work / "bin"), XUI_DB_FOLDER=str(work),
                      XUI_DB_TYPE="sqlite", XUI_LOG_FOLDER=str(work / "logs"))
    settings = output(ui, "setting", "-webBasePath", BASE, "-listenIP", LOCAL,
                      "-port", str(WEB), "-getApiToken")
    token = re.search(r"(?m)^apiToken:\s*(\S+)", settings)
    assert token, "3x-ui test token not created"
    # 3x-ui has no CLI flags for the separate subscription listener. Configure
    # only our brand-new SQLite database, before starting its HTTP server.
    db, = work.glob("*.db")
    with contextlib.closing(sqlite3.connect(db)) as conn, conn:
        for key, value in {"subEnable": "true", "subListen": LOCAL, "subPort": str(LINKS),
                           "subPath": "/sub/", "subEncrypt": "false"}.items():
            conn.execute("DELETE FROM settings WHERE key=?", (key,))
            conn.execute("INSERT INTO settings (key, value) VALUES (?, ?)", (key, value))
    process = launch(stack, WEB, ui)
    wait_listener(LINKS, process)
    client, sub = str(uuid.uuid4()), secrets.token_hex(8)
    profile = {
        "protocol": "vless", "enable": True, "listen": LOCAL, "port": 25007,
        "remark": "local-check", "tag": "inbound-25007",
        "settings": json.dumps({"decryption": "none", "clients": [
            {"id": client, "email": "lab-only", "enable": True, "subId": sub}]}),
        "streamSettings": json.dumps({"network": "tcp", "security": "none"}),
        "sniffing": json.dumps({"enabled": False}),
    }
    data = request(WEB, BASE + "panel/api/inbounds/add", data=json.dumps(profile),
                   headers={"Authorization": "Bearer " + token.group(1), "Content-Type": "application/json"})
    assert json.loads(data)["success"], "3x-ui declined the loopback subscription"
    return "/sub/" + sub, client


class Payload(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.server.headers_received = True
        if self.path != "/check" or self.headers.get("Content-Length") != "8192":
            self.send_error(400)
            return
        received = bytearray()
        while len(received) < 8192:
            piece = self.rfile.read1(8192 - len(received))
            if not piece:
                return
            received.extend(piece)
            self.server.payload_bytes = len(received)
        self.server.received = bytes(received)
        self.send_response(200)
        self.send_header("Content-Length", "8192")
        self.end_headers()
        self.wfile.write(self.server.received)


class Destination(socketserver.BaseRequestHandler):
    """Allow concurrent target probes while another TLS connection is idle."""

    def handle(self):
        self.request.settimeout(15)
        counts = self.server.counts
        counts["opened"] += 1
        try:
            with self.server.tls.wrap_socket(self.request, server_side=True) as conn:
                counts["tls"] += 1
                if conn.selected_alpn_protocol() == "h2":
                    counts["h2"] += 1
                    # The target probes inspect the initial HTTP/2 SETTINGS frame.
                    conn.sendall(b"\x00\x00\x00\x04\x00\x00\x00\x00\x00")
                    conn.recv(4096)
                elif conn.recv(4096).startswith(b"GET / "):
                    counts["http"] += 1
                    conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nsite")
        except OSError:
            # The normal REALITY transport can close its target after ServerHello.
            counts["closed_early"] += 1


def start_reality(stack, kit, reports):
    xray = kit / "xray"
    assert "26.12.22" in output(xray, "version")
    output("openssl", "req", "-x509", "-nodes", "-days", "1", "-newkey", "ec",
           "-pkeyopt", "ec_paramgen_curve:prime256v1", "-subj", "/CN=" + SNI,
           "-addext", "subjectAltName=DNS:" + SNI, "-out", "site.crt", "-keyout", "site.key")
    origin = stack.enter_context(socketserver.ThreadingTCPServer((LOCAL, ORIGIN), Destination))
    origin.daemon_threads = True
    origin.counts = reports["destination"]
    origin.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    origin.tls.minimum_version = ssl.TLSVersion.TLSv1_3
    origin.tls.set_alpn_protocols(["h2", "http/1.1"])
    origin.tls.load_cert_chain("site.crt", "site.key")
    threading.Thread(target=origin.serve_forever, daemon=True).start()
    stack.callback(origin.shutdown)
    assert request(ORIGIN, "/", host=SNI, ctx=ssl.create_default_context(cafile="site.crt")) == b"site"
    note("local_tls_ready")
    keys = dict(line.split(": ", 1) for line in output(xray, "x25519").splitlines() if ": " in line)
    short_id, identity = secrets.token_hex(8), str(uuid.uuid4())
    stream = {"network": "raw", "security": "reality"}
    server = {
        "inbounds": [{
            "listen": LOCAL, "port": XRAY, "protocol": "vless",
            "settings": {"users": [{"id": identity}], "decryption": "none"},
            "streamSettings": stream | {"realitySettings": {
                "target": f"{LOCAL}:{ORIGIN}", "serverNames": [SNI],
                "privateKey": keys["PrivateKey"], "shortIds": [short_id],
            }},
        }],
        # Xray 26.12.22 filters the rewritten destination too. Permit only this
        # namespace's single TCP echo endpoint and explicitly deny everything else.
        "outbounds": [{"protocol": "freedom", "settings": {
            "redirect": f"{LOCAL}:{PAYLOAD}",
            "firewall": [
                {"action": "allow", "network": "tcp", "ip": [f"{LOCAL}/32"], "port": PAYLOAD},
                {"action": "block"},
            ],
        }}],
    }
    client = {
        "inbounds": [{"listen": LOCAL, "port": CLIENT, "protocol": "tunnel",
                      "settings": {"address": LOCAL, "port": PAYLOAD, "network": "tcp"}}],
        "outbounds": [{
            "protocol": "vless",
            "settings": {"address": LOCAL, "port": 443, "id": identity, "encryption": "none"},
            "streamSettings": stream | {"realitySettings": {
                "serverName": SNI, "shortId": short_id, "fingerprint": "chrome",
                "password": keys["Password (PublicKey)"],
            }},
        }],
    }
    for name, config in (("server.json", server), ("client.json", client)):
        config["log"] = {"loglevel": "debug"}
        Path(name).write_text(json.dumps(config))
        output(xray, "run", "-test", "-c", name)
    note("configs_valid")
    running = launch(stack, XRAY, xray, "run", "-c", "server.json", counts=reports["server"],
                     env=os.environ | {"SSL_CERT_FILE": str(Path("site.crt").resolve())})
    launch(stack, CLIENT, xray, "run", "-c", "client.json", counts=reports["client"])
    note("xray_pair_listening")
    return running


def websites(ctx, subscription, client):
    def get(host, path):
        return request(443, path, host=host, ctx=ctx, headers={"User-Agent": "curl/8.0"})

    assert b"/app.js" in get("panel.proxy.test", "/")
    assert get("app.proxy.test", "/load") == b"x" * 8192
    assert get("stack.proxy.test", "/api/v2").strip() == b"v2"
    assert b"<html" in get(UI, BASE).lower()
    links = get(SUB, subscription).strip()
    if not links.startswith(b"vless://"):
        links = base64.b64decode(links + b"===")
    assert ("vless://" + client + "@").encode() in links


def isolated(kit, host_socket=None):
    assert os.geteuid() != 0 and {name for _, name in socket.if_nameindex()} == {"lo"}
    private = Path(os.environ["RUNTIME_DIRECTORY"])
    os.umask(0o077)
    with contextlib.ExitStack() as stack:
        work = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        os.chdir(work)
        os.environ.update(HOME=str(work), GODEBUG="netdns=go")
        entry = stack.enter_context(relay((LOCAL, 443), host_socket or (LOCAL, XRAY)))
        reports = {"entry": entry.counts, "client": Counter(), "server": Counter(), "destination": Counter()}
        if host_socket:
            for name, port in (("ui", WEB), ("sub", LINKS), ("reality", XRAY)):
                bridge = stack.enter_context(relay(str(private / name), (LOCAL, port)))
                if name == "reality":
                    reports["sni_backend"] = bridge.counts
        payload = stack.enter_context(http.server.ThreadingHTTPServer((LOCAL, PAYLOAD), Payload))
        payload.received = None
        payload.headers_received = False
        payload.payload_bytes = 0
        threading.Thread(target=payload.serve_forever, daemon=True).start()
        stack.callback(payload.shutdown)
        if host_socket:
            subscription, client = start_ui(stack, kit, work)
            note("ui_and_subscription_ready")
        server = start_reality(stack, kit, reports)
        for row in output("ss", "-H", "-ltun").splitlines():
            assert row.split()[4].startswith(("127.0.0.1:", "[::1]:")), "unexpected listener"
        if host_socket:
            print("ready", flush=True)
            ctx = ssl.create_default_context(cadata=json.loads(sys.stdin.readline()))
            websites(ctx, subscription, client)
            note("five_https_routes_ready")
        baseline = {label: values.copy() for label, values in reports.items()}
        body = secrets.token_bytes(8192)
        start = time.monotonic()
        try:
            assert request(CLIENT, "/check", data=body, timeout=25) == body and payload.received == body
        finally:
            for label, values in reports.items():
                note(label, **(values.copy() - baseline[label]))
            note("transfer", headers=payload.headers_received, received=payload.payload_bytes,
                 elapsed_ms=round((time.monotonic() - start) * 1000))
        if host_socket:
            print("delivered", flush=True)
            assert sys.stdin.readline().strip() == "stop"
        server.terminate()
        server.wait(10)
        payload.received = None
        payload.headers_received = False
        try:
            request(CLIENT, "/check", data=secrets.token_bytes(8192))
        except (OSError, http.client.HTTPException):
            pass
        else:
            raise AssertionError("traffic bypassed stopped Xray")
        assert payload.received is None and not payload.headers_received
        note("stopped_server_blocked_transfer")
        if host_socket:
            websites(ctx, subscription, client)
            print("isolated", flush=True)
            assert sys.stdin.readline().strip() == "exit"
        else:
            print("ok  isolated Xray REALITY pair exchanged 8192 random bytes and rejected a second request after stop")


def expect(process, message, timeout=90):
    if not select.select([process.stdout], [], [], timeout)[0]:
        raise TimeoutError("Xray lab did not reach " + message)
    line = process.stdout.readline().strip()
    if line != message:
        raise RuntimeError(f"Xray lab expected {message}, got {line or 'EOF'}")


@contextlib.contextmanager
def namespace(kit_path):
    from lab_services import require_guest, root

    require_guest()
    assert os.environ.get("ARIVO_LAB_VM") == "yes" or os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    kit = Path(kit_path).resolve(strict=True)
    assert os.uname().machine == "x86_64"
    assert not str(kit).startswith(("/home/", "/tmp/", "/root/"))
    assert os.access(kit / "xray", os.X_OK)
    unit = "arivo-xlab-" + secrets.token_hex(6)
    folder = Path(root("mktemp", "-d", "/run/arivo-probe-XXXXXXXX"))
    with contextlib.ExitStack() as stack:
        stack.callback(root, "rmdir", str(folder))
        root("chown", str(os.getuid()), str(folder))
        folder.chmod(0o711)
        helper = folder / "test.py"
        script = Path(__file__).read_text()
        helper.write_text(script)
        helper.chmod(0o644)
        stack.callback(helper.unlink)
        properties = [
            "DynamicUser=yes", "PrivateNetwork=yes", "PrivateTmp=yes", "PrivateDevices=yes",
            "ProtectHome=yes", "ProtectSystem=strict", "NoNewPrivileges=yes", "UMask=0077",
            "RuntimeDirectory=" + unit, "RuntimeDirectoryMode=0711", "TimeoutStopSec=10",
            "RuntimeMaxSec=300", "LimitCORE=0", "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK",
            "InaccessiblePaths=-/etc/x-ui -/etc/default/x-ui -/run/docker.sock -/run/dbus -/run/systemd/resolve",
            "CapabilityBoundingSet=CAP_NET_BIND_SERVICE", "AmbientCapabilities=CAP_NET_BIND_SERVICE",
        ]
        cmd = ["sudo", "-n", "systemd-run", "--quiet", "--collect", "--wait", "--pipe",
               "--unit=" + unit, *("--property=" + p for p in properties),
               "/usr/bin/python3", "-I", "-u", str(helper), "--isolated", str(kit)]
        yield unit, folder, cmd


def exercise_reality(panel, gateway, project, kit_path):
    """Run after the regular Traefik sites exist, before adding generic TCP rules."""
    from lab_deploy import place
    from lab_domains import free_port
    from lab_proxy_wire import HTTPS, eventually
    from lab_services import mutate, root

    assert panel.node("proxy")["engine"] == "traefik"
    for path in ("x-ui/x-ui", "x-ui/bin/xray-linux-amd64"):
        assert os.access(Path(kit_path) / path, os.X_OK), path
    source = project + "-relay.py"
    apps = []
    saved = False

    def permit(path, group):
        # Only the intended local peer may open each private socket.
        assert group not in ("0", "root")
        root("chgrp", group, path)
        root("chmod", "0660", path)

    with namespace(kit_path) as (unit, folder, cmd), contextlib.ExitStack() as stack:
        place(source, Path(__file__).read_text())
        stack.callback(root, "unlink", "/srv/arivo/sources/" + source)
        gateway_socket = str(folder / "gateway")
        stack.enter_context(relay(gateway_socket, (LOCAL, HTTPS)))
        with subprocess.Popen([*cmd, gateway_socket], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
            try:
                expect(child, "ready", 120)
                permit(gateway_socket, root("stat", "-c", "%g", "/run/" + unit))
                for name, domain in (("ui", UI), ("sub", SUB), ("reality", None)):
                    address = f"/run/{unit}/{name}"
                    config = dict(project=project, instance=name, method="systemd", source=source,
                                  port=free_port(), env={"LAB_RELAY": address})
                    apps.append(mutate(panel, "deploy", config=config))
                    service = apps[-1]["runtime"]["primary"].removeprefix("systemd:")
                    permit(address, service.removesuffix(".service"))
                    if domain:
                        mutate(panel, "bind-domains", id=apps[-1]["id"], domains=[domain])
                rule = dict(host=SNI, kind="tcp", target=apps[-1]["id"], port=apps[-1]["port"],
                            enabled=True, previous="")
                mutate(panel, "route-save", **rule)
                saved = True
                assert mutate(panel, "route-check", host=SNI)["reachable"]
                eventually(lambda: gateway.request(UI, BASE))
                child.stdin.write(json.dumps(ssl.DER_cert_to_PEM_cert(gateway.ca)) + "\n")
                child.stdin.flush()
                expect(child, "delivered")
                print("ok  Xray 26.12.22 REALITY exchanged 8192 random bytes via shared loopback:443")
                print("ok  3x-ui 3.13.0 login page and generated subscription, Arivo panel and two sites")
                child.stdin.write("stop\n")
                child.stdin.flush()
                expect(child, "isolated")
                print("ok  stopped Xray lost data path, all HTTPS routes still functional on :443")
                child.stdin.write("exit\n")
                child.stdin.flush()
                assert child.wait(25) == 0
            finally:
                if child.poll() is None:
                    subprocess.run(["sudo", "-n", "systemctl", "stop", unit], check=False, timeout=25)
                if saved:
                    mutate(panel, "route-delete", host=SNI)
                for app in reversed(apps):
                    mutate(panel, "lifecycle", id=app["id"], action="stop")
                    mutate(panel, "lifecycle", id=app["id"], action="remove")


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0:
        raise SystemExit("Use the disposable guest harness")
    if len(sys.argv) == 3 and sys.argv[1] == "--self-check":
        with namespace(sys.argv[2]) as (unit, _, cmd):
            try:
                subprocess.run(cmd, check=True, timeout=120)
            except subprocess.TimeoutExpired:
                subprocess.run(["sudo", "-n", "systemctl", "stop", unit], check=False, timeout=25)
                raise
    elif len(sys.argv) in (3, 4) and sys.argv[1] == "--isolated":
        try:
            isolated(Path(sys.argv[2]), *sys.argv[3:])
        except Exception as error:
            # Only stage and line numbers. Never log client profiles, returned
            # subscriptions, keys, API tokens, passwords or subprocess output.
            import traceback

            frames = [(frame.name, frame.lineno) for frame in traceback.extract_tb(error.__traceback__)
                      if frame.filename == __file__]
            print(type(error).__name__, frames, flush=True)
            sys.exit(1)
    elif os.environ.get("LAB_RELAY"):
        with relay((LOCAL, int(os.environ["PORT"])), os.environ["LAB_RELAY"]):
            threading.Event().wait()
    else:
        raise SystemExit("Use ARIVO_PROXY_REALITY_DIR with tests/ci_proxy.sh traefik")
