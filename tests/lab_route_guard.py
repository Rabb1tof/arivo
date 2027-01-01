"""Installed Traefik route grants in a disposable proxy guest only.

An offline lab can prepare the tiny UDP fixture on a matching Linux host with
python3 -B tests/lab_route_guard.py --build-echo <new-file>. Set ARIVO_TEST_ECHO
to that file in the guest. The hosted runner builds it in its own scratch space.
"""

import contextlib
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import uuid
from http.client import HTTPException
from pathlib import Path

from lab_proxy_wire import LOOPBACK, SITE, LocalHTTPS, eventually
from lab_services import mutate, require_guest, root

ECHO = r"""
#include <arpa/inet.h>
#include <errno.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc != 2 || strlen(argv[1]) > 32) return 1;
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in local = {.sin_family=AF_INET, .sin_port=htons(9200)};
    if (fd < 0 || bind(fd, (struct sockaddr *)&local, sizeof(local))) return 2;
    char buf[2048];
    size_t prefix = strlen(argv[1]);
    memcpy(buf, argv[1], prefix);
    for (;;) {
        struct sockaddr_in peer;
        socklen_t len = sizeof(peer);
        ssize_t n = recvfrom(fd, buf + prefix, sizeof(buf)-prefix, 0,
                             (struct sockaddr *)&peer, &len);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return 3;
        if (sendto(fd, buf, prefix + n, 0, (struct sockaddr *)&peer, len) < 0) return 4;
    }
}
"""

HTTP = r"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os, sys
if os.fork():
    sys.exit(os.wait()[1] != 0)
class Server(ThreadingHTTPServer):
    allow_reuse_port = True
class Endpoint(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def do_GET(self):
        if self.path.endswith('/forbidden'):
            self.server.forbidden += 1
        data = (str(self.server.forbidden) if self.path == '/count'
                else sys.argv[2] + ' ' + self.path).encode()
        self.send_response(200)
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)
with Server(('127.0.0.1', int(sys.argv[1])), Endpoint) as server:
    server.forbidden = 0
    server.serve_forever()
