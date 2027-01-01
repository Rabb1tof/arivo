"""Real restic and Compose checks on the disposable GitHub runner only."""
import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
import tempfile
import uuid

from lab_remove_instance import remove
from lab_services import connect, mutate, root


def blocked_uninstall(panel, trial):
    """Keep the live trial, its receipt and an unrelated Compose stack intact."""
    project = "outside-" + uuid.uuid4().hex[:12]
    with tempfile.TemporaryDirectory() as work:
        config = Path(work) / "compose.json"
        config.write_text(json.dumps({"services": {"outside": {
            "image": "arivo-test:local", "network_mode": "none",
            "command": ["/bin/busybox", "sleep", "180"]}}}))
        compose = ["docker", "compose", "-p", project, "-f", str(config)]
        root(*compose, "up", "-d", "--no-build", "--pull", "never")
        try:
            foreign = root(*compose, "ps", "-q", "outside")
            assert foreign
            for mode in [[], ["--keep-apps"]]:
                preview = root("arivo", "uninstall", "--dry-run", *mode)
                assert trial in preview and "Panel removal is blocked" in preview
                # No --yes: even a broken guard cannot uninstall this runner.
                refused = subprocess.run(["sudo", "-n", "arivo", "uninstall", *mode],
                    stdin=subprocess.DEVNULL, capture_output=True, timeout=90, text=True)
                assert refused.returncode and trial in refused.stdout
                assert "Panel removal is blocked" in refused.stderr
                assert root(*compose, "ps", "-q", "outside") == foreign
                assert panel.node("backup-status")["trials"][0]["key"] == trial
        finally:
            root(*compose, "down", "--timeout", "2")
    print("ok  both uninstall modes preserve recovery receipts and an unrelated stack")


def rehearse(panel, app, sql=False, after_snapshot=None):
    key = app["id"]
    release = app["runtime"]["release"]
    running = app["runtime"]["running"]
    before = panel.node("backup-status", {"id": key})
    proof = dict(id=key, release=release, running=running, destination=before["destination"], confirm=True)
    for mismatch in [dict(release="stale"), dict(running=not running), dict(destination="0"*64)]:
        mutate(panel, "backup-create", expected=400, **(proof | mismatch))
    assert panel.node("backup-status", {"id": key})["total"] == before["total"]
    saved = mutate(panel, "backup-create", **proof)
    if after_snapshot:
        after_snapshot()
    assert saved["created"] and not saved["checked"] and saved["bytes"] > 0
    assert len(saved["volumes"]) == (2 if sql else 1)
    if sql and not running:
        assert not any(name.endswith(".sql") for name in saved["exports"])
    elif sql:
        assert set(saved["exports"]) == {"pg-postgres.sql", "db-mariadb.sql"}
    else:
        assert "sqlite-1.db" in saved["exports"]
    request = dict(id=key, snapshot=saved["snapshot"], destination=proof["destination"], confirm=True)
    mutate(panel, "backup-verify", **(request | {"id":"another:prod"}), expected=400)
    selected = panel.node("backup-status", {"id": key, "snapshot": saved["snapshot"], "limit": 1})
    assert selected["destination"] == proof["destination"]
    assert selected["items"][0]["snapshot"] == saved["snapshot"]
    assert selected["items"][0]["keep_allowed"] is True
    result = mutate(panel, "backup-verify", keep=True, **request)
    assert result["item"]["checked"] >= saved["created"]
    checked = result["item"]["verification"]
    assert saved["created"] <= checked["archive"] <= checked["services"] <= checked["data"]
    assert checked["data"] == result["item"]["checked"] and result["result"]["data_verified"]
    assert result["result"]["isolated"] and result["result"]["databases"] == (2 if sql else 0)
    trial = result["result"]["trial"]["key"]
    assert trial.startswith("arivo-check-")
    status = panel.node("backup-status", {"id": key, "limit": 1})
    assert status["trials"][0]["key"] == trial and not status["trials"][0]["cleanup_pending"]
    assert status["items"][0]["snapshot"] == saved["snapshot"]
    effect=panel.node("backup-status",dict(id=key,protection=True,limit=1))["protection"]
    assert effect["tested"]["snapshot"]==saved["snapshot"]
    assert effect["latest"]["matches_release"] and not effect["incomplete"]
    assert next(row for row in status["instances"] if row["id"] == key)["checked"] >= saved["created"]
    if not sql and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted":
        blocked_uninstall(panel, trial)
    def restored(service):
        container = root("docker", "ps", "-q", "--filter", "label=com.docker.compose.project="+trial,
                         "--filter", "label=com.docker.compose.service="+service)
        assert container and not root("docker", "port", container)
        return container
    if sql:
        assert root("docker","exec",restored("pg"),"psql","-U","postgres","-Atc","SELECT answer FROM proof") == "42"
        assert root("docker","exec",restored("db"),"sh","-ec",
                    'MYSQL_PWD="$MARIADB_ROOT_PASSWORD" mariadb -uroot -Nse "SELECT answer FROM demo.proof"') == "42"
    else:
        web = restored("web")
        assert root("docker", "exec", web, "/bin/busybox", "cat", "/data/proof") == "persisted"
        assert root("docker", "exec", web, "/bin/busybox", "wget", "-qO-", "http://127.0.0.1:8900/ready") == "ok"
    mutate(panel, "backup-discard", key=trial, id="another:prod", confirm=True, expected=400)
    mutate(panel, "backup-discard", key=trial, id=key, confirm=True)
    assert not panel.node("backup-status")["trials"]
    assert not root("docker", "ps", "-aq", "--filter", "name=arivo-check-")
    assert not root("docker", "volume", "ls", "-q", "--filter", "name=arivo-check-")
    assert not root("docker", "network", "ls", "-q", "--filter", "name=" + trial)
    assert not root("docker", "image", "ls", "-q", "--filter", "reference=" + trial + ":*")
    assert any(v["snapshot"] == saved["snapshot"] and v["checked"]
               for v in mutate(panel, "backup-refresh")["items"])
    current = next(r for r in panel.node("projects") if r["id"] == key)
    assert current["runtime"]["running"] is running and current["runtime"]["release"] == release


