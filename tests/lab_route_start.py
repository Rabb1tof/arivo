"""First publication from a stopped managed Traefik in a disposable guest."""

import os
import socket
from pathlib import Path

from ci_timing import measure
from lab_proxy_wire import LOOPBACK, PANEL, PUBLISH, SITE
from lab_route_guard import info, main_pid
from lab_services import mutate, require_guest, root

SERVICE = "arivo-traefik.service"
MARKER = "/var/lib/arivo-executor/refresh-traefik-routes"
TABLE = "/var/lib/arivo-executor/routes.json"
STARTUP = "/etc/arivo-traefik/active/traefik.yml"
PROVIDER = "/etc/arivo-traefik/active/rules/routes.yml"


def published():
    pid = main_pid(SERVICE)
    listeners = root("ss", "-H", "-ltnp", "sport", "=", ":" + str(PUBLISH))
    assert f"pid={pid}," in listeners
    assert root("systemctl", "is-enabled", SERVICE) == "enabled"


def snapshot():
    root("test", "!", "-e", MARKER)
    return root("sha256sum", TABLE, STARTUP, PROVIDER).splitlines()


@measure("route_start")
def exercise_start(panel, alias_id, *, disable=False):
    require_guest()
    if not __debug__ or panel.base != "http://127.0.0.1:8731":
        raise SystemExit("A disposable local panel and Python assertions are required")
    if disable:
        assert os.environ.get("ARIVO_LAB_VM") == "yes"
        assert {entry.name for entry in Path("/sys/class/net").iterdir()} == {"lo"}
    proxy = panel.node("proxy")
    assert proxy["engine"] == "traefik" and proxy["running"] and not proxy["pending"]
    live = info(panel)
    (alias,) = [row for row in live["rules"] if row["id"] == alias_id]
    assert alias["rule"]["kind"] == "dashboard" and alias["reachable"]
    assert alias["rule"]["host"] == "dashboard.proxy.test"
    affected = {
        row["rule"]["host"] or ":" + str(row["listen"])
        for row in live["rules"] if row["source"] != "system" and row["reachable"]
    }
    assert {PANEL, SITE, ":" + str(PUBLISH)} <= affected
    published()
    before = snapshot()
    if disable:
        root("systemctl", "disable", "--now", SERVICE)
    else:
        root("systemctl", "stop", SERVICE)
    policy = root("systemctl", "show", SERVICE, "-p", "UnitFileState", "--value")
    assert policy == ("disabled" if disable else "enabled")

    def review():
        state = info(panel)
        assert not state["running"]
        (saved,) = [row for row in state["rules"] if row["id"] == alias_id]
        assert saved["rule"] == alias["rule"] and not saved["reachable"]
        change = {"op": "delete", "id": alias_id}
        plan = panel.node("traefik-plan", {"change": change, "revision": state["revision"]})
        assert plan["change"] == change and not plan["blocked"]
        assert plan["start"] and not plan["restart"] and set(plan["affected"]) == affected
        summary = plan["labels"]["summary"]
        assert summary["key"] == "server.node_routes.start"
        assert summary["args"]["action"] == {
            "key": "server.node_routes.delete", "args": {"target": alias["rule"]["host"]},
        }
        return {key: plan[key] for key in ("change", "revision", "plan", "expires")}

    # The preview uses ephemeral ports. Only the real managed service will
    # collide with this fixture on the test application's published port.
    first = review()
    with socket.socket() as busy:
        busy.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        busy.bind((LOOPBACK, PUBLISH))
        busy.listen()
        refusal = mutate(panel, "traefik-apply", **first, confirm=True, expected=400)
        assert refusal["presentation"]["key"] == "server.detail.routes", refusal["presentation"]["key"]
        # A zero PID alone could still mean a pending automatic restart.
        assert root("systemctl", "show", SERVICE, "-p", "ActiveState", "--value") in {"inactive", "failed"}
        assert root("systemctl", "show", SERVICE, "-p", "MainPID", "--value") == "0"
        assert root("systemctl", "show", SERVICE, "-p", "UnitFileState", "--value") == policy
        assert snapshot() == before

    # Only a new, explicit confirmation can bring the other sites online.
    approved = review()
    assert approved["plan"] != first["plan"] and approved["revision"] == first["revision"]
    receipt = mutate(panel, "traefik-apply", **approved, confirm=True)
    assert receipt["applied"] and receipt["revision"] != approved["revision"]
    assert receipt["labels"]["summary"]["key"] == "server.node_routes.delete"
    current = info(panel)
    assert current["running"] and all(row["id"] != alias_id for row in current["rules"])
    published()
    table, _, provider = snapshot()
    assert table != before[0] and provider != before[2]
    print(f"ok  stopped Traefik restored its {policy} boot policy and routes after a failed start, then started")
