"""Verify the primary installation and first app on a machine without Docker."""
import os
import uuid
from lab_services import connect, root, mutate
from lab_deploy import place

def main():
    panel = connect()
    assert not os.path.exists("/usr/bin/docker")
    assert not os.path.exists("/var/run/docker.sock")
    assert panel.node("overview")["host"]["cores"] == 1
    name = "plain" + uuid.uuid4().hex[:6]
    place(name, "#!/bin/sh\necho 'INFO service started'\nexec /bin/sleep 600\n")
    item = mutate(panel, "deploy", config=dict(project=name, instance="prod",
                  method="systemd", source=name, cpu=0.25, memory=32))
    key = item["id"]
    try:
        assert item["runtime"]["running"]
        unit = item["runtime"]["targets"][0].split(":")[1]
        assert root("systemctl", "show", unit, "-p", "User", "--value").startswith("arivo-")
        assert root("systemctl", "show", unit, "-p", "MemoryMax", "--value") == str(32 * 1024**2)
        assert any(p["id"] == key and p["runtime"]["running"] for p in panel.node("projects"))
        print("ok  clean_server_without_docker_native_instance")
        mutate(panel, "lifecycle", id=key, action="restart")
        assert root("systemctl", "is-active", unit) == "active"
        print("ok  native_restart_without_docker")
    finally:
        mutate(panel, "lifecycle", id=key, action="stop")
    assert not os.path.exists("/var/run/docker.sock")

if __name__ == "__main__":
    main()