def routed_backup(panel, web, app):
    """Optional offline .test round trip on a guest provisioned with the selected proxy."""
    import socket
    mode = os.environ.get("ARIVO_TEST_BACKUP_PROXY")
    if not mode:
        return rehearse(panel, app)
    if (mode not in ("caddy", "traefik") or os.environ.get("ARIVO_LAB_VM") != "yes"
            or not socket.gethostname().startswith("arivo-lab-") or os.getuid() == 0):
        raise SystemExit("Use only an isolated Arivo guest with a cached proxy")
    assert panel.node("proxy")["engine"] == mode and not app.get("domains")
    base = "/var/lib/arivo-executor"
    # Prevent an implicit download on the test guest.
    try:
        root("test", "-s", "/usr/local/lib/arivo/" + mode)
    except subprocess.CalledProcessError:
        root("test", "-s", base + "/" + mode + ".tar.gz")
    owner = root("docker", "inspect", "-f", '{{index .Config.Labels "io.arivo.instance"}}', web)
    assert owner.startswith("arivo-") and len(owner) == 22 and all(c in "0123456789abcdef" for c in owner[6:])
    host = "copy-" + uuid.uuid4().hex[:12] + ".test"
    key = app["id"]
    container = root("docker", "inspect", "-f", "{{.Id}}", web)

    def check():
        # Inspect the executor's durable state first, before requesting a fresh inventory.
        active = json.loads(root("cat", f"{base}/instances/{owner}/active.json"))["runtime"]
        routes = json.loads(root("cat", base + "/routes.json"))
        web_ip = root("docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", container)
        assert web_ip and active["endpoint"] == web_ip + ":8900" and not active.get("publication_pending")
        route = routes.pop(host)
        assert route["enabled"] and route["instance"] == key and route["target"] == active["endpoint"]
        visible = next(p["runtime"] for p in panel.node("projects") if p["id"] == key)
        assert visible["endpoint"] == active["endpoint"] and not visible.get("publication_pending")
        probe = mutate(panel, "domain-check", domain=host)
        assert probe["local"] and probe["tls"] and probe["http_status"] < 500
        return routes

    bound = mutate(panel, "bind-domains", id=key, domains=[host])
    try:
        foreign = check()

        def verify_routes():
            assert check() == foreign

        rehearse(panel, bound, after_snapshot=verify_routes)
        print("ok  live Compose backup restores a verified .test route and preserves adjacent routes")
    finally:
        mutate(panel, "bind-domains", id=key, domains=[])
    care_after_new_leases(panel)


