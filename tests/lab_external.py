"""Black-box checks with real, owner-created containers outside Arivo."""
import json
import secrets
import subprocess
import tempfile
import time
import uuid
from ci_timing import measure
from pathlib import Path
from lab_domains import free_port
from lab_services import connect, mutate, require_guest, root, stoppable, snapshot_log
from lab_deploy import place
from lab_dependency_update import local_compose_update


def build(ref, version, broken=False):
    with tempfile.TemporaryDirectory() as work:
        cmd = "exit 12" if broken else stoppable("/bin/busybox sleep 3600")
        Path(work, "Dockerfile").write_text(
            "FROM arivo-test:local\nLABEL sample.release=" + version +
            ('\nRUN ["/bin/busybox", "rm", "/bin/sh"]' if broken else '') +
            "\nCMD " + json.dumps(["/bin/sh", "-ec", cmd]) + "\n"
        )
        subprocess.run(["sudo", "-n", "docker", "build", "--quiet", "-t", ref, work],
                       check=True, stdout=subprocess.DEVNULL)
    return root("docker", "image", "inspect", "-f", "{{.Id}}", ref)


def info(name):
    return json.loads(root("docker", "container", "inspect", name))[0]


def observe_container(panel):
    require_guest()
    name = "probe-" + uuid.uuid4().hex[:8]
    target = "docker:" + name
    port = free_port()
    marker = "frontend-" + uuid.uuid4().hex
    cid = root("docker", "run", "-d", "--name", name, "--cap-drop=ALL", "--read-only",
               "--health-cmd", "exit 1", "--health-interval=1s", "--health-retries=1",
               "-p", f"127.0.0.1:{port}:80", "arivo-test:local",
               "/bin/sh", "-ec", "echo " + marker + "; " + stoppable("/bin/busybox sleep 3600"))
    try:
        def current():
            view = panel.node("services", {"refresh":True})
            assert view["sources"]["docker"]["complete"] and view["sources"]["docker"]["at"]
            return next(s for s in view["items"] if s["id"] == target)

        deadline = time.monotonic() + 35
        while (item := current())["docker"]["health"] != "unhealthy":
            assert time.monotonic() < deadline, "missing unhealthy status"
            time.sleep(.25)
        assert item["state"] == "running" and item["running"] and not item["manage"]
        assert item["docker"]["id"] == cid and item["docker"]["checked"]
        assert {"address":"127.0.0.1","host":port,"port":80,"protocol":"tcp"} in item["docker"]["ports"]
        assert marker in snapshot_log(panel, target)
        panel.node("service-log-export", {"target":target,"container":"0"*64,"lines":500}, expected=400)
        with panel.stream("logs/" + target + "?container=" + cid) as journal:
            line = next(json.loads(v[5:]) for v in journal if v.startswith(b"data:"))
            assert marker in line["text"]
        before = info(name)["State"]["Pid"]
        mutate(panel, "service-config", id=target, container=cid, phase="running", manage=True)
        root("docker", "pause", cid)
        try:
            mutate(panel, "service-control", 400, id=target, action="stop", container=cid, phase="running")
            assert current()["state"] == "paused"
            assert info(name)["State"]["Pid"] == before
        finally:
            root("docker", "unpause", cid)
        assert current()["state"] == "running"
        mutate(panel, "service-config", id=target, manage=False)
        print("ok  docker_unhealthy_running_port_pinned_log_and_stale_command")
    finally:
        root("docker", "rm", "-fv", cid)


