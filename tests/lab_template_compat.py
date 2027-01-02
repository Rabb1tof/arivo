"""Two real agent versions and a reader rollback in one disposable offline guest.

Build both private binaries using build_template_image_lab.sh. The mTLS peers
share a guest Docker daemon, but each has a different executor state directory.
"""

import json
import os
import secrets
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from http_smoke import Panel
from lab_migration import peer, purge_target
from lab_remove_instance import projects, remove
from lab_services import mutate, owner_code, require_guest, root
from lab_template_images import (
    FIRST,
    config,
    install,
    registry,
    state,
    target,
    update_arivo,
)
from lab_upgrade import INSTALLED, login_owner, publish_fixture, version


def copy(panel, node, key):
    destination = key.split(":")[0] + ":received"
    common = {"node": node, "source": "local"}
    prefix = "nodes/" + node + "/"
    request = common | {"mode": "copy", "instance": key, "as_instance": "received", "bind": 18809}
    prior = state(panel, key)
    plan = panel.send("panel/migration-review", request)
    assert plan["migration"]["volumes"]["data"] > 0
    start = common | {"id": plan["id"], "confirm_data": True, "confirm_pause": True, "confirm_parallel": True}
    try:
        panel.send("panel/migration-start", start)
        for _ in range(400):
            job = panel.send("panel/migration-status", common | {"id": plan["id"]})
            if job["state"] != "running":
                break
            time.sleep(0.5)
        assert job["state"] == "done", job["targets"][0]["message"]
        assert job["migration"]["source_running"] and job["migration"]["checks"]["isolated"]
        item = next(row for row in panel.send(prefix + "projects") if row["id"] == destination)
        assert item["runtime"]["running"] and item.get("image_tag") == prior["tag"]
        container = target(item)
        assert root("docker", "inspect", "-f", "{{.Image}}", container) == prior["image"]
        assert root("docker", "exec", container, "/bin/busybox", "cat", "/data/test-proof") == key
        assert state(panel, key)["image"] == prior["image"]
    finally:
        purge_target(panel, prefix, destination)


def backup(panel, key):
    item = projects(panel)[key]
    destination = panel.node("backup-status", {"id": key})["destination"]
    created = mutate(
        panel,
        "backup-create",
        id=key,
        running=True,
        release=item["runtime"]["release"],
        destination=destination,
        confirm=True,
    )
    assert created["created"] and not created["checked"]
    return {
        "id": key,
        "snapshot": created["snapshot"],
        "destination": destination,
        "confirm": True,
        "keep": False,
    }


def check(previous, current):
    require_guest()
    if (
        not __debug__
        or os.environ.get("ARIVO_LAB_VM") != "yes"
        or not socket.gethostname().startswith("arivo-lab-")
    ):
        raise SystemExit("Use an isolated offline guest with assertions enabled")
    assert not Path("/etc/arivo").exists() and not Path(INSTALLED).exists()
    assert not root("ip", "route", "show", "default") and not root("ip", "-6", "route", "show", "default")
    assert version(str(previous)) == "0.19.0-rc.1" and version(str(current)) == "0.20.0-rc.2"
    with tempfile.TemporaryDirectory() as tmp, registry(Path(tmp)):
        work = Path(tmp)
        key = work / "test.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)
        channel = Path(root("mktemp", "-d", "/opt/arivo-channel.XXXXXXXX"))
        publish_fixture(str(previous), key, work / "package", channel)
        setup = root("sh", str(channel / "install.sh"), "panel", "--local", "--profile", "all")
        panel = Panel("http://127.0.0.1:8731")
        password, secret = panel.enroll(owner_code(setup))
        step = update_arivo(panel, work, current, key, channel, password, secret)
        settings = {"kind": "local", "namespace": "untagged", "password": secrets.token_urlsafe(27), "keep": 6}
        mutate(panel, "backup-save", initialize=True, settings=settings, stored=True)
        catalog = install(panel, config("legacy"))
        tagged = install(panel, config("chosen", FIRST))
        for id in (catalog, tagged):
            current_app = projects(panel)[id]
            name = target(current_app)
            root("docker", "exec", name, "/bin/sh", "-ec", 'echo "$1" >/data/test-proof', "proof", id)
            assert root("docker", "inspect", "-f", "{{.Image}}", name) == state(panel, id)["image"]
        with (
            tempfile.TemporaryDirectory() as directory,
            peer(panel, Path(directory), str(previous)) as (node, _),
        ):
            request = {
                "node": node,
                "source": "local",
                "mode": "move",
                "instance": tagged,
                "as_instance": "received",
                "bind": 18809,
            }
            before = state(panel, tagged)
            refusal = panel.send("panel/migration-review", request, 400)
            assert refusal["presentation"]["key"] == "server.automation.agent_image_tags"
            assert before == state(panel, tagged) and not panel.send("nodes/" + node + "/projects")
            print("ok  0.19 mTLS peer rejected tagged transfer before export, unchanged source and start time")
            copy(panel, node, catalog)
            print("ok  catalog installation copied to 0.19 with exact image and volume proof")
        with tempfile.TemporaryDirectory() as directory, peer(panel, Path(directory)) as (node, _):
            copy(panel, node, tagged)
            print("ok  compatible mTLS peer retained the reviewed tag, exact image and data")
        remove(panel, projects(panel)[tagged], True)
        proof = backup(panel, catalog)
        assert mutate(panel, "backup-verify", **proof)["item"]["checked"]
        assert json.loads(root("arivo", "update", "status"))["rollback"]
        before = state(panel, catalog)
        root("arivo", "rollback")
        assert root("arivo", "--version") == "arivo 0.19.0-rc.1"
        delay = (step + 1) * 30 + 0.2 - time.time()
        if delay > 0:
            time.sleep(delay)
        panel.token = None
        login_owner(panel, password, secret)
        assert mutate(panel, "backup-verify", **proof)["item"]["checked"]
        assert state(panel, catalog) == before
        print("ok  the 0.19 reader verified the 0.20 catalog backup after binary rollback")


if __name__ == "__main__":
    os.umask(0o077)
    assert len(sys.argv) == 3
    check(*(Path(arg).resolve(strict=True) for arg in sys.argv[1:]))
