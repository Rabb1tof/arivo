"""End-to-end release tests for the disposable lab VMs only."""
import json
import os
import socket
import subprocess
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from lab_services import connect, root, mutate

COMPOSE = """services:
  web:
    image: arivo-test:local
    command: ["/bin/sh", "-ec", "echo ok >/data/ready; exec /bin/busybox httpd -f -p 8900 -h /data"]
    restart: always
    init: true
    stop_grace_period: 1s
    volumes: ["data:/data"]
    ports: ["8180:8900"]
  worker:
    image: arivo-test:local
    depends_on: [web]
    init: true
    command: ["/bin/busybox", "sleep", "86400"]
    ports: ["8180:9908"]
    stop_grace_period: 1s
volumes:
  data: {}
"""


def place(name, contents):
    temp = "/srv/arivo/sources/" + name
    subprocess.run(["sudo", "-n", "tee", temp], input=contents.encode(),
                   stdout=subprocess.DEVNULL, check=True)
    root("chmod", "755", temp)


@contextmanager
def hold_build():
    # systemd-run uses PrivateTmp. The build account can observe this marker
    # under /run but only the test runner can remove it.
    directory = Path(root("mktemp", "-d", "/run/arivo-build.XXXXXXXXXX"))
    marker = directory / "hold"
    try:
        root("chown", str(os.getuid()), str(directory))
        directory.chmod(0o755)
        marker.touch()
        yield marker
    finally:
        marker.unlink(missing_ok=True)
        root("rmdir", str(directory))


def build_command(marker):
    return f"timeout 60 sh -c 'while test -e {marker}; do sleep .1; done'"


def real_local_placement(p, base):
    """Run the same placement coordinator as an agent destination with the real broker."""
    config = base | {"instance": "placement"}
    request = {"mode": "deploy", "targets": ["local"], "config": config}
    p.send("panel/placement-review", request | {"targets": ["local", "local"]}, 400)
    p.send("panel/placement-review", request | {"config": config | {"source": "not-present"}}, 400)
    plan = p.send("panel/placement-review", request)
    assert plan["state"] == "review" and "internal-test-value" not in json.dumps(plan)
    p.send("panel/placement-start", {"id": plan["id"], "config": config | {"memory": 110}}, 400)
    started = p.send("panel/placement-start", {"id": plan["id"], "config": config})
    assert started["state"] == "running"
    instance = plan["instance"]
    try:
        for _ in range(150):
            status = p.send("panel/placements", {"id": plan["id"]})
            if status["state"] != "running":
                break
            time.sleep(.2)
        assert status["state"] == "done", status
        assert "internal-test-value" not in json.dumps(p.send("panel/placements"))
        app = next(row for row in p.node("projects") if row["id"] == instance)
        assert app["runtime"]["running"] and app["variables"] == ["EXAMPLE"]
        release = app["runtime"]["release"]
        assert mutate(p, "verify-instance", id=instance, release=release)
        mutate(p, "verify-instance", id=instance, release="stale", expected=400)
        assert p.send("panel/placement-start", {"id": plan["id"], "config": config}) == status
        p.send("panel/placement-review", request, 400)
        p.send("panel/placement-stop", {"id": plan["id"], "confirm_stop": True}, 400)
        print("ok  installed_group_preflight_launch_identity_and_health_check")
    finally:
        if any(row["id"] == instance for row in p.node("projects")):
            mutate(p, "lifecycle", id=instance, action="stop")
            mutate(p, "lifecycle", id=instance, action="remove")