def observe_compose(panel):
    require_guest()
    project = "observed" + uuid.uuid4().hex[:8]
    with tempfile.TemporaryDirectory() as work, measure("compose_observation"):
        file = Path(work) / "compose.yaml"
        source = Path(work) / "shared"
        source.mkdir()
        (source / "marker").write_text("intact")
        front = "custom-" + project
        shared = {"image": "arivo-test:local", "pull_policy": "never", "init": True,
                  "command": ["/bin/sh", "-ec", "echo 'INFO active'; exec /bin/busybox sleep 1800"], "stop_grace_period": "1s"}
        file.write_text(json.dumps({"services":{
            "front": shared | {"container_name": front,"expose":["8080/tcp"]},
            "api": shared | {"volumes":["store:/data",str(source)+":/source:ro"]},
            "export": shared | {"command":["/bin/sh","-ec","echo 'INFO exported'"],"volumes":["store:/data:ro"]}},
            "volumes":{"store":{}}}))
        cmd = ["docker", "compose", "-p", project, "-f", str(file)]
        root(*cmd, "up", "-d", "--pull", "never","--scale","api=2")
        try:
            completed = root(*cmd,"ps","--all","-q","export")
            assert root("docker","wait",completed) == "0"
            ids = sorted(root(*cmd,"ps","-aq").splitlines())
            def snapshot():
                # Docker iterates a map of mount points in unspecified order.
                result = {}
                for v in json.loads(root("docker","inspect",*ids)):
                    item = {k:v[k] for k in ("Id","State","RestartCount","NetworkSettings")}
                    item["Mounts"] = sorted(v["Mounts"], key=lambda m:m["Destination"])
                    result[v["Id"]] = item
                return result
            before = snapshot()
            def rows():
                return [s for s in panel.node("services",{"refresh":True})["items"] if s["stack"]==project]
            visible = rows()
            assert sorted(s["docker"]["id"] for s in visible)==ids and len(ids)==4
            assert len({s["docker"]["engine"] for s in visible})==1 and visible[0]["docker"]["engine"]
            assert all(not s["manage"] and not s["restart"] and not s["managed_by"] for s in visible)
            web = next(s for s in visible if s["name"]==front)
            assert web["docker"]["service"]=="front" and {"port":8080,"protocol":"tcp"} in web["docker"]["ports"]
            apis = [s for s in visible if s["docker"]["service"]=="api"]
            assert sorted(s["docker"]["replica"] for s in apis)==["1","2"]
            job = next(s for s in visible if s["docker"]["service"]=="export")
            assert job["state"]=="exited" and job["docker"]["completion"]["code"]==0
            keys = [m["key"] for s in visible for m in s["docker"]["mounts"] if m["kind"]=="volume"]
            assert len(set(keys))==1 and len(keys)==3
            assert all(any(m["source"]==str(source) and not m["write"] for m in a["docker"]["mounts"])
                       for a in apis)
            def history(row):
                return panel.node("service-log-read",{"id":row["id"],"container":row["docker"]["id"],"period":900})
            free = panel.node("services")["free_logs"]
            with panel.stream("logs/"+web["id"]+"?container="+web["docker"]["id"]) as journal:
                assert "active" in next(json.loads(v[5:])["text"] for v in journal if v.startswith(b"data:"))
                past = history(job)
                assert any("exported" in line for line in past["lines"]) and past["free"]==free-1
                assert all(any("active" in line for line in history(row)["lines"]) for row in apis)
                assert panel.node("services")["free_logs"]==free-1
            deadline=time.monotonic()+15
            while panel.node("services")["free_logs"]!=free:
                assert time.monotonic()<deadline, "reader slot was not released"
                time.sleep(.2)
            events = panel.node("timeline", {"target":job["id"]})["items"]
            assert any(row["actor"]=="observed" and any(v["field"]=="container" and v["after"]==completed
                       for v in (row["changes"] or [])) for row in events)
            print("ok  docker_events_and_bounded_history_independent_of_active_reader")
            after = snapshot()
            assert sorted(after)==ids
            assert after==before, [(i, field) for i,key in enumerate(ids) for field in before[key]
                                   if after[key][field]!=before[key][field]]
            assert (source/"marker").read_text()=="intact"
            print("ok  external_compose_roles_replicas_shared_volume_stopped_consumer_no_changes")
            target = web["id"]
            mutate(panel,"service-config",id=target,container=web["docker"]["id"],phase="running",
                   expected_access="view",restart=True,manage=False)
            try:
                mutate(panel,"service-control",400,id=target,action="stop")
                mutate(panel,"service-control",400,id=target,action="update")
                assert info(front)["State"]["Pid"]==before[web["docker"]["id"]]["State"]["Pid"]
                mutate(panel,"service-restart",id=target,container=web["docker"]["id"],phase="running")
            finally:
                mutate(panel,"service-config",id=target,restart=False)
            mutate(panel,"service-restart",400,id=target)
            print("ok  restart_only_mode_denies_power_image_and_revoked_restart")
        finally:
            root(*cmd, "down", "-v", "-t", "1")