def care_after_new_leases(panel):
    """Offline guest only. Prime the two leases in the opposite order to Compose."""
    import socket
    import time
    from lab_remove_instance import projects, state
    if (os.environ.get("ARIVO_LAB_VM") != "yes"
            or not socket.gethostname().startswith("arivo-lab-") or os.getuid() == 0):
        raise SystemExit("Use only a disposable offline Arivo guest")

    project = "lease" + uuid.uuid4().hex[:8]
    ref = project + ":local"
    host = project + ".test"
    first = project + ":prod"
    service = dict(image="arivo-test:local", pull_policy="never", init=True, stop_grace_period="1s")
    web = dict(service, image=ref, depends_on=["api"], volumes=["data:/data"],
               command=["/bin/sh", "-ec",
                        "echo ready >/data/ready; exec /bin/busybox httpd -f -p 8900 -h /data"])
    api = dict(service, command=["/bin/sh", "-ec",
                                "echo api >/tmp/api; exec /bin/busybox httpd -f -p 8989 -h /tmp"])
    source = json.dumps({"services": {"web": web, "api": api}, "volumes": {"data": {}}})
    cfg = dict(project=project, instance="prod", method="compose", service="web",
               port=8900, health="/ready", paths=[dict(prefix="/api", service="api", port=8989)],
               source="compose.yaml", compose_yaml=source)
    root("docker", "tag", "arivo-test:local", ref)
    try:
        preview = mutate(panel, "preview", config=cfg)
        app = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
        targets = app["runtime"]["targets"]
        front = next(t.split(":", 1)[1] for t in targets if "-web-" in t)
        back = next(t.split(":", 1)[1] for t in targets if "-api-" in t)
        # No routes are attached while preparing the temporary stack.
        root("docker", "stop", "-t", "4", front, back)
        root("docker", "start", front)
        root("docker", "start", back)
        mutate(panel, "lifecycle", id=first, action="start")
        app = mutate(panel, "bind-domains", id=first, domains=[host])
        before = app["runtime"]
        root("docker", "exec", front, "/bin/sh", "-ec", "echo 42 >/data/proof")
        # Make a distinct local image without a registry, Dockerfile or network access.
        fixture = root("docker", "create", "--pull", "never", "--network", "none",
                       "arivo-test:local", "/bin/busybox", "true")
        try:
            updated = root("docker", "commit", "--change", "LABEL arivo.care=updated", fixture, ref)
        finally:
            root("docker", "rm", fixture)
        draft = panel.send("panel/care-plan", dict(
            servers=[dict(node="local", backups=[first], apps=[first])], min_free_mib=1))
        assert not draft["blocked"], draft["blocked"]
        assert [s["kind"] for s in draft["steps"]] == ["check", "backup", "verify", "app"]
        assert draft["steps"][-1]["planned"]["update"]
        panel.send("panel/care-start", dict(id=draft["id"], confirm=True, impact=True, **draft["spec"]))
        for _ in range(360):
            plan = panel.send("panel/care-status")["plan"]
            if plan["state"] not in ("waiting", "running"):
                break
            time.sleep(.5)
        assert plan["state"] == "done", [(s["kind"],s["state"],s["message"]) for s in plan["steps"]]
        assert all(s["applied"] and s["state"] == "done" for s in plan["steps"][1:])
        # The previous release's manifest retains its addresses just before
        # deployment. Compare it with the original approval, not the new image.
        prior = json.loads(root("cat", state(app) + "/" + before["release"] + "/manifest.json"))["runtime"]
        for a,b,port in [(before["endpoint"],prior["endpoint"],8900),
                         (before["path_targets"]["/api"],prior["path_targets"]["/api"],8989)]:
            assert a != b and a.endswith(":"+str(port)) and b.endswith(":"+str(port)), (a,b)
        live = projects(panel)[first]["runtime"]
        assert live["release"] != before["release"] and live["running"] and not live.get("publication_pending")
        assert root("docker", "inspect", "-f", "{{.Image}}", front) == updated
        assert root("docker", "exec", front, "/bin/busybox", "cat", "/data/proof") == "42"
        assert panel.node("backup-status", {"id": first})["items"][0]["checked"] > 0
        assert mutate(panel, "domain-check", domain=host)["tls"]
        print("ok  care backup, verification and update across changed web and API leases, both ports preserved")
    finally:
        active = projects(panel).get(first)
        if active:
            remove(panel, active, True)
        root("docker", "image", "rm", ref)


