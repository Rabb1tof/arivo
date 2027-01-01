"""Delete only fresh test instances on a disposable installed Arivo guest."""

import hashlib
import json
import os
from pathlib import Path
import re
import uuid

from http_smoke import Panel
from lab_access import request
from lab_deploy import place
from lab_domains import assert_closed, fetch_ip, free_port
from lab_proxy_wire import eventually
from lab_services import login_again, mutate, require_guest, root, stoppable


COMPOSE = """services:
  web:
    image: arivo-test:local
    pull_policy: never
    command: ["/bin/sh", "-ec", "echo ready >/data/ready; exec /bin/busybox httpd -f -p 8900 -h /data"]
    init: true
    stop_grace_period: 1s
    volumes: ["data:/data"]
volumes:
  data: {}
"""
NATIVE = """#!/bin/sh
echo ready > "$STATE_DIRECTORY/proof"
exec /bin/sleep 900
"""


def key(app):
    return "arivo-" + hashlib.sha256(app["id"].encode()).hexdigest()[:16]


def state(app):
    return "/var/lib/arivo-executor/instances/" + key(app)


def deploy(panel, config):
    app = mutate(panel, "deploy", config=config)
    assert app["id"] == config["project"] + ":" + config["instance"]
    assert app["runtime"]["running"] and re.fullmatch(r"[a-f0-9]{32}", app["runtime"]["release"])
    return app


def removal(panel, app, purge):
    others = sorted(row["instance"] for row in projects(panel).values()
                    if row["project"] == app["project"] and row["id"] != app["id"])
    return dict(id=app["id"], confirmation=app["id"], delete_data=purge,
                expected_publish=app["publish"], expected_others=others,
                expected_release=app["runtime"]["release"],
                expected_changed=app["runtime"]["changed"], previous_domains=app["domains"])


def projects(panel):
    return {row["id"]: row for row in panel.node("projects")}


def check_receipt(app):
    directory = state(app)
    assert root("cat", directory + "/removed") == app["id"]
    root("test", "!", "-e", directory + "/active.json")
    root("test", "!", "-e", directory + "/" + app["runtime"]["release"])


def remove(panel, app, purge):
    result = mutate(panel, "remove-instance", **removal(panel, app, purge))
    assert result["removed"] is True and result["delete_data"] is purge
    assert not result.get("cleanup_pending") and not result.get("warning"), result.get("warning")
    assert app["id"] not in projects(panel)
    check_receipt(app)
    if purge:
        root("test", "!", "-e", state(app) + "/retained.json")