def long_container_names(panel):
    require_guest()
    prefix = "external-" + uuid.uuid4().hex + "-"
    for size in (64, 65, 89, 128):
        name = prefix.ljust(size, "x")
        target = "docker:" + name
        cid = root("docker", "run", "-d", "--name", name, "--pull=never",
                   "--network=none", "--read-only", "--cap-drop=ALL",
                   "--security-opt=no-new-privileges:true", "arivo-test:local",
                   "/bin/sh", "-ec", stoppable("/bin/busybox sleep 600"))
        try:
            def service():
                return next(row for row in panel.node("services", {"refresh": True})["items"]
                            if row["id"] == target)

            initial = service()
            assert initial["manageable"] and initial["running"] and not initial["manage"]
            mutate(panel, "service-control", 400, id=target, action="stop")
            mutate(panel, "service-config", id=target, manage=True)
            assert service()["manage"] and info(cid)["State"]["Running"]
            mutate(panel, "service-control", id=target, action="stop")
            assert not info(cid)["State"]["Running"] and not service()["running"]
            mutate(panel, "service-config", id=target, manage=False)
            assert not service()["manage"]
            mutate(panel, "service-control", 400, id=target, action="start")
            assert not info(cid)["State"]["Running"]
            print("ok  external_container_grant_stop_revoke_name_length", size)
        finally:
            root("docker", "rm", "-fv", cid)


