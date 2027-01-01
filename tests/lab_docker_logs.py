"""Inspect and change only disposable test deployments on an installed guest."""
import json
import uuid

from lab_remove_instance import projects, remove
from lab_services import connect, mutate, require_guest, root, stoppable


def inspect(panel, target, source, driver, size, files):
    name = target.removeprefix("docker:")
    identity = "{{.Id}}|{{.Image}}|{{.State.Pid}}|{{.State.StartedAt}}"
    before = root("docker", "inspect", "-f", identity, name)
    try:
        details = panel.node("docker-logs", {"id": target})
    except AssertionError:
        # Only types of allowlisted fields. No raw inspect output in CI.
        fields = '[{{json .Id}},{{json .Name}},{{json .HostConfig.LogConfig.Type}},{{with .HostConfig.LogConfig.Config}}{{json (index . "max-size")}},{{json (index . "max-file")}}{{else}}"",""{{end}},{{with .Config.Labels}}{{json (index . "com.docker.compose.service")}},{{if index . "com.docker.compose.project"}}true{{else}}false{{end}}{{else}}"",false{{end}}]'
        raw = root("docker", "container", "inspect", "--format", fields, "--", name)
        try:
            print("inspect field types", [type(v).__name__ for v in json.loads(raw)])
        except ValueError:
            print("unexpected inspect document length", len(raw))
        raise
    assert details["id"] == target and details["source"] == source
    assert details["driver"] == driver and details["size_bytes"] == size * 1024**2
    assert details["files"] == files
    assert "private-fixture" not in json.dumps(details)
    assert root("docker", "inspect", "-f", identity, name) == before
    return before


def main(panel):
    require_guest()
    project = "rotation" + uuid.uuid4().hex[:8]
    limits = dict(size_mib=7, files=4)
    cfg = dict(project=project, instance="prod", method="docker", source="arivo-test:local",
               start=stoppable("/bin/busybox sleep 600"), log_rotation=limits)
    checked = mutate(panel, "preview", config=cfg)
    assert "7" in checked["deployment_review"]["Ротация логов Docker"]
    app = mutate(panel, "deploy", config=cfg)
    try:
        assert app["log_rotation"] == limits
        target = app["runtime"]["primary"]
        current = inspect(panel, target, "arivo", "json-file", 7, 4)
        update = dict(config=cfg | dict(log_rotation=dict(size_mib=8, files=2)),
                      edit=True, expected_config=app["config_version"])
        plan = mutate(panel, "preview", **update)
        assert "8" in plan["deployment_review"]["Ротация логов Docker"]
        assert inspect(panel, target, "arivo", "json-file", 7, 4) == current
        next_app = mutate(panel, "deploy", **update)
        assert next_app["runtime"]["release"] != app["runtime"]["release"]
        assert next_app["config_version"] != app["config_version"]
        changed = inspect(panel, target, "arivo", "json-file", 8, 2)
        assert current.split("|")[1] == changed.split("|")[1]
        assert current.split("|")[0] != changed.split("|")[0]
        mutate(panel, "deploy", **update, expected=400)
    finally:
        remove(panel, projects(panel)[app["id"]], True)

    yaml = """services:
  primary:
    image: arivo-test:local
    pull_policy: never
    command: ["/bin/busybox", "sleep", "600"]
    init: true
    stop_grace_period: 1s
  helper:
    image: arivo-test:local
    pull_policy: never
    command: ["/bin/busybox", "sleep", "600"]
    init: true
    stop_grace_period: 1s
    logging:
      driver: local
      options:
        max-size: "5m"
        max-file: "2"
"""
    stack = dict(project=project + "-stack", instance="prod", method="compose", service="primary",
                 source="compose.yaml", compose_yaml=yaml, log_rotation=limits)
    checked = mutate(panel, "preview", config=stack)
    assert "Логи Compose · helper" in checked["deployment_review"]
    assert "compose_logs" in checked["deployment_fields"]
    app = mutate(panel, "deploy", config=stack, preview=checked["hash"])
    try:
        first = app["runtime"]["primary"]
        second, = [name for name in app["runtime"]["targets"] if name != first]
        inspect(panel, first, "arivo", "json-file", 7, 4)
        inspect(panel, second, "compose", "local", 5, 2)
        mutate(panel, "lifecycle", id=app["id"], action="restart")
        inspect(panel, first, "arivo", "json-file", 7, 4)
        inspect(panel, second, "compose", "local", 5, 2)
    finally:
        remove(panel, projects(panel)[app["id"]], True)

    external = project + "-external"
    cid = root("docker", "run", "--pull=never", "--network=none", "--cap-drop=ALL", "--read-only",
               "--name", external, "--log-driver=json-file", "--log-opt=max-size=4m",
               "--log-opt=max-file=2", "--env", "PRIVATE=private-fixture", "-d",
               "arivo-test:local", "/bin/busybox", "sleep", "300")
    try:
        panel.node("services", {"refresh":True})
        inspect(panel, "docker:" + external, "external", "json-file", 4, 2)
    finally:
        root("docker", "rm", "-f", cid)
    print("ok  docker_log_limits_are_read_only_until_deploy_and_compose_logging_is_preserved")


if __name__ == "__main__":
    require_guest()
    main(connect())
