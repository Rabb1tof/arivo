"""Installed template flows for a disposable GitHub runner. Never replace the host's DNS."""
import base64
from contextlib import contextmanager, ExitStack
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import uuid
from urllib import request

from lab_domains import free_port
from lab_remove_instance import projects, remove, key
from lab_services import connect, root, mutate
from network_clients import QUERY, eventually, private_network, register, registered


def docker(*args, timeout=220, stdin=None):
    result = subprocess.run(["sudo", "-n", "docker", *args], timeout=timeout, capture_output=True,
                            input=stdin.encode() if stdin is not None else None)
    if result.returncode:
        raise RuntimeError("Docker failed on " + args[0])
    return result.stdout.decode().strip()


def deploy(panel, cfg, edit=False):
    revision = {}
    if edit:
        revision["expected_config"] = projects(panel)[cfg["project"]+":"+cfg["instance"]]["config_version"]
    preview = mutate(panel, "preview", config=cfg, edit=edit, **revision)
    return mutate(panel, "deploy", config=cfg, edit=edit, preview=preview["hash"], **revision)


def verified_snapshot(panel, app):
    """Reusable by the Outline client suite on the same disposable runner."""
    assert os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    target, release = app["id"], app["runtime"]["release"]
    info = panel.node("backup-status")
    assert info["installed"] and info["executor"]
    if not info.get("settings"):
        settings = dict(kind="local", namespace="net-" + uuid.uuid4().hex[:8],
                        password=secrets.token_urlsafe(27), keep=2)
        info = mutate(panel, "backup-save", initialize=True, settings=settings, stored=True)
    saved = mutate(panel, "backup-create", id=target, release=release, confirm=True,
                   destination=info["destination"], running=app["runtime"]["running"])
    volumes = {"headscale":{"data"}, "adguard-home":{"settings","work"}, "outline":{"state"}}
    assert set(saved["volumes"]) == volumes[app["template"]] and not saved["checked"]
    for _ in range(2):
        recipe = panel.node("installed-recipe", {"id": target})
        assert recipe["id"] == app["template"] and recipe["release"] == release
        assert recipe["hash"] == app["template_hash"]
        assert set(recipe["data_volumes"]) == volumes[app["template"]]
        assert "env" not in recipe and "password" not in recipe
    if app["template"] == "headscale":
        assert any(name.endswith(".db") for name in saved["exports"])
    selected = panel.node("backup-status", {"id": target, "snapshot": saved["snapshot"], "limit": 1})
    assert selected["destination"] == info["destination"]
    assert selected["items"][0]["keep_allowed"] is False
    verified = mutate(panel, "backup-verify", id=target, snapshot=saved["snapshot"], confirm=True)
    assert verified["item"]["checked"] >= saved["created"]
    assert verified["result"]["data_verified"]
    proof = verified["result"]
    assert proof["isolated"] and proof["services"] == 1 and proof.get("trial") is None
    assert proof["volumes"] == len(saved["volumes"])
    assert proof["port"] == {"headscale":8080, "adguard-home":3000, "outline":9091}[app["template"]]
    assert not docker("ps", "--all", "--quiet", "--filter", "name=arivo-check-")
    assert not docker("volume", "ls", "--quiet", "--filter", "name=arivo-check-")
    assert any(v["snapshot"] == saved["snapshot"] and v["checked"]
               for v in mutate(panel, "backup-refresh")["items"])
    current = projects(panel)[target]
    assert current["runtime"]["running"] and current["runtime"]["release"] == release
    review = panel.node("template-plan", {"id":target})
    assert review["installed"] == current["template_hash"] and not review.get("needs_backup")
    assert set(review["volumes_before"]) == set(saved["volumes"])
    if review["changed"]:
        assert review["backup"] == saved["snapshot"]
    print("ok  verified encrypted snapshot, private health and template review", app["template"])