def native_cases(panel, project, source):
    config = dict(project=project, method="systemd", source=source)
    prod = deploy(panel, dict(**config, instance="prod"))
    child = deploy(panel, dict(**config, instance="dev"))

    def pid(app):
        unit = key(app) + ".service"
        assert app["runtime"]["targets"] == ["systemd:" + unit]
        assert root("cat", "/var/lib/" + key(app) + "/proof") == "ready"
        value = int(root("systemctl", "show", "-p", "MainPID", "--value", unit))
        assert value > 0
        return value

    before = pid(prod), pid(child)
    args = removal(panel, prod, True)
    mutate(Panel(panel.base), "remove-instance", expected=401, **args)
    panel.node("remove-instance", dict(**args, request_id=str(uuid.uuid4())), expected=403,
               Origin="http://127.0.0.1:9")
    for missing in args:
        mutate(panel, "remove-instance", expected=400,
               **{k: v for k, v in args.items() if k != missing})
    for stale in [dict(confirmation=child["id"]), dict(delete_data="false"),
                  dict(expected_release=child["runtime"]["release"]),
                  dict(expected_publish=18080), dict(expected_others=[]),
                  dict(expected_changed=args["expected_changed"] - 1),
                  dict(previous_domains=[project + ".test"])]:
        mutate(panel, "remove-instance", expected=400, **(args | stale))
    assert before == (pid(prod), pid(child))
    print("ok  removal_requires_owner_origin_explicit_choice_and_fresh_instance")

    home = "/var/lib/" + key(prod)
    foreign = project + "-foreign"
    assert not root("docker", "volume", "ls", "-q", "--filter", "name=^" + foreign + "$")
    root("docker", "volume", "create", "--driver", "local", "--opt", "type=none",
         "--opt", "o=bind", "--opt", "device=" + home, foreign)
    try:
        rejected = mutate(panel, "remove-instance", expected=400, **args)
        assert rejected["presentation"]["key"] == "server.installer.shared"
        assert before == (pid(prod), pid(child))
    finally:
        root("docker", "volume", "rm", foreign)
    print("ok  foreign_docker_bind_volume_blocks_deleting_the_systemd_state_directory")

    root("touch", home + "/retained")
    uid = root("stat", "-c", "%u", home)
    remove(panel, prod, False)
    root("test", "-f", home + "/retained")
    restored = deploy(panel, dict(**config, instance="prod"))
    assert restored["runtime"]["release"] != prod["runtime"]["release"]
    assert root("stat", "-c", "%u", home) == uid and int(uid) != 0
    root("test", "-f", home + "/retained")
    remove(panel, restored, True)
    assert pid(child) == before[1]
    stopped = mutate(panel, "lifecycle", id=child["id"], action="stop")
    assert stopped["id"] == child["id"] and not stopped["runtime"]["running"]
    remove(panel, stopped, True)
    for app in [prod, child]:
        root("test", "!", "-e", "/etc/systemd/system/" + key(app) + ".service")
        root("test", "!", "-e", "/var/lib/" + key(app))
    print("ok  remove_running_systemd_prod_and_last_stopped_child")
    return restored, stopped


def docker_cases(panel, project):
    config = dict(project=project, instance="prod", method="docker", source="arivo-test:local",
                  start="echo docker >/tmp/ready; " + stoppable("/bin/busybox httpd -f -h /tmp -p 8088"),
                  port=8088, health="/ready", publish=free_port(), domains=[project + ".test"])
    app = deploy(panel, config)
    assert fetch_ip(app, "/ready", "127.0.0.1") == "docker"
    assert request(config["domains"][0], "/ready").strip() == b"docker"
    assert root("docker", "inspect", "-f", "{{.State.Running}}", container(app)) == "true"
    remove(panel, app, True)
    check_released(panel, app)
    print("ok  remove_last_running_standalone_docker_releases_published_port_and_domain")
    return (app,)


def container(app):
    name = app["runtime"]["primary"].removeprefix("docker:")
    assert root("docker", "inspect", "-f", '{{index .Config.Labels "io.arivo.instance"}}',
                name) == key(app)
    return name


def volume(app):
    name = root("docker", "inspect", "-f",
                '{{range .Mounts}}{{if eq .Destination "/data"}}{{.Name}}{{end}}{{end}}',
                container(app))
    assert name == key(app) + "_data"
    return name


def check_released(panel, app):
    host, port = app["domains"][0], app["publish"]
    assert_closed(port)
    assert mutate(panel, "port-status", port=port)["available"]
    assert not any(rule["host"] == host for rule in panel.node("domains"))
    assert not any(row["owner"] == app["id"] for row in panel.node("proxy")["sites"])
    assert not root("docker", "ps", "-aq", "--filter", "label=io.arivo.instance=" + key(app))