"""


def build_echo(binary):
    if os.path.lexists(binary):
        raise FileExistsError(binary)
    subprocess.run(
        ["cc", "-Wall", "-Wextra", "-Werror", "-static", "-O2", "-x", "c", "-", "-o", str(binary)],
        input=ECHO,
        text=True,
        check=True,
        timeout=30,
    )


def free(kind, avoid=0):
    for _ in range(12):
        with socket.socket(socket.AF_INET, kind) as s:
            s.bind(("0.0.0.0", 0))
            port = s.getsockname()[1]
            if port >= 32000 and port != avoid:
                return port
    raise AssertionError("No disposable high port available")


def info(panel):
    return panel.node("traefik-routes")


def change(panel, change, reject=False):
    result = panel.node(
        "traefik-plan", {"revision": info(panel)["revision"], "change": change}, expected=400 if reject else 200
    )
    if reject:
        if isinstance(reject, str):
            assert result["presentation"]["key"] == reject, result["presentation"]["key"]
        return
    assert result["change"] == change and not result["blocked"]
    approved = {name: result[name] for name in ("change", "revision", "plan", "expires")}
    receipt = mutate(panel, "traefik-apply", **approved, confirm=True)
    assert receipt["applied"] and receipt["revision"] != result["revision"]


def authorize(panel, target, port, protocol="tcp"):
    change(panel, {"op": "grant", "target": target, "protocol": protocol, "port": port})
    (grant,) = [
        g for g in info(panel)["grants"] if (g["target"], g["port"], g["protocol"]) == (target, port, protocol)
    ]
    assert grant["reachable"]
    assert not {"group", "executable", "listen", "container"}.intersection(grant)
    return grant["id"]


def worker(grant):
    private = json.loads(root("cat", "/var/lib/arivo-executor/route-grants.json"))
    port = private[grant]["listen"]
    assert isinstance(port, int) and 29000 <= port < 31000
    return f"arivo-route-guard@{port}.service"


def main_pid(unit):
    pid = int(root("systemctl", "show", "--property=MainPID", "--value", unit))
    assert pid > 1
    return pid


def route(panel, grant, port, kind="http", listen=0, previous=""):
    http = kind == "http"
    rule = {
        "kind": kind,
        "target": "grant:" + grant,
        "port": port,
        "listen": listen,
        "enabled": True,
        "host": SITE if http else "",
        "path": "/guard" if http else "",
        "strip": http,
        "priority": 50 if http else 0,
        "landing": "",
        "redirect": "",
    }
    change(panel, {"op": "save", "id": previous, "rule": rule})
    (entry,) = [
        r
        for r in info(panel)["rules"]
        if r["source"] == "custom" and r["rule"]["target"] == rule["target"] and r["rule"]["kind"] == kind
    ]
    assert entry["enabled"] and entry["reachable"]
    if previous:
        assert previous == entry["id"]
    return entry["id"]


def revoked(panel, grant):
    change(panel, {"op": "revoke", "id": grant})
    state = info(panel)
    assert not any(g["id"] == grant for g in state["grants"])
    assert not any(r["rule"]["target"] == "grant:" + grant for r in state["rules"] if r["source"] == "custom")


def units(stack, scratch, name, port):
    worker = scratch / "server.py"
    worker.write_text(HTTP)
    path = "/run/" + name + ".py"
    root("test", "!", "-e", path)
    root("install", "-m", "0644", str(worker), path)
    stack.callback(root, "unlink", path)
    stack.callback(root, "systemctl", "daemon-reload")
    names = []
    for marker in ["first", "foreign"]:
        unit = name + "-" + marker + ".service"
        file = scratch / unit
        file.write_text(
            "[Unit]\nDescription=Disposable private echo\n[Service]\nUser=nobody\n"
            "PrivateTmp=yes\nProtectSystem=strict\nNoNewPrivileges=yes\n"
            f"ExecStart=/usr/bin/python3 -I -B {path} {port} {marker}\n"
        )
        dest = "/etc/systemd/system/" + unit
        root("test", "!", "-e", dest)
        root("install", "-m", "0644", str(file), dest)
        stack.callback(root, "unlink", dest)
        names.append(unit)
    root("systemctl", "daemon-reload")
    stack.callback(root, "systemctl", "stop", *names)
    return names


def container(stack, scratch, name):
    binary = scratch / "echo"
    if os.environ.get("ARIVO_TEST_ECHO"):
        shutil.copyfile(os.environ["ARIVO_TEST_ECHO"], binary)
    else:
        build_echo(binary)
    binary.chmod(0o755)
    network = name + "-net"
    address = f"10.237.{uuid.uuid4().bytes[0]}."
    root("docker", "network", "create", "--internal", "--subnet", address + "0/28", network)
    stack.callback(root, "docker", "network", "rm", network)
    ids = set()

    def remove(identifier):
        if identifier in ids:
            root("docker", "rm", "-f", identifier)
            ids.remove(identifier)

    def start(marker):
        script = (
            '/bin/busybox mkdir /tmp/site; echo "$1" >/tmp/site/index.html; '
            'echo "$1" >/tmp/site/hello; '
            '/echo "$1" & echo "$!" > /tmp/udp.pid; '
            "exec /bin/busybox httpd -f -p 9100 -h /tmp/site"
        )
        identifier = root(
            "docker",
            "run",
            "--pull=never",
            "--init",
            "-d",
            "--name",
            name,
            "--network",
            network,
            "--ip",
            address + "3",
            "--expose",
            "9100/tcp",
            "--expose",
            "9200/udp",
            "--read-only",
            "--cap-drop=ALL",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid",
            "--security-opt=no-new-privileges",
            "--mount",
            f"type=bind,src={binary},dst=/echo,readonly",
            "arivo-test:local",
            "/bin/sh",
            "-ec",
            script,
            "echo-test",
            marker,
        )
        ids.add(identifier)
        stack.callback(remove, identifier)
        assert not root("docker", "port", identifier)

        def ready():
            assert root("docker", "inspect", "-f", "{{.State.Running}}", identifier) == "true"
            tables = root(
                "docker",
                "exec",
                identifier,
                "/bin/busybox",
                "cat",
                "/proc/net/tcp",
                "/proc/net/tcp6",
                "/proc/net/udp",
            )
            assert f":{9100:04X} " in tables and f":{9200:04X} " in tables

        eventually(ready)
        return identifier

    def replace_in_namespace(initial):
        # Leave the HTTP server and original network namespace up. An
        # unrelated container joins it and attempts to take the UDP port.
        root("docker", "exec", initial, "/bin/sh", "-ec", 'kill -TERM "$(/bin/busybox cat /tmp/udp.pid)"')

        # An active relay holds the old binding until the next owner check.
        # Observe its release before starting the replacement.
        def detached():
            assert f":{9200:04X} " not in root(
                "docker", "exec", initial, "/bin/busybox", "cat", "/proc/net/udp"
            )

        eventually(detached)
        shared = root(
            "docker",
            "run",
            "--pull=never",
            "--init",
            "-d",
            "--network",
            "container:" + initial,
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--mount",
            f"type=bind,src={binary},dst=/echo,readonly",
            "arivo-test:local",
            "/echo",
            "foreign",
        )
        ids.add(shared)
        stack.callback(remove, shared)

        def rebound():
            assert root("docker", "inspect", "-f", "{{.State.Running}}", shared) == "true"
            assert f":{9200:04X} " in root("docker", "exec", initial, "/bin/busybox", "cat", "/proc/net/udp")

        eventually(rebound)
        return shared

    return start, remove, replace_in_namespace


def exchange_udp(client, port, expected):
    client.settimeout(1.5)
    for _ in range(2):
        payload = os.urandom(96)
        client.sendto(payload, (LOOPBACK, port))
        try:
            reply, _ = client.recvfrom(1024)
        except TimeoutError:
            if expected is None:
                return
            raise
        assert expected is not None and reply == expected + payload


def check_udp_worker(unit, client, port):
    # A successful executor preview does not exercise the worker's own
    # systemd sandbox. Report only fixed health flags, never unit names,
    # container metadata, socket addresses or journal contents.
    def health():
        try:
            report = subprocess.run(
                [
                    "sudo",
                    "-n",
                    "systemctl",
                    "show",
                    unit,
                    "--property=ActiveState,Result,NRestarts,ExecMainStatus,SystemCallFilter",
                ],
                capture_output=True,
                text=True,
                timeout=10,
                check=True,
            )
        except subprocess.SubprocessError:
            raise AssertionError("Unable to read UDP worker health") from None
        status = dict(line.split("=", 1) for line in report.stdout.splitlines() if "=" in line)
        deny = status.get("SystemCallFilter", "")
        return {
            "active": status.get("ActiveState") == "active",
            "no_restarts": status.get("NRestarts") == "0",
            "sigsys": status.get("Result") in ("signal", "core-dump")
            and status.get("ExecMainStatus") == str(signal.SIGSYS.value),
            "pidfd_denied": deny.startswith("~") and "pidfd_getfd" in deny[1:].split(),
        }

    try:
        eventually(lambda: exchange_udp(client, port, b"original"))
        status = health()
        assert status["active"] and status["no_restarts"] and not status["pidfd_denied"], status
    except OSError:
        raise AssertionError(("UDP exchange failed", health())) from None


def exercise_guard(panel, gateway, project):
    require_guest()
    if not __debug__ or not (
        os.environ.get("ARIVO_LAB_VM") == "yes" or os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    ):
        raise SystemExit("Use the disposable Traefik lab with assertions enabled")
    assert panel.node("proxy")["engine"] == "traefik"
    assert info(panel)["external_enabled"]
    service = "arivo-traefik.service"
    file = "/etc/systemd/system/" + service
    original_unit = root("sha256sum", file)

    def check_guard(expected):
        assert ("check-route-guards" in root("cat", file)) == expected
        assert root("systemctl", "show", service, "-p", "NeedDaemonReload", "--value") == "no"
        assert (root("sha256sum", file) != original_unit) == expected

    check_guard(False)
    name = "guard-" + uuid.uuid4().hex[:12]
    port = free(socket.SOCK_STREAM)
    with tempfile.TemporaryDirectory() as work, contextlib.ExitStack() as cleanup:
        folder = Path(work)
        first, other = units(cleanup, folder, name, port)
        native, docker = "systemd:" + first, "docker:" + name
        start, remove, replace_in_namespace = container(cleanup, folder, name)
        initial = start("original")

        def listeners(count):
            lines = root("ss", "-H", "-ltn", "sport", "=", ":" + str(port)).splitlines()
            assert len(lines) == count

        def remaining():
            for grant in info(panel)["grants"]:
                if grant["target"] in (native, docker):
                    revoked(panel, grant["id"])

        cleanup.callback(remaining)
        root("systemctl", "start", first, other)
        eventually(lambda: listeners(2))
        for target, protocol, destination in [
            (native, "tcp", port),
            (docker, "tcp", 9200),
            (docker, "udp", 9100),
            ("systemd:arivo.service", "tcp", 8731),
        ]:
            change(panel, {"op": "grant", "target": target, "protocol": protocol, "port": destination}, True)
        root("systemctl", "stop", other)
        eventually(lambda: listeners(1))
        preview = panel.node(
            "traefik-plan",
            {
                "revision": info(panel)["revision"],
                "change": {"op": "grant", "target": native, "protocol": "tcp", "port": port},
            },
        )
        root("systemctl", "stop", first)
        root("systemctl", "start", other)
        eventually(lambda: listeners(1))
        stale = {key: preview[key] for key in ("change", "revision", "plan", "expires")}
        mutate(panel, "traefik-apply", **stale, confirm=True, expected=400)
        assert not any(g["target"] == native for g in info(panel)["grants"])
        root("systemctl", "stop", other)
        root("systemctl", "start", first)
        eventually(lambda: listeners(1))
        a = authorize(panel, native, port)
        unit = worker(a)
        original_pid = main_pid(unit)
        b = authorize(panel, docker, 9100)
        c = authorize(panel, docker, 9200, "udp")
        assert main_pid(unit) == original_pid
        for target in [native, docker]:
            services = panel.node("services", {"refresh": True})["items"]
            item = next(row for row in services if row["id"] == target)
            assert not item["manage"] and not item["restart"]
            mutate(panel, "service-control", id=target, action="stop", expected=400)

        web = route(panel, a, port)
        check_guard(True)

        def web_response(body):
            assert gateway.request(SITE, "/guard/hello")[1] == body

        eventually(lambda: web_response(b"first /hello"))
        root("systemctl", "stop", unit)
        reservation = unit.replace(".service", ".socket")
        # A persistent private target could indirectly stop its socket
        # even if direct systemctl stop is refused.
        assert (
            root("systemctl", "show", unit.replace(".service", ".target"), "-p", "LoadState", "--value")
            == "not-found"
        )
        denied = subprocess.run(
            ["sudo", "-n", "systemctl", "stop", reservation], capture_output=True, timeout=15, check=False
        )
        assert denied.returncode != 0
        assert root("systemctl", "is-active", reservation) == "active"
        gateway.panel()
        gateway.site()
        eventually(lambda: web_response(b"first /hello"))
        assert main_pid(unit) != original_pid

        root("systemctl", "stop", first)
        root("systemctl", "start", other)
        eventually(lambda: listeners(1))

        def no_foreign():
            with contextlib.closing(LocalHTTPS(SITE, context=gateway.tls)) as conn:
                try:
                    conn.request("GET", "/guard/forbidden")
                    reply = conn.getresponse()
                    assert reply.status >= 400 and b"foreign" not in reply.read()
                except (OSError, HTTPException):
                    pass
            assert gateway.request(LOOPBACK, "/count", port=port)[1] == b"0"

        no_foreign()
        assert not next(g["reachable"] for g in info(panel)["grants"] if g["id"] == a)

        # Discovery must retain a deny route so the app at / never receives
        # this prefix. Refresh only inventory, never retry a route mutation.
        def guarded(active):
            saved = json.loads(root("cat", "/var/lib/arivo-executor/routes.json"))
            assert saved["@node:" + web]["enabled"] is active

        panel.node("services", {"refresh": True})
        eventually(lambda: guarded(False), 35)
        no_foreign()
        root("systemctl", "stop", other)
        root("systemctl", "start", first)
        eventually(lambda: listeners(1))
        panel.node("services", {"refresh": True})
        eventually(lambda: guarded(True), 35)
        eventually(lambda: web_response(b"first /hello"))
        route(panel, b, 9100, previous=web)
        eventually(lambda: web_response(b"original\n"))
        change(panel, {"op": "delete", "id": web})
        check_guard(False)
        assert not any(r["id"] == web for r in info(panel)["rules"])
        route(panel, a, port)
        eventually(lambda: web_response(b"first /hello"))
        assert root("systemctl", "is-active", first) == "active"
        retained = worker(b)
        active = main_pid(retained)
        revoked(panel, a)
        assert main_pid(retained) == active
        assert root("systemctl", "is-active", first) == "active"
        assert gateway.request(LOOPBACK, "/hello", port=port)[1] == b"first /hello"
        assert b"first /hello" not in gateway.request(SITE, "/guard/hello")[1]
        tcp = free(socket.SOCK_STREAM)
        udp = free(socket.SOCK_DGRAM, avoid=tcp)
        route(panel, b, 9100, "tcp", tcp)
        udp_rule = route(panel, c, 9200, "udp", udp)
        check_guard(True)

        def docker_response():
            assert gateway.request(LOOPBACK, "/", port=tcp)[1].strip() == b"original"

        eventually(docker_response)
        active_peer = cleanup.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        check_udp_worker(worker(c), active_peer, udp)
        gateway.panel()
        gateway_pid = main_pid("arivo-traefik.service")
        shared = replace_in_namespace(initial)
        exchange_udp(active_peer, udp, None)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as new_peer:
            exchange_udp(new_peer, udp, None)
        assert not next(g["reachable"] for g in info(panel)["grants"] if g["id"] == c)
        eventually(docker_response)
        assert main_pid("arivo-traefik.service") == gateway_pid
        gateway.panel()
        gateway.site()
        remove(shared)
        remove(initial)
        replacement = start("replacement")
        assert replacement != initial
        assert not any(g["reachable"] for g in info(panel)["grants"] if g["id"] in (b, c))
        exchange_udp(active_peer, udp, None)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as new_peer:
            exchange_udp(new_peer, udp, None)
        try:
            answer = gateway.request(LOOPBACK, "/", port=tcp)
        except (OSError, HTTPException):
            pass
        else:
            raise AssertionError(("Reassigned container received a request", answer[0].get("Content-Length")))
        # Revocation must also work before discovery has withdrawn the
        # other relay under a newly restricted local policy.
        retained_pid = main_pid(worker(c))
        try:
            root("arivo", "settings", "--disable", "route-targets")
            state = info(panel)
            assert state["network_enabled"] and not state["external_enabled"]
            try:
                revoked(panel, b)
            except AssertionError as error:
                # Discovery can commit the local policy withdrawal before
                # review. Only this explicit stale-revision refusal allows a
                # fresh review after verifying that neither grant was revoked.
                if not error.args or error.args[0] not in (
                    ("nodes/local/" + action, 400, 200, "Rules or services changed. Review the changes again.")
                    for action in ("traefik-plan", "traefik-apply")
                ):
                    raise
                current = info(panel)
                assert current["revision"] != state["revision"] and not current["external_enabled"]
                assert {b, c} <= {entry["id"] for entry in current["grants"]}
                paused = json.loads(root("cat", "/var/lib/arivo-executor/routes.json"))
                assert not paused["@node:" + udp_rule]["enabled"]
                revoked(panel, b)
            assert main_pid(worker(c)) == retained_pid
            saved = json.loads(root("cat", "/var/lib/arivo-executor/routes.json"))["@node:" + udp_rule]
            assert not saved["enabled"] and saved["editor"]["spec"]["enabled"]
            assert saved["editor"]["spec"]["target"] == "grant:" + c
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
                probe.bind((LOOPBACK, udp))
            gateway.panel()
            gateway.site()
            revoked(panel, c)
        finally:
            root("arivo", "settings", "--enable", "route-targets")
        check_guard(False)
        assert root("docker", "inspect", "-f", "{{.State.Running}}", replacement) == "true"
        gateway.panel()
        gateway.site()
        print(
            "ok  external grants preserve service permissions and reject a shared listener, "
            "a foreign service, a UDP replacement in the same namespace and a recycled Docker name and IP"
        )


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] != "--build-echo":
        raise SystemExit("Use --build-echo <new-file> or import exercise_guard from the installed lab")
    build_echo(Path(sys.argv[2]))