def check_headscale(panel):
    name = "headscale" + uuid.uuid4().hex[:6]
    host = name + ".test"
    cfg = dict(project=name, instance="prod", method="compose", service="app", template="headscale",
               source="templates/headscale/compose.yaml", domains=[host], port=8080, health="/health")
    app = deploy(panel, cfg)
    target = app["id"]
    try:
        assert mutate(panel, "verify-instance", id=target, release=app["runtime"]["release"])
        with tempfile.TemporaryDirectory() as work, ExitStack() as stack:
            ca = Path(work) / "proxy-ca.crt"
            ca.write_text(panel.node("proxy-ca")["pem"])
            network = stack.enter_context(private_network(docker, "arivo-test-" + uuid.uuid4().hex[:12]))
            gateway = docker("network", "inspect", "-f", "{{(index .IPAM.Config 0).Gateway}}", network)
            # A private bridge and a per-container host alias preserve the
            # runner's resolver and keep the client away from public services.
            server = app["runtime"]["primary"].split(":", 1)[1]
            member = register(stack, docker, server, network,
                              "https://" + host + ":" + os.environ["TEST_HTTPS"], ca,
                              ("--add-host", host + ":" + gateway))
            mutate(panel, "lifecycle", id=target, action="restart")
            registered(docker, projects(panel)[target]["runtime"]["primary"].split(":", 1)[1], member)
            old_release = app["runtime"]["release"]
            app = deploy(panel, cfg, edit=True)
            assert app["runtime"]["release"] != old_release
            assert mutate(panel, "verify-instance", id=target, release=app["runtime"]["release"])
            registered(docker, app["runtime"]["primary"].split(":", 1)[1], member)
            verified_snapshot(panel, app)
            registered(docker, projects(panel)[target]["runtime"]["primary"].split(":", 1)[1], member)
            import lab_clients
            lab_clients.check_headscale(panel, app)
            print("ok  Headscale HTTPS and actual node retained through restart and deployment")
    finally:
        remove(panel, projects(panel)[target], True)


@contextmanager
def isolated_link():
    """Two private source IPs on a peer with no default route, only on the CI worker."""
    assert os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    suffix = uuid.uuid4().hex[:7]
    link, peer, net = "qa"+suffix, "peer"+suffix, "arivo-ci-"+suffix
    routes = [ipaddress.ip_network(row["dst"], strict=False)
              for row in json.loads(root("ip", "-j", "-4", "route"))
              if row.get("dst") not in {None, "default"}]
    prefix = next(f"192.168.{n}." for n in range(190, 230)
                  if not any(r.overlaps(ipaddress.ip_network(f"192.168.{n}.0/24")) for r in routes))
    root("ip", "netns", "add", net)
    try:
        root("ip", "link", "add", link, "type", "veth", "peer", "name", peer, "netns", net)
        root("ip", "address", "add", prefix+"1/24", "dev", link)
        root("ip", "address", "add", prefix+"4/32", "dev", link)
        root("ip", "link", "set", link, "up")
        for host in ["2/24", "3/32"]:
            root("ip", "-n", net, "address", "add", prefix+host, "dev", peer)
        root("ip", "-n", net, "link", "set", peer, "up")
        assert not root("ip", "-n", net, "route", "show", "default")
        yield link, net, prefix
    finally:
        root("ip", "netns", "delete", net)