def compose_cases(panel, project, source, native_source):
    common = dict(project=project, method="compose", service="web", source=source, port=8900,
                  health="/ready")
    host = project + ".test"
    config = dict(**common, instance="prod", domains=[host], publish=free_port())
    sibling = deploy(panel, dict(**common, instance="other"))
    other, other_volume = container(sibling), volume(sibling)
    other_pid = root("docker", "inspect", "-f", "{{.State.Pid}}", other)
    root("docker", "exec", other, "/bin/sh", "-ec", "echo sibling >/data/proof")

    prod = deploy(panel, config)
    web, data = container(prod), volume(prod)
    before = root("docker", "inspect", "-f", "{{.State.Pid}}", web)
    assert int(before) > 0 and int(other_pid) > 0 and data != other_volume
    root("docker", "exec", web, "/bin/sh", "-ec", "echo original >/data/proof")
    assert request(host, "/proof").strip() == b"original"
    assert fetch_ip(prod, "/proof", "127.0.0.1") == "original"
    reader = root("docker", "run", "--pull=never", "--network=none", "--read-only",
                  "--cap-drop=ALL", "--mount", f"type=volume,src={data},dst=/reader,readonly",
                  "-d", "arivo-test:local", "/bin/busybox", "sleep", "600")
    assert re.fullmatch(r"[a-f0-9]{64}", reader)
    try:
        denied = mutate(panel, "remove-instance", expected=400, **removal(panel, prod, True))
        assert "an unrelated container" in denied["error"]
        assert root("docker", "inspect", "-f", "{{.State.Pid}}", web) == before
        assert projects(panel)[prod["id"]]["runtime"]["running"]
        assert request(host, "/proof").strip() == b"original"
        remove(panel, prod, False)
        assert root("docker", "exec", reader, "/bin/busybox", "cat", "/reader/proof") == "original"
    finally:
        root("docker", "container", "rm", "--force", reader)
    check_released(panel, prod)
    receipt = json.loads(root("cat", state(prod) + "/retained.json"))
    assert set(receipt["volumes"]) == {data} and not receipt["pending"]
    assert re.fullmatch(r"[a-f0-9]{64}", receipt["volumes"][data])
    print("ok  shared_volume_blocks_purge_before_stop_and_survives_keep")

    mutate(panel, "deploy", expected=400, config=dict(project=project, instance="prod",
                                                      method="systemd", source=native_source))
    restored = deploy(panel, config)
    assert restored["runtime"]["release"] != prod["runtime"]["release"]
    assert restored["id"] == prod["id"] and volume(restored) == data
    root("test", "!", "-e", state(restored) + "/removed")
    mutate(panel, "remove-instance", expected=400, **removal(panel, prod, True))
    assert request(host, "/proof").strip() == b"original"
    remove(panel, restored, True)
    check_released(panel, restored)
    assert not root("docker", "volume", "ls", "-q", "--filter", "name=^" + data + "$")
    assert root("docker", "inspect", "-f", "{{.State.Pid}}", other) == other_pid
    assert volume(sibling) == other_volume
    rebound = mutate(panel, "bind-domains", id=sibling["id"], domains=[host])
    stale = removal(panel, rebound, True)
    rebound = mutate(panel, "bind-domains", id=sibling["id"], publish=config["publish"])
    assert stale["expected_release"] == rebound["runtime"]["release"]
    mutate(panel, "remove-instance", expected=400, **stale)
    assert rebound["id"] == sibling["id"] and rebound["runtime"]["running"]
    assert request(host, "/proof").strip() == b"sibling"
    assert fetch_ip(rebound, "/proof", "127.0.0.1") == "sibling"
    remove(panel, rebound, True)
    check_released(panel, rebound)
    assert not root("docker", "volume", "ls", "-q", "--filter", "name=^" + other_volume + "$")
    print("ok  compose_reinstall_purge_preserves_sibling_and_frees_domain_and_port")
    return restored, rebound


