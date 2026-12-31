"""Two real power cycles on a disposable VM. Never initiate a reboot ourselves."""
import json
import os
from pathlib import Path
import socket
import sys
import uuid

from http_smoke import Panel, code_for
from lab_deploy import place
from lab_domains import free_port
from lab_ports import RANGE, proposal, stage
from lab_proxy_wire import Gateway, eventually
from lab_services import connect, mutate, require_guest, root

HOST = "restart.arivo.test"
STATE = Path.home() / ".arivo-restart-proof"
BOOT = Path("/proc/sys/kernel/random/boot_id")


def ready(panel):
    assert panel.send("auth/status")["registered"]
    return panel


def session():
    panel = eventually(lambda: ready(Panel("http://127.0.0.1:8731")), 40)
    path = STATE / ".owner-fixture"
    record = json.loads(path.read_text())
    panel.token = record["token"]
    if not panel.send("auth/status").get("session"):
        panel.token = None
        panel.token = panel.send("auth/login", {"name": "owner", "password": record["password"],
                                                "otp": code_for(record["secret"])})["token"]
        record["token"] = panel.token
        path.write_text(json.dumps(record))
    return panel


def stage_ports():
    STATE.mkdir(mode=0o700)
    assert not Panel("http://127.0.0.1:8731").send("auth/status")["registered"]
    panel = connect()
    before = panel.node("ports")
    assert before["active"] and not before["pending"] and not before["reason"]
    assert not any(rule["port"] == RANGE.replace("-", ":") for rule in before["rules"])
    record = {"boot": BOOT.read_text(), "rules": before["rules"], "default": before["default"],
              "files": root("sha256sum", "/etc/ufw/user.rules", "/etc/ufw/user6.rules")}
    (STATE / "ports.json").write_text(json.dumps(record))
    stage(panel, proposal(RANGE, source="198.51.100.0/24", protocol="udp"))
    assert panel.node("ports")["rules"] != before["rules"]
    print("ok  unconfirmed UDP range applied, reboot the disposable guest now")


def verify_boot(panel, kind):
    record = json.loads((STATE / (kind + ".json")).read_text())
    assert record["boot"] != BOOT.read_text(), "The guest has not restarted"
    assert root("systemctl", "show", "arivo-network-recover.service", "-p", "Result", "--value") == "success"
    state = panel.node(kind)
    assert not state["pending"]
    outcome = state["outcome"]
    assert outcome["kind"] == kind and outcome["confirmed"] is False
    assert outcome["labels"]["summary"]["key"] == "server.network.boot"
    assert outcome["summary"].startswith("Rollback after reboot")
    localized = panel.node(kind, **{"X-Arivo-Language": "ru"})["outcome"]
    assert localized["id"] == outcome["id"] and localized["labels"] == outcome["labels"]
    assert localized["summary"].startswith("Откат после перезагрузки")
    if kind == "ports":
        assert state["active"] and state["rules"] == record["rules"] and state["default"] == record["default"]
        assert root("sha256sum", "/etc/ufw/user.rules", "/etc/ufw/user6.rules") == record["files"]
    else:
        assert state["engine"] == "caddy" and not state["trial"] and state["running"]
        assert root("systemctl", "is-enabled", "arivo-caddy.service") == "enabled"
        running_site(panel, record)
    print("ok  independent recovery after guest restart", kind)
    return record


def running_site(panel, record):
    gateway = Gateway(record["ca"])
    assert gateway.ca == Gateway(panel.node("proxy-ca")["pem"]).ca
    assert json.loads(eventually(lambda: gateway.request(HOST, "/ready"), 40)[1])["version"] == "stable"
    app = next(item for item in panel.node("projects") if item["id"] == record["id"])
    assert app["runtime"]["release"] == record["release"] and app["domains"] == [HOST]


def apply(panel, target):
    plan = mutate(panel, "proxy-preview", engine=target)
    assert not plan["blockers"] and plan["routes"] == [HOST] and plan["restart"]
    change = mutate(panel, "proxy-apply", engine=target, key=plan["key"], acknowledged=True)
    view = panel.node("proxy")
    assert view["trial"] == target and view["running"]
    return change["pending"]["ticket"]


def stage_switch():
    panel = session()
    verify_boot(panel, "ports")
    assert not panel.node("projects") and panel.node("proxy")["engine"] == "caddy"
    for engine in ("caddy", "traefik"):
        archive = Path.home() / (engine + ".tar.gz")
        root("install", "-m", "0600", str(archive), "/var/lib/arivo-executor/")
    project = "reboot" + uuid.uuid4().hex[:6]
    source = project + ".py"
    place(source, Path(__file__).with_name("lab_proxy_service.py").read_text())
    try:
        app = mutate(panel, "deploy", config=dict(project=project, instance="web",
                     method="systemd", source=source, port=free_port(), domains=[HOST],
                     env={"LABEL": "stable"}, health="/ready"))
    finally:
        root("unlink", "/srv/arivo/sources/" + source)
    record = dict(boot=BOOT.read_text(), ca=panel.node("proxy-ca")["pem"], id=app["id"],
                  release=app["runtime"]["release"])
    (STATE / "proxy.json").write_text(json.dumps(record))
    running_site(panel, record)
    apply(panel, "traefik")
    running_site(panel, record)
    print("ok  provisional Traefik serves Caddy-trusted site, reboot the disposable guest now")


def final_cycle():
    panel = session()
    record = verify_boot(panel, "proxy")
    for mode in ("traefik", "caddy"):
        ticket = apply(panel, mode)
        running_site(panel, record)
        mutate(panel, "proxy-confirm", ticket=ticket)
        state = panel.node("proxy")
        assert state["engine"] == mode and state["running"] and not state["pending"]
        running_site(panel, record)
    # Arivo deliberately protects the last instance. Leave this one stopped
    # for the guest's full uninstall, with no route and no public socket.
    mutate(panel, "lifecycle", id=record["id"], action="stop")
    detached = mutate(panel, "bind-domains", id=record["id"], domains=[])
    assert not detached["runtime"]["running"] and not panel.node("domains")
    print("ok  post-reboot Caddy to Traefik to Caddy retains CA and application release")


if __name__ == "__main__":
    require_guest()
    if not __debug__ or os.environ.get("ARIVO_LAB_VM") != "yes" or socket.gethostname() != "arivo-lab-7":
        raise SystemExit("Use only on disposable guest arivo-lab-7")
    assert root("arivo", "--version") == "arivo 0.19.0-rc.1"
    assert root("cat", "/etc/arivo/panel-mode") == "native"
    os.umask(0o077)
    os.environ["RUNNER_TEMP"] = str(STATE)
    os.environ.update(NO_PROXY="*", no_proxy="*")
    {"ports": stage_ports, "proxy": stage_switch, "verify": final_cycle}[sys.argv[1]]()