@contextmanager
def occupied(address):
    # Occupy just the adjacent fixture IP, never a wildcard or a system listener.
    source = """import socket,sys
ip=sys.argv[1]
a=socket.socket()
b=socket.socket(type=socket.SOCK_DGRAM)
a.bind((ip,53));a.listen(1)
b.bind((ip,53))
print("reserved",flush=True)
sys.stdin.read()
"""
    proc = subprocess.Popen(["sudo", "-n", "python3", "-I", "-B", "-c", source, address],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        assert proc.stdout.readline() == b"reserved\n"
        yield
    finally:
        proc.stdin.close()
        proc.wait(timeout=10)


def check_query(net, address, source, allowed):
    result = subprocess.run(["sudo", "-n", "ip", "netns", "exec", net, "python3", "-I", "-B", "-c", QUERY,
                             address, "53", "yes" if allowed else "no", source], capture_output=True, timeout=8)
    assert result.returncode == 0 and result.stdout.strip() == b"checked", "DNS transport check failed"


def check_adguard(panel):
    resolver = Path("/etc/resolv.conf")
    before = resolver.resolve(), hashlib.sha256(resolver.read_bytes()).digest()
    with isolated_link() as (interface, namespace, prefix), occupied(prefix+"4"):
        rows = panel.node("dns-options")["interfaces"]
        selected = next(row for row in rows if row["interface"] == interface and row["address"] == prefix+"1")
        blocked = next(row for row in rows if row["interface"] == interface and row["address"] == prefix+"4")
        assert blocked["udp_busy"] and blocked["tcp_busy"]
        assert not (selected["udp_busy"] or selected["tcp_busy"])
        password = secrets.token_hex(24)
        settings = dict(interface=interface, address=selected["address"], clients=[prefix+"2/32"], confirm=True)
        cfg = dict(project="adguard"+uuid.uuid4().hex[:6], instance="prod", method="compose", service="app",
                   template="adguard-home", source="templates/adguard-home/compose.yaml",
                   port=3000, bind=free_port(), dns=settings, env={"ADMIN_PASSWORD":password})
        for invalid in [dict(confirm=False), dict(clients=[]), dict(clients=["0.0.0.0/0"]), dict(interface="lo")]:
            mutate(panel, "preview", config=cfg | {"dns":settings | invalid}, expected=400)
        refusal = mutate(panel, "preview", config=cfg | {"dns":settings | {"address":blocked["address"]}}, expected=400)
        assert "53" in refusal["error"] and "UDP" in refusal["error"] and "TCP" in refusal["error"]
        app = deploy(panel, cfg)
        target = app["id"]

        def admin(path, body=None):
            data = None if body is None else json.dumps(body).encode()
            authorization = base64.b64encode(("admin:"+password).encode()).decode()
            req = request.Request("http://127.0.0.1:"+str(cfg["bind"])+"/control/"+path, data=data,
                                  headers={"Authorization":"Basic "+authorization, "Content-Type":"application/json"})
            with request.urlopen(req, timeout=7) as res:
                assert res.status == 200
                return res.read()

        def login():
            try:
                assert json.loads(admin("status"))["running"]
            except OSError:
                raise RuntimeError("AdGuard login failed") from None

        def test(first, second):
            eventually(lambda: check_query(namespace, prefix+"1", prefix+first, True))
            check_query(namespace, prefix+"1", prefix+second, False)

        try:
            assert password not in json.dumps([app, panel.node("events", {"target":target})])
            assert any(row["id"] == target for row in panel.node("ports")["dns"])
            eventually(login)
            admin("rewrite/add", dict(domain="verified.arivo.test", answer="192.0.2.10", enabled=True))
            test("2", "3")
            mutate(panel, "lifecycle", id=target, action="restart")
            eventually(login)
            test("2", "3")
            revision = app["runtime"]["release"]
            app = deploy(panel, cfg | {"dns":settings | {"clients":[prefix+"3/32"]}}, edit=True)
            assert app["runtime"]["release"] != revision
            eventually(login)
            test("3", "2")
            mutate(panel, "lifecycle", id=target, action="rollback")
            eventually(login)
            test("3", "2")
            verified_snapshot(panel, projects(panel)[target])
            eventually(login)
            test("3", "2")
            gate = docker("ps", "--filter", "label=com.docker.compose.project="+key(app),
                          "--filter", "label=com.docker.compose.service=dns", "--quiet")
            assert gate and "\n" not in gate
            docker("stop", gate)
            check_query(namespace, prefix+"1", prefix+"3", False)
            mutate(panel, "lifecycle", id=target, action="stop")
        finally:
            remove(panel, projects(panel)[target], True)
        check_query(namespace, prefix+"1", prefix+"3", False)
        assert before == (resolver.resolve(), hashlib.sha256(resolver.read_bytes()).digest())
        print("ok  isolated DNS 53, occupied neighbour, allow and deny TCP/UDP, rotated access survives rollback, host DNS intact")


if __name__ == "__main__":
    assert os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    panel = connect()
    check_headscale(panel)
    check_adguard(panel)