def long_compose_names(panel, prefix):
    # Compose adds the project name, separators and replica number. Exercise
    # both the primary and secondary targets on either side of 64 bytes.
    removed = []
    for size in (39, 40, 64):
        services = ["a" * size, "b" * size]
        yaml = "services:\n" + "".join(f"""  {service}:
    image: arivo-test:local
    pull_policy: never
    init: true
    command: ["/bin/busybox", "sleep", "600"]
    stop_grace_period: 1s
""" for service in services)
        config = dict(project=f"{prefix}-long{size}", instance="prod", method="compose",
                      service=services[0], source="compose.yaml", compose_yaml=yaml)
        preview = mutate(panel, "preview", config=config)
        app = mutate(panel, "deploy", config=config, preview=preview["hash"])
        targets = app["runtime"]["targets"]
        assert len(targets) == 2 and app["runtime"]["primary"] in targets
        for target in targets:
            name = target.removeprefix("docker:")
            assert len(name) == size + 25
            assert root("docker", "inspect", "-f", '{{index .Config.Labels "io.arivo.instance"}}', name) == key(app)
        actual = projects(panel)[app["id"]]["runtime"]
        assert actual["running"] and not actual.get("unknown")
        assert mutate(panel, "verify-instance", id=app["id"], release=actual["release"]) is True
        stopped = mutate(panel, "lifecycle", id=app["id"], action="stop")
        assert not stopped["runtime"]["running"]
        assert not root("docker", "ps", "-aq", "--filter", "label=io.arivo.instance=" + key(app))
        restarted = mutate(panel, "lifecycle", id=app["id"], action="start")
        assert restarted["runtime"]["running"]
        remove(panel, restarted, True)
        assert not root("docker", "ps", "-aq", "--filter", "label=io.arivo.instance=" + key(app))
        removed.append(app)
    print("ok  compose_primary_and_worker_names_of_39_40_64_bytes_are_manageable")
    return tuple(removed)


def restart_panel(panel, path):
    # Keep the existing CI owner. Never request a recovery code after restart.
    owner = json.loads(path.read_text())
    assert owner["token"] == panel.token
    root("systemctl", "restart", "arivo.service")
    assert eventually(lambda: panel.send("auth/status"))["registered"]
    panel.node("overview", expected=401)
    panel.token = None
    login_again(panel, path)


def main():
    require_guest()
    assert os.environ.get("ARIVO_LAB_VM") == "yes" or os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    os.environ["no_proxy"] = "127.0.0.1,localhost"
    # lab_domains has already installed the gateway. No image or proxy downloads.
    root("test", "-x", "/usr/local/lib/arivo/caddy")
    image = root("docker", "image", "inspect", "-f", "{{.Id}}", "arivo-test:local")
    fixture = Path(os.environ.get("RUNNER_TEMP", ".")) / ".owner-fixture"
    assert fixture.is_file() and not fixture.is_symlink()
    panel = Panel("http://127.0.0.1:8731")
    panel.token = json.loads(fixture.read_text())["token"]
    before = set(projects(panel))
    pending = json.loads(root("arivo", "removals"))
    assert pending == panel.send("panel/removal-pending") and pending["items"] == []
    domains = panel.node("domains")
    prefix = "remove" + uuid.uuid4().hex[:12]
    assert not any(app.startswith(prefix) for app in before)
    sources = {}
    try:
        for contents in [NATIVE, COMPOSE]:
            path = root("mktemp", "/srv/arivo/sources/remove-XXXXXXXXXXXX")
            assert re.fullmatch(r"/srv/arivo/sources/remove-[A-Za-z0-9]{12}", path)
            sources[path] = contents
            place(Path(path).name, contents)
        native, stack = [Path(path).name for path in sources]
        removed = native_cases(panel, prefix + "-native", native)
        removed += docker_cases(panel, prefix + "-docker")
        removed += compose_cases(panel, prefix + "-stack", stack, native)
        removed += long_compose_names(panel, prefix)
        from lab_docker_logs import main as verify_docker_logs
        verify_docker_logs(panel)
        restart_panel(panel, fixture)
        assert set(projects(panel)) == before
        assert json.loads(root("arivo", "removals")) == panel.send("panel/removal-pending") == pending
        assert panel.node("domains") == domains
        for app in removed:
            check_receipt(app)
        assert root("docker", "image", "inspect", "-f", "{{.Id}}", "arivo-test:local") == image
    finally:
        for path, contents in sources.items():
            root("test", "!", "-L", path)
            assert root("sha256sum", path).split()[0] == hashlib.sha256(contents.encode()).hexdigest()
            root("unlink", "--", path)
    print("ok  removal_receipts_survive_restart_with_original_owner_projects_and_sources")


if __name__ == "__main__":
    main()
