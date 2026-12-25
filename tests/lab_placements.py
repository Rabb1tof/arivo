"""End-to-end fleet acceptance on two disposable Ubuntu hosts with real executors.

Install the provided agents, pre-load arivo-test:local and create lab-worker and
lab-compose.yaml on both hosts. Run from the hub only. No live credentials enter
the VM. A distinct --prefix and port range can be used after each upgrade.
"""
import argparse
import hashlib
import json
from pathlib import Path
import secrets
import socket
import time
from urllib.request import ProxyHandler, build_opener
import uuid

from lab_services import connect, require_guest


def check_run(panel, plan, expected="done"):
    start = time.monotonic()
    while time.monotonic() - start < 160:
        state = panel.send("panel/placements", {"id": plan["id"]})
        if state["state"] not in ("running", "stopping"):
            assert state["state"] == expected, [(t["name"], t["state"], t["message"]) for t in state["targets"]]
            return state
        time.sleep(0.35)
    raise RuntimeError("Deployment did not finish")


def acceptance(p, prefix, port, hosts):
    nodes = p.send("panel/nodes")
    assert len(nodes) == 2 and nodes[0]["id"] == "local"
    edge = nodes[1]["id"]
    assert edge == Path("/tmp/qa-edge-id").read_text()
    assert all(n["control"] and n["online"] and n["version"] == "0.2.0" for n in nodes)
    assert len({n["snapshot"]["host"]["boot_id"] for n in nodes}) == 2
    for n in nodes:
        snap = n["snapshot"]
        assert snap["ts"] > time.time() - 60 and snap["host"]["cores"] > 0
        assert snap["ram"] > 0 and snap["disk"] > 0
        assert 0 <= snap["cpu"] <= 100
        for period in (3600, 21600, 86400, 604800):
            history = p.send(f"nodes/{n['id']}/history", {"series": "host", "range": period})
            assert history and all(v["ts"] > time.time() - period - 610 for v in history)
    print("ok  both_nodes_retained_identity_and_history_after_upgrade")

    def invoke(node, op, expected=200, **args):
        return p.send(f"nodes/{node}/{op}", {"request_id": str(uuid.uuid4()), **args}, expected)

    def verify_instance(node, key, running=True):
        for _ in range(24):
            apps = invoke(node, "projects")
            current = next((v for v in apps if v["id"] == key), None)
            if current and current["runtime"]["running"] == running:
                return current
            time.sleep(0.5)
        raise AssertionError(("instance state", key, running))

    def review(data, expected=200):
        return p.send("panel/placement-review", data, expected)

    def start(plan, config=None, expected=200):
        return p.send("panel/placement-start", {"id": plan["id"], "config": config}, expected)

    def stop(plan, expected=200, confirm=True):
        return p.send("panel/placement-stop", {"id": plan["id"], "confirm_stop": confirm}, expected)

    secret = secrets.token_hex(18)
    proof = hashlib.sha256(secret.encode()).hexdigest()
    base = dict(project=prefix, instance="prod", method="docker", source="arivo-test:local",
                port=8900, publish=port, health="/ready", restart="on-failure", memory=48, cpu=0.25,
                start='printf "%s" "$PROOF" | /bin/busybox sha256sum > /tmp/ready; exec /bin/busybox httpd -f -p 8900 -h /tmp',
                env={"PROOF": secret})
    key = prefix + ":prod"
    opener = build_opener(ProxyHandler({}))

    def check_http(addr, at):
        with opener.open(f"http://{addr}:{at}/ready", timeout=8) as response:
            assert response.status == 200 and response.read().decode().split()[0] == proof

    request = dict(mode="deploy", targets=["local", edge], config=base)
    review(request | {"targets": [edge, edge]}, 400)
    review(request | {"targets": ["local", "unknown"]}, 400)
    plan = review(request)
    assert secret not in json.dumps(plan)
    assert all(t["state"] == "ready" for t in plan["targets"])
    start(plan, base | {"env": {"PROOF": "changed"}}, 400)
    assert p.send("panel/placements", {"id": plan["id"]})["state"] == "review"
    start(plan, base)
    result = check_run(p, plan)
    assert start(plan, base) == result
    assert len({t["request_id"] for t in result["targets"]}) == 2
    releases = set()
    for server, addr in zip(["local", edge], hosts, strict=True):
        instance = verify_instance(server, key)
        assert instance["variables"] == ["PROOF"] and instance["publish"] == port
        assert "env" not in instance and secret not in json.dumps(instance)
        releases.add(instance["runtime"]["release"])
        check_http(addr, port)
    assert len(releases) == 2
    review(request, 400)
    print("ok  group_deploy_has_two_real_containers_http_checks_and_no_duplicate_on_retry")

    source = base | {"instance": "blue", "publish": port + 1}
    origin = invoke(edge, "deploy", config=source)
    verify_instance(edge, origin["id"])
    check_http(hosts[1], port + 1)
    invoke(edge, "transfer-source", 400, id=origin["id"])
    move = dict(mode="move", source=edge, instance=origin["id"], targets=["local"])
    review(move, 400)
    move["data_ready"] = True
    review(move | {"targets": [edge]}, 400)
    plan = review(move)
    assert plan["variables"] == 1 and secret not in json.dumps(plan)
    stop(plan, 400)
    start(plan)
    complete = check_run(p, plan)
    assert complete["mode"] == "move" and secret not in json.dumps(complete)
    for server, addr in zip(["local", edge], hosts, strict=True):
        app = verify_instance(server, origin["id"])
        assert app["memory"] == 48 and app["cpu"] == 0.25 and app["health"] == "/ready"
        check_http(addr, port + 1)
    stop(plan, 400, False)
    invoke("local", "lifecycle", id=origin["id"], action="stop")
    stop(plan, 400)
    check_http(hosts[1], port + 1)
    invoke("local", "lifecycle", id=origin["id"], action="start")
    check_http(hosts[0], port + 1)
    assert stop(plan)["state"] == "stopped"
    stop(plan, 400)
    verify_instance(edge, origin["id"], False)
    verify_instance("local", origin["id"])
    check_http(hosts[0], port + 1)
    print("ok  agent_to_hub_move_copies_private_variables_and_stops_source_only_after_live_recheck")

    other = base | {"instance": "copy", "publish": port + 2}
    origin = invoke("local", "deploy", config=other)
    clone = dict(mode="copy", source="local", instance=origin["id"], targets=[edge], data_ready=True)
    plan = review(clone)
    invoke("local", "lifecycle", id=origin["id"], action="stop")
    start(plan, expected=400)
    invoke("local", "lifecycle", id=origin["id"], action="start")
    plan = review(clone)
    start(plan)
    check_run(p, plan)
    stop(plan, 400)
    for addr in hosts:
        check_http(addr, port + 2)
    assert secret not in json.dumps(p.send("panel/placements"))
    print("ok  hub_to_agent_copy_rejects_stale_review_and_preserves_source")

    broken = base | {"instance": "checks", "publish": port + 3, "health": "/missing"}
    bad = review(request | {"config": broken})
    start(bad, broken)
    check_run(p, bad, "failed")
    stop(bad, 400)
    assert all(not any(item["id"] == prefix+":checks" for item in invoke(n, "projects")) for n in ("local", edge))
    print("ok  failed_health_check_does_not_claim_success")

    for method, params in [
        ("systemd", dict(source="lab-worker")),
        ("compose", dict(service="web", source="lab-compose.yaml", port=8900, health="/ready", env={"MARK": secret})),
    ]:
        cfg = {"project": prefix, "instance": method, "method": method, **params}
        plan = review(request | {"config":cfg})
        if method=="compose":
            assert all(t["changes"] for t in plan["targets"])
        start(plan,cfg)
        check_run(p,plan)
        for node in ("local",edge):
            verify_instance(node, prefix+":"+method)
        print("ok  group_deploy_"+method+"_on_two_nodes")


if __name__ == "__main__":
    require_guest()
    assert socket.gethostname() == "arivo-lab-7"
    parser = argparse.ArgumentParser()
    parser.add_argument("--prefix",required=True)
    parser.add_argument("--port",type=int,required=True)
    args = parser.parse_args()
    acceptance(connect(),args.prefix,args.port,("192.0.2.7","192.0.2.8"))
