"""End-to-end release tests for the disposable lab VMs only."""
import json
import subprocess
import time
import uuid
from lab_services import connect, root, mutate

COMPOSE = """services:
  web:
    image: arivo-test:local
    command: ["/bin/busybox", "httpd", "-f", "-p", "8900"]
    ports: ["8180:8900"]
  worker:
    image: arivo-test:local
    command: ["/bin/busybox", "sleep", "86400"]
    ports: ["8180:9908"]
"""


def place(name, contents):
    temp = "/srv/arivo/sources/" + name
    subprocess.run(["sudo", "-n", "tee", temp], input=contents.encode(),
                   stdout=subprocess.DEVNULL, check=True)
    root("chmod", "755", temp)


def main():
    p = connect()
    project = "weather" + uuid.uuid4().hex[:6]
    place("example.yaml", COMPOSE)
    place("worker", "#!/bin/sh\necho 'INFO service ready'\nexec /bin/sleep 600\n")
    configs = [
        dict(project=project, instance="prod", method="compose", service="web",
             source="example.yaml", port=8900, version="1.0"),
        dict(project=project, instance="test", method="docker", source="arivo-test:local",
             start="exec /bin/busybox sleep 3600", version="2.0"),
        dict(project=project, instance="exp", method="systemd", source="worker",
             version="3.0", env={"EXAMPLE": "internal-test-value"}),
    ]
    preview = mutate(p, "preview", config=configs[0])
    assert len(preview["changes"]) == 2
    assert root("cat", "/srv/arivo/sources/example.yaml") == COMPOSE.strip()
    created = []
    try:
        for cfg in configs:
            data = mutate(p, "deploy", config=cfg)
            created.append(data["id"])
            assert data["runtime"]["running"]
            assert data["method"] == cfg["method"]
            assert "env" not in data and "internal-test-value" not in json.dumps(data)
            print("ok  deployed_" + cfg["method"])
        projects = {row["id"]: row for row in p.node("projects")}
        assert all(projects[k]["runtime"]["running"] for k in created)
        assert len(projects[created[0]]["runtime"]["targets"]) == 2
        old = projects[created[0]]["runtime"]["release"]
        bad = configs[1] | dict(start="exit 2", version="failed")
        mutate(p, "deploy", config=bad, edit=True, expected=400)
        p.node("services", {"refresh": True})
        current = {row["id"]: row for row in p.node("projects")}
        assert current[created[1]]["runtime"]["running"]
        assert current[created[1]]["version"] == "2.0"
        assert old == current[created[0]]["runtime"]["release"]
        print("ok  failed_release_restores_only_selected_instance")
        good = configs[2] | dict(version="3.1")
        mutate(p, "deploy", config=good, edit=True)
        restored = mutate(p, "lifecycle", id=created[2], action="rollback")
        assert restored["version"] == "3.0"
        assert restored["runtime"]["running"]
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
