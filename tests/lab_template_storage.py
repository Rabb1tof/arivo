"""Real template images on a disposable offline guest. See tests/README.md."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import tempfile
from urllib.request import urlopen
import uuid

from lab_remove_instance import projects, remove, state
from lab_services import connect, mutate, require_guest, root
from lab_upgrade import wait_until


def sql(container, database, user, statement):
    return root("docker", "exec", container, "psql", "-v", "ON_ERROR_STOP=1",
                "-U", user, "-d", database, "-Atc", statement)


def immich_database():
    # Start just the database service from the real, unmodified Compose file.
    project = "immichdb" + uuid.uuid4().hex[:8]
    with tempfile.TemporaryDirectory() as work:
        env = Path(work) / ".env"
        env.write_text("DB_PASSWORD=" + secrets.token_hex(24) + "\n")
        cmd = ["docker", "compose", "--env-file", str(env), "-p", project,
               "-f", "templates/immich/compose.yaml"]
        previous = None
        for _ in range(2):
            root(*cmd, "up", "-d", "--no-build", "--pull", "never", "--no-deps", "database")
            current = root(*cmd, "ps", "-q", "database")
            assert current and current != previous
            wait_until(lambda: root("docker", "inspect", "-f", "{{.State.Health.Status}}", current) == "healthy")
            mounts = json.loads(root("docker", "inspect", "-f", "{{json .Mounts}}", current))
            assert [(m["Name"], m["Destination"]) for m in mounts if m["Type"] == "volume"] == [
                (project + "_database", "/var/lib/postgresql")]
            assert sql(current, "immich", "postgres", "SHOW data_directory") == "/var/lib/postgresql/19/docker"
            if previous is None:
                sql(current, "immich", "postgres", "CREATE TABLE proof AS SELECT 42 AS answer")
            assert sql(current, "immich", "postgres", "SELECT answer FROM proof") == "42"
            previous = current
            root(*cmd, "down")
        print("ok  Immich PostgreSQL 19 retained the SQL row after Compose down and up")


def n8n(panel):
    name = "workflows" + uuid.uuid4().hex[:8]
    key = name + ":prod"
    assert key not in projects(panel)
    source = "templates/n8n/compose.yaml"
    env = {k: secrets.token_hex(24) for k in ("DB_PASSWORD", "N8N_ENCRYPTION_KEY", "N8N_RUNNERS_AUTH_TOKEN")}
    cfg = dict(project=name, instance="prod", method="compose", service="app", template="n8n",
               source=source, port=5678, domains=[name + ".test"], env=dict(env, TZ="UTC"))

    def install():
        preview = mutate(panel, "preview", config=cfg)
        assert preview["hash"] == hashlib.sha256(Path(source).read_bytes()).hexdigest()
        app = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
        assert app["id"] == key and app["runtime"]["running"] and not app.get("image_tag")
        names = [target.removeprefix("docker:") for target in app["runtime"]["targets"]]
        fmt = ('{{index .Config.Labels "com.docker.compose.service"}}|{{.Id}}|{{.Image}}|'
               '{{.State.Running}}|{{index .Config.Labels "org.opencontainers.image.version"}}')
        containers, images = {}, {}
        tag = app["template_images"]["catalog_tag"]
        for row in root("docker", "inspect", "-f", fmt, *names).splitlines():
            service, container, image, live, version = row.split("|")
            assert live == "true" and service not in containers
            if service in ("app", "runner"):
                assert version == tag
            containers[service], images[service] = container, image
        assert set(containers) == {"app", "runner", "db"}
        ip = root("docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
                  containers["app"])

        def healthy():
            try:
                with urlopen(f"http://{ip}:5678/healthz/readiness", timeout=2) as reply:
                    return reply.status == 200
            except OSError:
                return False

        wait_until(healthy, timeout=100)
        assert sql(containers["db"], "app", "app", "SHOW data_directory") == "/var/lib/postgresql/data"
        return app, containers, images

    app, first, before = install()
    sql(first["db"], "app", "app", "CREATE TABLE proof AS SELECT 42 AS answer")
    remove(panel, app, False)
    raw = root("cat", state(app) + "/retained.json")
    assert not any(v in raw for v in env.values())
    stored = json.loads(raw)["template_data"]
    assert stored["images"] == before
    tag = stored["tag"]
    assert tag == app["template_images"]["catalog_tag"]
    failure = mutate(panel, "preview", config=cfg | {"image_tag": "2.50.18"}, expected=400)
    assert tag in failure["error"] and key not in projects(panel)
    assert root("cat", state(app) + "/retained.json") == raw
    # Even two images with a genuine, matching version label have different
    # identities. Repoint the guest's cached alias and try an untagged install.
    def release_artifacts():
        control = state(app)
        project = Path(control).name
        files = root("find", control, "-mindepth", "1", "-printf", "%P\n")
        aliases = root("docker", "image", "ls", "--no-trunc", "--filter",
                       "reference=" + project + "-*:*", "--format", "{{.Repository}}:{{.Tag}} {{.ID}}")
        root("test", "!", "-e", "/var/lib/arivo-apps/" + project)
        return sorted(files.splitlines()), sorted(aliases.splitlines())

    baseline = release_artifacts()
    alias = "n8nio/n8n:" + tag
    original = root("docker", "image", "inspect", "-f", "{{.Id}}", alias)
    root("docker", "tag", "n8nio/runners:" + tag, alias)
    try:
        preview = mutate(panel, "preview", config=cfg)
        refused = mutate(panel, "deploy", config=cfg, preview=preview["hash"], expected=400)
        assert "original images" in refused["error"] and key not in projects(panel)
        assert root("cat", state(app) + "/retained.json") == raw
        assert release_artifacts() == baseline
    finally:
        root("docker", "tag", original, alias)
    restored, after, images = install()
    assert before == images and all(first[k] != after[k] for k in first)
    assert sql(after["db"], "app", "app", "SELECT answer FROM proof") == "42"
    print("ok  real n8n and runners matched, retained volumes rejected another tag and restored the SQL row")
    remove(panel, restored, True)


if __name__ == "__main__":
    require_guest()
    assert os.environ.get("ARIVO_LAB_VM") == "yes" and not root("ip", "route", "show", "default")
    immich_database()
    n8n(connect())