def delegated_preview(panel, config, plan, marker):
    from control_scenarios import machine, policy
    scope = dict(node="local", project=config["project"], instance=config["instance"])
    grant = policy(targets=[scope], zones=["applications"], rights=["read", "install"], mode="ask")
    access = panel.send("panel/api-keys", dict(action="create", name="check-launch", policy=grant))
    try:
        token = access["token"]
        query = dict(config=config, edit=True, merge_env=True)
        path = "control/nodes/local/preview"
        http = machine(panel, token, path, query)
        call = dict(jsonrpc="2.0", id=4, method="tools/call",
                    params=dict(name="node_preview", arguments=dict(node="local", **query)))
        reply = machine(panel, token, "mcp", call)["result"]
        assert not reply["isError"] and marker not in json.dumps([http, reply])
        mcp = json.loads(reply["content"][0]["text"])
        for response in (http, mcp):
            assert response["launch_plan"] == plan["launch_plan"]
            assert response["launch_guard"] == plan["launch_guard"]
        other = dict(query, config=dict(config, instance="outside-scope"))
        machine(panel, token, path, other, 403)
        call["params"]["arguments"] = dict(node="local", **other)
        assert machine(panel, token, "mcp", call)["result"]["isError"]
        print("ok  same reviewed launch through panel HTTP and MCP, other instance denied")
    finally:
        panel.send("panel/api-keys", dict(action="revoke", id=access["key"]["id"]))


def review_effects(panel, inline, item):
    marker="sensitive-"+uuid.uuid4().hex
    project=item["id"]
    image=inline["project"]+":candidate"
    root("docker","image","tag","arivo-test:local",image)
    def state():
        return {name:root("docker","inspect","--format","{{.Id}}|{{.State.Pid}}|{{range .Mounts}}{{.Name}}:{{.Destination}}{{end}}",
                          name.split(":",1)[1]) for name in item["runtime"]["targets"]}
    def preview(cfg):
        value=mutate(panel,"preview",config=cfg,edit=True,merge_env=True)
        assert marker not in json.dumps(value)
        return value
    def apply(cfg,review,status):
        return mutate(panel,"deploy",config=cfg,edit=True,merge_env=True,expected=status,
                      preview=review["hash"],launch_guard=review["launch_guard"])
    before=state()
    raw=inline["compose_yaml"]
    same=preview(inline)
    assert not same["launch_plan"]["blocked"] and not same["launch_plan"]["items"]
    modified=inline|dict(env={"TOKEN":marker},compose_yaml=raw.replace("arivo-test:local",image,1).replace("86400","86399"))
    lost=modified|dict(compose_yaml=modified["compose_yaml"].replace("data:/data","other:/data").replace("  data: {}","  other: {}"))
    blocked=preview(lost)
    assert blocked["launch_plan"]["storage"]=="changed" and blocked["launch_plan"]["blocked"]
    assert not blocked.get("launch_guard")
    mutate(panel,"deploy",config=lost,edit=True,merge_env=True,preview=blocked["hash"],expected=400)
    assert state()==before
    planned=preview(modified)
    assert not planned["launch_plan"]["blocked"]
    effects={r["effect"] for r in planned["launch_plan"]["items"]}
    assert {"command","image","variable"}<=effects,effects
    delegated_preview(panel, modified, planned, marker)
    assert state() == before
    apply(modified|dict(env={"TOKEN":"changed"}),planned,400)
    assert state()==before
    # Another operator has renamed a live container without stopping it.
    name=item["runtime"]["targets"][0].split(":",1)[1]
    moved="renamed-"+uuid.uuid4().hex[:12]
    root("docker","rename",name,moved)
    try:
        apply(modified,planned,400)
        mutate(panel,"deploy",config=modified,edit=True,merge_env=True,preview=planned["hash"],expected=400)
    finally:
        root("docker","rename",moved,name)
    assert state()==before
    current=apply(modified,preview(modified),200)
    assert current["runtime"]["release"]!=item["runtime"]["release"]
    assert current["runtime"]["running"]
    assert marker not in json.dumps(panel.node("timeline",{"target":project}))
    print("ok  reviewed command, image and environment changed, volume and stale target refused before stop")
    return current