def file_backup(panel, web, app):
    status = panel.node("backup-status")
    assert status["installed"] and status["executor"]
    password = secrets.token_urlsafe(27)
    settings = dict(kind="local", namespace="test-" + uuid.uuid4().hex[:8],
                    password=password, keep=2)
    mutate(panel, "backup-save", expected=400, initialize=True, settings=settings, stored=False)
    info = mutate(panel, "backup-save", initialize=True, settings=settings, stored=True)
    assert password not in json.dumps(info) and info["settings"]["keep"] == 2
    original = root("docker", "inspect", "--format", "{{.Id}}|{{.State.StartedAt}}", web)
    elsewhere = settings | {"namespace": "other-" + uuid.uuid4().hex[:8]}
    alternative = mutate(panel, "backup-save", initialize=True, settings=elsewhere, stored=True)
    assert alternative["destination"] != info["destination"]
    for running in [True, False]:
        mutate(panel, "backup-create", expected=400, id=app["id"], release=app["runtime"]["release"],
               running=running, destination=info["destination"], confirm=True)
    assert panel.node("backup-status")["total"] == 0
    assert root("docker", "inspect", "--format", "{{.Id}}|{{.State.StartedAt}}", web) == original
    restored = mutate(panel, "backup-save", initialize=False, settings=settings, stored=True)
    assert restored["destination"] not in [alternative["destination"], info["destination"]]
    with tempfile.TemporaryDirectory() as work:
        source = Path(work) / "proof.db"
        db = sqlite3.connect(source)
        db.execute("CREATE TABLE sample AS SELECT 42 AS answer")
        db.commit()
        db.close()
        root("docker", "cp", str(source), web + ":/data/proof.db")
    # A writer outside the approved Compose project must block the copy
    # before even a brief interruption. It must not be stopped by Arivo.
    mounts = json.loads(root("docker", "inspect", "-f", "{{json .Mounts}}", web))
    volume = next(row["Name"] for row in mounts if row["Destination"] == "/data")
    foreign = root("docker", "run", "-d", "--network", "none", "-v", volume + ":/shared",
                   "arivo-test:local", "/bin/busybox", "sleep", "180")
    try:
        refusal = mutate(panel, "backup-create", expected=400, id=app["id"], release=app["runtime"]["release"],
                         running=True, destination=restored["destination"], confirm=True)
        assert "Another container" in refusal["error"] and volume in refusal["error"]
        assert root("docker", "inspect", "-f", "{{.State.Running}}", foreign) == "true"
        assert root("docker", "inspect", "--format", "{{.Id}}|{{.State.StartedAt}}", web) == original
        assert panel.node("backup-status")["total"] == 0
    finally:
        root("docker", "rm", "-f", foreign)
    print("ok  external volume writer blocks backup before downtime")
    routed_backup(panel, web, app)
    assert root("docker", "exec", web, "/bin/busybox", "cat", "/data/proof") == "persisted"
    assert password not in json.dumps(panel.node("backup-status"))
    print("ok  encrypted backup, isolated clone with SQLite, no traffic to the clone or live replacement")


def real_sql(panel):
    if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        return
    yaml = """services:
  pg:
    image: docker.io/postgres:17-alpine
    environment:
      POSTGRES_PASSWORD: ${APP_PASSWORD:?}
      PGDATA: /var/lib/postgresql/data/cluster
    volumes: [pages:/var/lib/postgresql/data]
    healthcheck:
      test: ["CMD", "pg_isready", "-h", "127.0.0.1", "-U", "postgres"]
      interval: 3s
      timeout: 3s
      retries: 30
  db:
    image: library/mariadb:11.8
    environment:
      MARIADB_ROOT_PASSWORD: ${APP_PASSWORD:?}
    volumes: [records:/var/lib/mysql]
    healthcheck:
      test: ["CMD", "healthcheck.sh", "--connect", "--innodb_initialized"]
      interval: 3s
      timeout: 3s
      retries: 30
volumes:
  pages: {}
  records: {}
"""
    config = dict(project="records"+uuid.uuid4().hex[:6], instance="test", method="compose",
                  source="compose.yaml", compose_yaml=yaml, service="pg",
                  env={"APP_PASSWORD":secrets.token_urlsafe(24)})
    preview = mutate(panel, "preview", config=config)
    app = mutate(panel, "deploy", config=config, preview=preview["hash"])
    try:
        targets = app["runtime"]["targets"]
        pg = next(t.split(":",1)[1] for t in targets if "-pg-" in t)
        db = next(t.split(":",1)[1] for t in targets if "-db-" in t)
        assert root("docker","exec",pg,"psql","-U","postgres","-Atc","SHOW data_directory") == "/var/lib/postgresql/data/cluster"
        root("docker","exec",pg,"psql","-U","postgres","-c","CREATE TABLE proof AS SELECT 42 AS answer")
        root("docker","exec",db,"sh","-ec",
             'MYSQL_PWD="$MARIADB_ROOT_PASSWORD" mariadb -uroot -e "CREATE DATABASE demo; CREATE TABLE demo.proof AS SELECT 42 AS answer"')
        rehearse(panel, app, True)
        assert root("docker","exec",pg,"psql","-U","postgres","-Atc","SELECT answer FROM proof") == "42"
        assert root("docker","exec",db,"sh","-ec",
                    'MYSQL_PWD="$MARIADB_ROOT_PASSWORD" mariadb -uroot -Nse "SELECT answer FROM demo.proof"') == "42"
        print("ok  PostgreSQL and MariaDB dumps, cold volumes, SQL responses in isolated verification")
        from lab_migration import copy_sql
        copy_sql(panel,app)
        mutate(panel, "lifecycle", id=app["id"], action="stop")
        app = next(row for row in panel.node("projects") if row["id"] == app["id"])
        assert not app["runtime"]["running"]
        rehearse(panel, app, True)
        print("ok  stopped named PostgreSQL and MariaDB volumes restore their original rows without a SQL dump")
    finally:
        remove(panel, app, True)


if __name__ == "__main__":
    real_sql(connect())