def run():
    require_guest()
    p = connect()
    observe_container(p)
    observe_compose(p)
    from lab_compose_link import run as adoption
    adoption()
    long_container_names(p)
    prefix = "external" + uuid.uuid4().hex[:6]
    name = prefix + "-demo"
    ref = prefix + ":local"
    volume = prefix + "-store"
    secret = secrets.token_hex(16)

    def services():
        return {s["id"]: s for s in p.node("services", {"refresh": True})["items"]}

    def allow(target, enabled=True, expected=200):
        return mutate(p, "service-config", expected, id=target, manage=enabled)

    def control(target, action, expected=200, **extra):
        return mutate(p, "service-control", expected, id=target, action=action, **extra)

    def update(target, preview, expected=200, **extra):
        return control(target, "update", expected, check=preview["check"], **extra)

    unit = prefix + ".service"
    path = "/run/systemd/system/" + unit
    subprocess.run(["sudo", "-n", "tee", path], input=b"[Service]\nExecStart=/bin/sleep 1200\n",
                   stdout=subprocess.DEVNULL, check=True)
    root("systemctl", "daemon-reload")
    root("systemctl", "start", unit)
    try:
        native = "systemd:" + unit
        assert not services()[native]["manage"]
        control(native, "stop", 400)
        allow(native)
        control(native, "stop")
        assert not services()[native]["running"]
        control(native, "start")
        assert services()[native]["running"]
        control(native, "restart")
        allow(native, False)
        control(native, "stop", 400)
        assert root("systemctl", "is-active", unit) == "active"
        print("ok  external_systemd_inactive_unit_stays_addressable_and_revocable")
    finally:
        root("systemctl", "stop", unit)
        root("unlink", path)
        root("systemctl", "daemon-reload")

    old = build(ref, "1")
    target = "docker:" + name
    port = free_port()
    root("docker", "run", "-d", "--name", name, "--cap-drop=ALL", "--read-only",
         "--security-opt=no-new-privileges:true", "-p", f"127.0.0.1:{port}:8080",
         "--env", "SAMPLE=" + secret, "-v", volume + ":/data", "-v", "/anonymous", ref)
    try:
        assert not services()[target]["manage"]
        assert not any(d["id"] == target for d in p.node("projects"))
        initial = info(name)
        first = services()[target]
        assert first["docker"]["id"] == initial["Id"] and first["docker"]["health"] == "none"
        assert {"address":"127.0.0.1","host":port,"port":8080,"protocol":"tcp"} in first["docker"]["ports"]
        assert secret not in json.dumps(first)
        control(target, "stop", 400)
        control(target, "check", 400)
        assert info(name)["State"]["Pid"] == initial["State"]["Pid"]
        allow("systemd:arivo.service", expected=400)
        if "docker:arivo-panel" in services():
            allow("docker:arivo-panel", expected=400)
        allow(target)
        control(target, "stop", 400, container="f"*64, phase="running")
        control(target, "stop", 400, container=initial["Id"], phase="exited")
        root("docker", "pause", name)
        try:
            control(target, "stop", 400, container=initial["Id"], phase="running")
            assert services()[target]["state"] == "paused"
            assert info(name)["State"]["Pid"] == initial["State"]["Pid"]
        finally:
            root("docker", "unpause", name)
        assert services()[target]["state"] == "running"
        print("ok  docker_port_identity_phase_and_paused_command_guard")
        control(target, "stop")
        assert not info(name)["State"]["Running"]
        control(target, "start")
        assert info(name)["State"]["Running"]
        control(target, "restart")
        root("docker", "exec", name, "/bin/sh", "-ec",
             "echo persisted >/data/entry; echo persisted >/anonymous/entry")
        allow(target, False)
        control(target, "stop", 400)
        allow(target)
        print("ok  external_container_discovery_explicit_management_revocation_and_lifecycle")
        new = build(ref, "2")
        preview = control(target, "check")
        assert preview["available"] and preview["items"][0]["current"] == old
        assert preview["items"][0]["latest"] == new and info(name)["Id"] == initial["Id"]
        update(target, preview | {"check": "bad"}, 400)
        assert info(name)["Id"] == initial["Id"]
        assert update(target, preview)["updated"] == 1
        current = info(name)
        assert current["Id"] != initial["Id"] and current["Image"] == new
        assert services()[target]["manage"] and current["State"]["Running"]
        assert "SAMPLE=" + secret in current["Config"]["Env"]
        assert current["HostConfig"]["ReadonlyRootfs"]
        assert current["HostConfig"]["CapDrop"] == initial["HostConfig"]["CapDrop"]
        assert current["NetworkSettings"]["Ports"] == initial["NetworkSettings"]["Ports"]
        for mount in ("/data/entry", "/anonymous/entry"):
            assert root("docker", "exec", name, "/bin/busybox", "cat", mount) == "persisted"
        assert secret not in json.dumps([preview, p.node("events"), services()])
        print("ok  external_image_check_and_update_keep_ports_environment_and_both_volume_types")
        broken = build(ref, "3", broken=True)
        invalid = control(target, "check")
        assert invalid["items"][0]["latest"] == broken
        update(target, invalid, 400)
        assert info(name)["Id"] == current["Id"] and info(name)["State"]["Running"]
        assert root("docker", "exec", name, "/bin/busybox", "cat", "/data/entry") == "persisted"
        print("ok  external_failed_image_restores_running_container_and_data")
        root("docker", "rm", "-fv", name)
        root("docker", "run", "-d", "--name", name, "arivo-test:local", "/bin/busybox", "sleep", "600")
        assert not services()[target]["manage"]
        control(target, "stop", 400)
        assert info(name)["State"]["Running"]
        print("ok  reused_external_container_name_does_not_inherit_grant")
    finally:
        root("docker", "rm", "-fv", name)
        root("docker", "volume", "rm", volume)

    with tempfile.TemporaryDirectory() as work:
        project = prefix + "group"
        refs = {x: prefix + "-" + x + ":local" for x in ("front", "api")}
        original = {key: build(image, "1") for key, image in refs.items()}
        file = Path(work) / "compose.yaml"
        file.write_text(json.dumps({"services": {
            name: {"image": ref, "stop_grace_period": "1s"} for name, ref in refs.items()
        }}))
        cmd = ["docker", "compose", "-p", project, "-f", str(file)]
        root(*cmd, "up", "-d", "--pull", "never")
        try:
            names = {name: root("docker", "inspect", "-f", "{{.Name}}", root(*cmd, "ps", "-q", name))[1:]
                     for name in refs}
            rows = services()
            front, api = ["docker:" + names[k] for k in ("front", "api")]
            assert rows[front]["stack"] == rows[api]["stack"] == project
            allow(front)
            control(front, "check", 400, project=True)
            after = {key: build(image, "2") for key, image in refs.items()}
            peer = info(names["api"])
            one = control(front, "check")
            assert len(one["items"]) == 1 and update(front, one)["updated"] == 1
            assert info(names["front"])["Image"] == after["front"]
            assert info(names["api"])["Image"] == original["api"]
            assert info(names["api"])["State"]["Pid"] == peer["State"]["Pid"]
            print("ok  external_compose_update_one_service_does_not_touch_sibling")
            allow(api)
            after["front"] = build(refs["front"], "3")
            all_rows = control(front, "check", project=True)
            assert len(all_rows["items"]) == 2 and all(r["available"] for r in all_rows["items"])
            allow(api, False)
            update(front, all_rows, 400, project=True)
            assert info(names["api"])["Id"] == peer["Id"]
            allow(api)
            assert update(front, all_rows, project=True)["updated"] == 2
            for key, container in names.items():
                c = info(container)
                assert c["Image"] == after[key]
                assert c["Config"]["Labels"]["com.docker.compose.service"] == key
                assert c["NetworkSettings"]["Networks"].get(project + "_default")
                assert root(*cmd, "ps", "-q", key) == c["Id"]
            print("ok  external_compose_project_update_requires_every_service_grant")
        finally:
            root(*cmd, "down", "-t", "1")

    project = prefix + "-inside"
    image = project + ":local"
    build(image, "1")
    app = mutate(p, "deploy", config=dict(project=project, instance="prod", method="docker", source=image))
    new = build(image, "2")
    check = mutate(p, "project-version", id=app["id"])
    assert check["available"] and check["items"][0]["latest"] == new
    changed = mutate(p, "deploy", update_id=app["id"], check=check["check"])
    assert changed["runtime"]["previous"] == app["runtime"]["release"]
    assert info(changed["runtime"]["primary"].split(":", 1)[1])["Image"] == new
    restored = mutate(p, "lifecycle", id=app["id"], action="rollback")
    assert restored["runtime"]["release"] == app["runtime"]["release"]
    mutate(p, "lifecycle", id=app["id"], action="stop")
    print("ok  managed_docker_update_uses_reviewed_tag_and_keeps_rollback")

    source = prefix + ".yaml"
    document = {"services": {
        "web": {"image": image, "pull_policy": "never", "stop_grace_period": "1s"}
    }}
    place(source, json.dumps(document))
    bundle = mutate(p, "deploy", config=dict(project=project, instance="compose", method="compose",
                                            source=source, service="web"))
    candidate = build(image, "3")
    check = mutate(p, "project-version", id=bundle["id"])
    assert check["available"] and check["items"][0]["latest"] == candidate
    previous = info(bundle["runtime"]["primary"].split(":", 1)[1])["Id"]
    drift = {"services": {"web": document["services"]["web"] | {"volumes": ["fresh:/data"]}},
             "volumes": {"fresh": {}}}
    place(source, json.dumps(drift))
    blocked = mutate(p, "project-version", id=bundle["id"])
    assert blocked["kind"] == "settings" and not blocked["available"] and "check" not in blocked
    assert "fresh:/data" in json.dumps(blocked["deployment_review"])
    mutate(p, "deploy", update_id=bundle["id"], check=check["check"], expected=400)
    assert info(bundle["runtime"]["primary"].split(":", 1)[1])["Id"] == previous
    place(source, json.dumps(document))
    changed = mutate(p, "deploy", update_id=bundle["id"], check=check["check"])
    assert changed["runtime"]["previous"] == bundle["runtime"]["release"]
    assert info(changed["runtime"]["primary"].split(":", 1)[1])["Image"] == candidate
    local_compose_update(p, changed, image, build, info)
    mutate(p, "lifecycle", id=bundle["id"], action="stop")
    print("ok  managed_compose_updates_reviewed_local_images_without_registry_pull")


if __name__ == "__main__":
    run()