def main():
    p = connect()
    project = "weather" + uuid.uuid4().hex[:6]
    place("example.yaml", COMPOSE)
    place("worker", "#!/bin/sh\necho 'INFO service ready'\nexec /bin/sleep 600\n")
    listing = mutate(p, "source-files", method="compose", directory="")
    assert {"name": "example.yaml", "file": True} in listing["entries"]
    assert all(row["name"] != "worker" for row in listing["entries"])
    mutate(p, "source-files", method="compose", directory="../", expected=400)
    inline = dict(project=project, instance="inline", method="compose", service="web",
                  source="compose.yaml", compose_yaml=COMPOSE + "\n# sample-private-value\n#" + "x"*70000 + "\n")
    inspected = mutate(p, "preview", config=inline)
    assert "sample-private-value" not in json.dumps(inspected)
    mutate(p, "deploy", config=inline | {"compose_yaml": COMPOSE}, preview=inspected["hash"], expected=400)
    instance = mutate(p, "deploy", config=inline, preview=inspected["hash"])
    assert instance["inline_compose"] and "compose_yaml" not in instance
    assert "sample-private-value" not in json.dumps(p.node("projects"))
    saved = {k: v for k, v in inline.items() if k != "compose_yaml"}
    assert mutate(p, "preview", config=saved, edit=True, keep_compose=True)["hash"] == inspected["hash"]
    from lab_remove_instance import remove
    instance=review_effects(p,inline,instance)
    remove(p, instance, True)
    print("ok  source_picker_and_inline_compose_pinned_protected_and_reused")
    configs = [
        dict(project=project, instance="prod", method="compose", service="web",
             source="example.yaml", port=8900, version="1.0", health="/ready", restart="on-failure"),
        dict(project=project, instance="test", method="docker", source="arivo-test:local",
             start="trap 'exit 0' TERM; while :; do /bin/busybox sleep 1; done", version="2.0"),
        dict(project=project, instance="exp", method="systemd", source="worker", memory=64, cpu=0.25,
             version="3.0", env={"EXAMPLE": "internal-test-value"}),
    ]
    preview = mutate(p, "preview", config=configs[0])
    assert len(preview["changes"]) == 2
    place("example.yaml", COMPOSE + "\n# changed after preview\n")
    mutate(p, "deploy", config=configs[0], preview=preview["hash"], expected=400)
    assert not any(d["project"] == project for d in p.node("projects"))
    place("example.yaml", COMPOSE)
    print("ok  changed_compose_requires_a_new_preview")
    assert root("cat", "/srv/arivo/sources/example.yaml") == COMPOSE.strip()
    with socket.socket() as busy:
        busy.bind(("127.0.0.1", 0))
        busy.listen()
        conflict = configs[2] | dict(port=busy.getsockname()[1])
        mutate(p, "deploy", config=conflict, expected=400)
        assert not any(d["project"] == project for d in p.node("projects"))
    print("ok  occupied_native_port_does_not_claim_a_foreign_service")
    created = []
    try:
        for cfg in configs:
            data = mutate(p, "deploy", config=cfg)
            created.append(data["id"])
            assert data["runtime"]["running"]
            assert data["method"] == cfg["method"]
            assert "env" not in data and "internal-test-value" not in json.dumps(data)
            print("ok  deployed_" + cfg["method"])
        real_local_placement(p, configs[2])
        projects = {row["id"]: row for row in p.node("projects")}
        assert all(projects[k]["runtime"]["running"] for k in created)
        assert len(projects[created[0]]["runtime"]["targets"]) == 2
        web = next(t.removeprefix("docker:") for t in projects[created[0]]["runtime"]["targets"] if "-web-" in t)
        assert root("docker", "inspect", "-f", "{{.HostConfig.RestartPolicy.Name}}", web) == "on-failure"
        assert not root("docker", "port", web)
        root("docker", "exec", web, "/bin/sh", "-ec", "echo persisted >/data/proof")
        def measured():
            report=mutate(p,"disk-scan")
            assert any(row["name"]=="/" and row["free"] is not None for row in report["items"])
            assert any(row["kind"]=="project" and row["project"]==created[0] for row in report["items"])
            found=[row for row in report["items"] if row["kind"]=="volume" and row["project"]==created[0]]
            assert len(found)==1 and found[0]["used"] is not None,(found,report["warnings"])
            return found[0]
        tree=p.send("panel/infrastructure",dict(node="local",target=created[0],target_type="instance"))
        vertices=tree["objects"]
        local={v["label"]:k for k,v in vertices.items() if v["owner"]==created[0]}
        for source,target in [("web","data"),("worker","web")]:
            assert any(e["from"]==local[source] and e["to"]==local[target] and
                       e["evidence"]=="confirmed" for e in tree["links"])
        assert "internal-test-value" not in json.dumps(tree)
        print("ok  installed Compose map keeps declared dependencies and volume ownership without environment values")
        before=measured()
        root("docker","exec",web,"/bin/busybox","dd","if=/dev/zero","of=/data/growth","bs=1048576","count=4")
        after=measured()
        assert before["key"]==after["key"]
        assert after["change"]==after["used"]-before["used"] and after["change"]>=4*1024*1024
        assert p.node("disk-history",{"key":after["key"]})["points"][-1]["bytes"]==after["used"]
        assert p.node("disk-overview")["checked"]
        assert "devices" in mutate(p,"disk-devices")
        mutate(p,"disk-mount-plan",target="/var",expected=400)
        root("docker","exec",web,"/bin/busybox","rm","/data/growth")
        print("ok  Docker volume growth attributed to the deployed instance, history and disk-device boundary")
        backup_installed = p.node("backup-status")["installed"]
        if os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted":
            assert backup_installed, "Installed CI must exercise file backup and recovery"
        if backup_installed:
            from lab_backup import file_backup
            file_backup(p, web, projects[created[0]])
        native = projects[created[2]]["runtime"]["targets"][0].removeprefix("systemd:")
        assert int(root("systemctl", "show", "-p", "MemoryMax", "--value", native)) == 64 * 1024**2
        old = projects[created[0]]["runtime"]["release"]
        bad_health = configs[0] | dict(health="/missing", version="unhealthy")
        mutate(p, "deploy", config=bad_health, edit=True, expected=400)
        assert root("docker", "exec", web, "/bin/busybox", "cat", "/data/proof") == "persisted"
        assert root("docker", "exec", web, "/bin/busybox", "wget", "-qO-", "http://127.0.0.1:8900/ready") == "ok"
        print("ok  compose_http_failure_restores_healthy_release_and_named_volume")
        for idx in [1, 2]:
            target = projects[created[idx]]["runtime"]["targets"][0].split(":", 1)[1]
            if idx == 1:
                root("docker", "stop", "--time", "1", target)
            else:
                root("systemctl", "stop", target)
            p.node("services", {"refresh": True})
            state=next(item for item in p.node("projects") if item["id"] == created[idx])["runtime"]
            assert not state["running"] and not state.get("unknown"), "Stopped instance requires a live state"
            mutate(p, "lifecycle", id=created[idx], action="start")
            status = {item["id"]: item for item in p.node("projects")}
            assert status[created[idx]]["runtime"]["running"]
            assert status[created[idx]]["runtime"]["release"] == projects[created[idx]]["runtime"]["release"]
        print("ok  externally_stopped_docker_and_systemd_can_start_again")
        bad = configs[1] | dict(start="exit 2", version="failed")
        mutate(p, "deploy", config=bad, edit=True, expected=400)
        p.node("services", {"refresh": True})
        current = {row["id"]: row for row in p.node("projects")}
        assert current[created[1]]["runtime"]["running"]
        assert current[created[1]]["version"] == "2.0"
        assert old == current[created[0]]["runtime"]["release"]
        print("ok  failed_release_restores_only_selected_instance")
        mutate(p, "lifecycle", id=created[2], action="remove", expected=400)
        mutate(p, "deploy", config=configs[2] | dict(build="exit 32"), edit=True, expected=400)
        assert root("systemctl", "is-active", native) == "active"
        unchanged = next(row for row in p.node("projects") if row["id"] == created[2])
        assert unchanged["runtime"]["release"] == projects[created[2]]["runtime"]["release"]
        assert unchanged["variables"] == ["EXAMPLE"]
        tasks=p.node('deployment-tasks')
        assert tasks[0]['target']==created[2] and tasks[0]['state']=='failed'
        assert 'internal-test-value' not in json.dumps(tasks)
        print("ok  native_build_failure_keeps_running_version_and_secrets")
        with ThreadPoolExecutor(max_workers=1) as queue, hold_build() as marker:
            good = configs[2] | dict(version="3.1", build=build_command(marker))
            job = queue.submit(mutate, p, "deploy", config=good, edit=True)
            for _ in range(100):
                active = [t for t in p.node("deployment-tasks") if t["state"] == "running"]
                if active or job.done():
                    break
                time.sleep(.05)
            assert active and active[0]["target"] == created[2]
            during = {row["id"]: row for row in p.node("projects")}
            assert during[created[0]]["config_version"] == current[created[0]]["config_version"]
            busy = during[created[2]]
            assert busy["runtime"]["busy"] and busy["runtime"]["unknown"] and not busy["runtime"]["running"]
            assert busy["runtime"]["release"] == unchanged["runtime"]["release"]
            assert "env" not in busy and "internal-test-value" not in json.dumps(during)
            blocked = mutate(p, "bind-domains", id=created[0], domains=[], expected=400)
            assert created[2] in blocked["error"] and "deployment" in blocked["error"]
            assert "internal-test-value" not in json.dumps(blocked)
            # Availability checks stay usable even when the write slot is busy.
            check = mutate(p, "port-status", id=created[0], port=8731)
            assert not check["available"] and str(8731) in check["message"]
            marker.unlink()
            assert job.result(timeout=150)["version"] == "3.1"
        assert next(d for d in p.node("projects") if d["id"] == created[0])["runtime"]["release"] == old
        print("ok  busy_node_names_active_deploy_and_allows_port_check_without_second_change")
        restored = mutate(p, "lifecycle", id=created[2], action="rollback")
        assert restored["version"] == "3.0"
        assert restored["runtime"]["running"]
        log = p.node("events", {"target": created[2]})
        assert all(row["target"] == created[2] and row["actor"] == "owner" for row in log)
        result = log[0]
        assert result["presentation"] == {
            "key": "server.deployment.done",
            "args": {"id": created[2], "action": {"key": "server.deployment.rollback", "args": {}},
                     "version": "3.0"},
        }
        assert result["message"] == f"{created[2]} · Rollback · 3.0"
        russian = p.node("events", {"target": created[2]}, **{"X-Arivo-Language": "ru"})
        translated = next(row for row in russian if row["id"] == result["id"])
        assert translated["message"] == result["message"]
        assert translated["display"]["message"] == f"{created[2]} · Откат · 3.0"
        assert log[0]["outcome"] == "done" and any(row["outcome"] == "failed" for row in log)
        assert any(row.get("labels", {}).get("reason") == "server.deploy.build_failed"
                   for row in log if row["outcome"] == "failed")
        assert "internal-test-value" not in json.dumps(log)
        print("ok  explicit_native_rollback")
        mutate(p, "lifecycle", id=created[1], action="stop")
        mutate(p, "lifecycle", id=created[1], action="remove")
        assert created[1] not in [v["id"] for v in p.node("projects")]
        created.pop(1)
        print("ok  remove_stopped_child_preserves_siblings")
    finally:
        for key in reversed(created):
            mutate(p, "lifecycle", id=key, action="stop")


if __name__ == "__main__":
    main()
