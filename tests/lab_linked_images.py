"""Exercise the n8n service grouping policy with synthetic BusyBox images.

Run inside the disposable template-image lab with linked-images.yaml embedded
as the n8n recipe. Docker Compose launches three local BusyBox containers.
"""
import hashlib
import json
import os
from pathlib import Path
from urllib.request import urlopen
import uuid

from lab_registry import digest
from lab_remove_instance import projects, remove
from lab_services import mutate, require_guest, root, stoppable

OLD, NEW, DB = "2.50.19", "2.50.20", "17.12-alpine"
VERSION = "org.opencontainers.image.version"
SOURCE = hashlib.sha256(Path("tests/fixtures/linked-images.yaml").read_bytes()).hexdigest()


def image(server, base, marker, version):
    """Keep the original Linux layer and publish a distinct immutable image config."""
    manifest = json.loads(base)
    config = json.loads(server.blobs[manifest["config"]["digest"]])
    command = stoppable("/bin/busybox sleep 1800")
    if marker.startswith("app-"):
        command = (f"/bin/busybox mkdir -p /tmp/site; echo {marker} >/tmp/site/index.html; "
                   "echo ok >/tmp/site/health; " + stoppable("/bin/busybox httpd -f -p 80 -h /tmp/site"))
    labels = {"test.release": marker}
    if version is not None:
        labels[VERSION] = version
    config["config"] = {"Cmd": ["/bin/sh", "-ec", command], "Labels": labels}
    blob = json.dumps(config).encode()
    server.blobs[digest(blob)] = blob
    manifest["config"].update(digest=digest(blob), size=len(blob))
    body = json.dumps(manifest).encode()
    server.blobs[digest(body)] = body
    return body


def running(panel, key, tag, expected):
    """Read Docker's actual image IDs, labels, container IDs and start times."""
    from lab_template_images import verify_image

    app = projects(panel)[key]
    assert app["template_hash"] == SOURCE and app["image_tag"] == tag
    assert app["runtime"]["running"] and app["bind"] == 18808
    names = [target.removeprefix("docker:") for target in app["runtime"]["targets"]]
    assert len(names) == len(expected) == 3
    fmt = ('{{index .Config.Labels "com.docker.compose.service"}}|{{.Id}}|{{.Image}}|'
           '{{.State.StartedAt}}|{{.State.Running}}|{{index .Config.Labels "test.release"}}|'
           '{{index .Config.Labels "org.opencontainers.image.version"}}')
    services = {}
    for line in root("docker", "container", "inspect", "-f", fmt, *names).splitlines():
        name, container, pin, start, live, marker, version = line.split("|")
        assert live == "true" and name not in services
        assert version == (DB if name == "db" else tag)
        record = dict(container=container, start=start, image=pin, marker=marker)
        verify_image(record, expected[name], name + "-" + version)
        services[name] = record
    assert services.keys() == expected.keys()
    with urlopen("http://127.0.0.1:18808/", timeout=5) as reply:
        assert reply.read(64).decode().strip() == services["app"]["marker"]
    return app["runtime"]["release"], services


def run(panel, server, images):
    from lab_template_images import HOST, approval

    require_guest()
    assert os.environ.get("ARIVO_LAB_VM") == "yes" and not root("ip", "route", "show", "default")
    assert server.server_address == ("127.0.0.1", 54991)
    template = next(row for row in panel.node("templates") if row["id"] == "n8n")
    assert template["hash"] == SOURCE and template["template_images"]["services"] == ["app", "runner"]
    project = "linked" + uuid.uuid4().hex[:8]
    key = project + ":prod"
    assert key not in projects(panel)
    cfg = dict(project=project, instance="prod", method="compose", service="app",
               source="templates/n8n/compose.yaml", template="n8n", image_tag=OLD,
               port=80, bind=18808, health="/health")
    original = {name: image(server, images["A"], name + "-" + tag, tag)
                for name, tag in (("app", OLD), ("runner", OLD), ("db", DB))}
    assert original.keys().isdisjoint(server.groups)
    groups = {name: {DB if name == "db" else OLD: body} for name, body in original.items()}
    server.groups.update(groups)
    try:
        preview = mutate(panel, "preview", config=cfg)
        assert preview["template_hash"] == SOURCE
        assert {p["service"]: p["manifest"] for p in preview["template_pins"]} == {
            name: digest(body) for name, body in original.items()}
        installed = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
        assert installed["id"] == key
        before = running(panel, key, OLD, original)
        request = dict(id=key, image_tag=NEW)
        groups["app"][NEW] = image(server, images["A"], "app-" + NEW, NEW)
        groups["db"][DB] = image(server, images["A"], "db-moved", DB)
        offers = panel.node("template-plan", {"id": key})["tag_offers"]
        assert not offers["incomplete"] and offers["tag"] is None
        missing = panel.node("template-plan", request)
        assert any(reason["key"] == "server.recipe_update.registry" and reason["args"]["service"] == "runner"
                   for reason in missing["blocked_labels"])
        mutate(panel, "template-apply", **approval(missing), expected=400)
        assert running(panel, key, OLD, original) == before

        # A shared tag alone cannot prove the identity of the pulled runner.
        for marker, version in (("runner-mismatch", OLD), ("runner-unverified", None)):
            bad = image(server, images["A"], marker, version)
            groups["runner"][NEW] = bad
            mismatch = panel.node("template-plan", request)
            assert mismatch["changed"] and not mismatch["blocked"]
            refused = mutate(panel, "template-apply", **approval(mismatch), expected=400)
            assert refused["presentation"]["key"] == "server.recipe_update.linked_tag", refused.get("error")
            assert root("docker", "image", "inspect", "-f", '{{index .Config.Labels "test.release"}}',
                        HOST + "/runner@" + digest(bad)) == marker
            assert running(panel, key, OLD, original) == before

        groups["runner"][NEW] = image(server, images["A"], "runner-" + NEW, NEW)
        assert panel.node("template-plan", {"id": key})["tag_offers"]["tag"] == NEW
        plan = panel.node("template-plan", request)
        assert plan["changed"] and not plan["blocked"] and plan["installed"] == plan["revision"] == SOURCE
        rows = {r["service"]: r for r in plan["services"]}
        assert rows.keys() == original.keys()
        for name in ("app", "runner"):
            assert rows[name]["to"] == f"{HOST}/{name}:{NEW}"
            assert rows[name]["manifest"] == digest(groups[name][NEW])
        assert rows["db"]["current_digest"] == rows["db"]["next_digest"] == before[1]["db"]["image"]
        result = mutate(panel, "template-apply", **approval(plan))
        assert result["healthy"] and result["http"] and result["image_tag"] == NEW
        expected = {"app": groups["app"][NEW], "runner": groups["runner"][NEW], "db": original["db"]}
        release, after = running(panel, key, NEW, expected)
        assert release == result["release"] and release != before[0]
        assert after["db"]["image"] == before[1]["db"]["image"]
        print("ok  AC5 missing, mismatched and unverified runners left all services untouched. "
              "Matching pair switched with the original db image.")
    finally:
        try:
            item = projects(panel).get(key)
            if item:
                remove(panel, item, True)
        finally:
            for name in groups:
                del server.groups[name]
