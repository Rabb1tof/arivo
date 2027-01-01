"""An installed panel and a separate agent on a disposable Actions worker.

The nodes have different databases, executor roots, socket credentials and
instance/volume names. They share only the runner's Docker Engine, which also
lets the test assert the content of both volumes independently.
"""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import socketserver
import sqlite3
import struct
import subprocess
import tempfile
import threading
import time
from urllib.request import build_opener, ProxyHandler
import uuid

from control_scenarios import machine, policy
from lab_domains import free_port
from lab_remove_instance import remove
from lab_services import connect, mutate, require_guest, root

BIN = "/usr/local/bin/arivo"
SOURCE = """services:
  web:
    image: arivo-test:local
    pull_policy: never
    init: true
    command: ["/bin/sh", "-ec", "printf '%s' \\"$$MIGRATION_SECRET\\" | /bin/busybox sha256sum > /data/ready; exec /bin/busybox httpd -f -p 9188 -h /data"]
    stop_grace_period: 1s
    volumes: ["records:/data"]
volumes:
  records: {}
"""


class Broker(socketserver.BaseRequestHandler):
    def handle(self):
        # Run the test callback only on the destination's warm request,
        # after the source has been checked at the start of the operation.
        if self.server.reject.is_set() or self.server.before_warm is not None:
            raw = self.request.recv(4, socket.MSG_PEEK | socket.MSG_WAITALL)
            if not raw:
                return
            size = struct.unpack(">I", raw)[0]
            assert size <= 1024 * 1024
            prefix = self.request.recv(min(size + 4, 90), socket.MSG_PEEK | socket.MSG_WAITALL)
            if b'"operation":"warm"' in prefix and self.server.before_warm is not None:
                callback = self.server.before_warm
                self.server.before_warm = None
                callback()
            if b'"operation":"import"' in prefix and self.server.reject.is_set():
                self.request.recv(size + 4, socket.MSG_WAITALL)
                self.server.reject.clear()
                msg = b'{"error":"simulated unavailable destination"}'
                self.request.sendall(struct.pack(">I", len(msg)) + msg)
                return
        args = ["sudo", "-n"]
        if os.environ.get("ARIVO_CLI_PROFILE"):
            args.extend(["env", "LLVM_PROFILE_FILE=" + os.environ["ARIVO_CLI_PROFILE"]])
        args += [self.server.binary, "broker", "--uid", str(os.getuid()), "--root", self.server.directory]
        subprocess.run(args, stdin=self.request, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=360)


@contextmanager
def peer(panel, home, binary=BIN):
    directory = root("mktemp", "-d", "/run/arivo-transfer.XXXXXXXX")
    root("install", "-d", "-m", "0700", directory + "/instances")
    subprocess.run(["sudo", "-n", "tee", directory+"/gateway"], input=b"none\n",
                   stdout=subprocess.DEVNULL, check=True)
    name = "placement-" + uuid.uuid4().hex[:6]
    code = panel.send("panel/invite", dict(name=name, local=True, control=True,
                                          address=f"127.0.0.1:{free_port()}"))["code"]
    cmd = [binary, "--home", str(home)]
    join = subprocess.run(cmd + ["join", "--control", "--yes"], input=code+"\n",
                          capture_output=True, text=True, timeout=30)
    assert join.returncode == 0
    sock = str(home / "broker.sock")
    with socketserver.ThreadingUnixStreamServer(sock, Broker) as broker:
        broker.binary = binary
        broker.directory = directory
        broker.reject = threading.Event()
        worker = threading.Thread(target=broker.serve_forever, daemon=True)
        broker.before_warm = None
        worker.start()
        child = subprocess.Popen(cmd + ["agent", "--broker", sock],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        key = None
        try:
            for _ in range(120):
                key = next((r["id"] for r in panel.send("panel/nodes")
                            if r.get("name") == name and r["online"]), None)
                if key:
                    break
                time.sleep(.2)
            assert key
            yield key, broker
        finally:
            if key:
                panel.send("panel/revoke", {"id": key})
            panel.send("panel/disable-fleet")
            child.terminate()
            child.wait(timeout=12)
            broker.shutdown()
            worker.join(timeout=3)
    # This dedicated executor root belongs only to the fixture and is no
    # longer referenced by the agent. Its app was purged through the API.
    assert directory.startswith("/run/arivo-transfer.") and Path(directory).parent == Path("/run")
    root("rm", "-rf", "--one-file-system", "--", directory)


def reject_incomplete_sql(panel, node, variant):
    """Cover both static and interpolated PostgreSQL directories before downtime."""
    sibling = variant != "anonymous"
    yaml = """services:
  web:
    image: arivo-test:local
    pull_policy: never
    command: ["/bin/busybox", "sleep", "600"]
    volumes: [uploads:/data]
  pg:
    image: postgres:17-alpine
    pull_policy: never
    environment:
      POSTGRES_PASSWORD: ${APP_PASSWORD:?}
    healthcheck:
      test: ["CMD", "pg_isready", "-h", "127.0.0.1", "-U", "postgres"]
      interval: 3s
      timeout: 3s
      retries: 30
volumes:
  uploads: {}
"""
    error = "/var/lib/postgresql/data"
    env = {"APP_PASSWORD": secrets.token_urlsafe(24)}
    if sibling:
        # A genuine Hub alias and an empty volume at the image's VOLUME
        # location. The live cluster actually lives beside that volume.
        yaml = yaml.replace("image: postgres:17-alpine", "image: library/postgres:17-alpine")
        yaml = yaml.replace("    healthcheck:", """      PGDATA: /var/lib/postgresql/data-other
    volumes: [pages:/var/lib/postgresql/data]
    healthcheck:""") + "  pages: {}\n"
        error = "PGDATA"
        if variant == "interpolated":
            env["DB_DIR"] = "/var/lib/postgresql/data-other"
            yaml = yaml.replace(env["DB_DIR"], "${DB_DIR:?}")
            error = "data directory and named volumes for service pg"
    config = dict(project="mixed"+uuid.uuid4().hex[:6], instance="prod", method="compose",
                  source="compose.yaml", compose_yaml=yaml, service="web", env=env)
    preview = mutate(panel, "preview", config=config)
    app = mutate(panel, "deploy", config=config, preview=preview["hash"])
    volume = None
    try:
        pg = next(t.split(":",1)[1] for t in app["runtime"]["targets"] if "-pg-" in t)
        mounts = json.loads(root("docker","inspect","--format","{{json .Mounts}}",pg))
        candidate = next(v for v in mounts if v["Destination"] == "/var/lib/postgresql/data")
        assert candidate["Type"] == "volume"
        if sibling:
            assert candidate["Name"].endswith("_pages")
        else:
            assert len(candidate["Name"]) == 64
            assert all(c in "0123456789abcdef" for c in candidate["Name"])
            volume = candidate["Name"]
        sql = ["docker","exec",pg,"psql","-U","postgres","-Atc"]
        if sibling:
            assert root(*sql, "SHOW data_directory") == "/var/lib/postgresql/data-other"
        root(*sql, "CREATE TABLE proof AS SELECT 42 AS answer")
        def starts():
            return [root("docker","inspect","--format","{{.Id}}|{{.State.StartedAt}}",target.split(":",1)[1])
                    for target in app["runtime"]["targets"]]
        start = starts()
        refusal = panel.send("panel/migration-review",dict(node=node,source="local",mode="move",
            instance=app["id"],as_instance="received"),400)
        assert error in refusal["error"]
        def verify_refused(running):
            status = panel.node("backup-status", {"id": app["id"]})
            refused = mutate(panel, "backup-create", id=app["id"], release=app["runtime"]["release"],
                             destination=status["destination"], running=running, confirm=True, expected=400)
            assert error in refused["error"]
            assert panel.node("backup-status", {"id": app["id"]})["total"] == 0
        verify_refused(True)
        assert starts() == start
        assert root(*sql, "SELECT answer FROM proof")=="42"
        if variant != "interpolated":
            # Stopped services can be checked against literal settings only.
            mutate(panel, "lifecycle", id=app["id"], action="stop")
            app = next(row for row in panel.node("projects") if row["id"] == app["id"])
            assert not app["runtime"]["running"]
            verify_refused(False)
            assert candidate["Name"] in root("docker","volume","ls","-q").splitlines()
    finally:
        remove(panel,app,True)
        if volume and volume in root("docker","volume","ls","-q").splitlines():
            root("docker","volume","rm",volume)
    print("ok  backup and migration refuse incomplete PostgreSQL coverage before downtime", variant)


def copy_sql(panel, original):
    """Reuse the installed database images and marker rows from lab_backup."""
    with tempfile.TemporaryDirectory(prefix="arivo-sql-peer-") as home:
        with peer(panel, Path(home)) as (node, _):
            for variant in ["anonymous", "literal", "interpolated"]:
                reject_incomplete_sql(panel, node, variant)
            dest = original["project"] + ":snapshot"
            args = dict(node=node, source="local")
            prefix = "nodes/" + node + "/"
            plan = panel.send("panel/migration-review", args | dict(
                mode="copy", instance=original["id"], as_instance="snapshot"))
            assert plan["migration"]["databases"] == 2
            start = args | dict(id=plan["id"], confirm_data=True, confirm_pause=True)
            panel.send("panel/migration-start", start, 400)
            panel.send("panel/migration-start", start | {"confirm_parallel":True})
            try:
                for _ in range(600):
                    state = panel.send("panel/migration-status", args | {"id":plan["id"]})
                    if state["state"]!="running":
                        break
                    time.sleep(.5)
                assert state["state"]=="done",state["targets"][0]["message"]
                assert state["migration"]["checks"]["databases"]==2
                assert state["migration"]["source_running"]
                received = next(i for i in panel.send(prefix+"projects") if i["id"]==dest)
                for project in [original, received]:
                    containers = project["runtime"]["targets"]
                    pg = next(t.split(":",1)[1] for t in containers if "-pg-" in t)
                    db = next(t.split(":",1)[1] for t in containers if "-db-" in t)
                    assert root("docker","exec",pg,"psql","-U","postgres","-Atc","SELECT answer FROM proof")=="42"
                    assert root("docker","exec",db,"sh","-ec",
                        'MYSQL_PWD="$MARIADB_ROOT_PASSWORD" mariadb -uroot -Nse "SELECT answer FROM demo.proof"')=="42"
                print("ok  confirmed parallel SQL copy preserves PostgreSQL and MariaDB rows on both nodes")
            finally:
                purge_target(panel, prefix, dest)


def purge_target(panel, base, destination):
    for item in panel.send(base+"projects"):
        if item["id"]==destination:
            body=dict(id=destination, confirmation=destination, delete_data=True,
                expected_publish=item["publish"],expected_others=[],
                expected_release=item["runtime"]["release"],
                expected_changed=item["runtime"]["changed"],previous_domains=item["domains"],
                request_id=str(uuid.uuid4()))
            assert panel.send(base+"remove-instance",body)["removed"]


def transfer(panel, node, broker, home):
    project = "move" + uuid.uuid4().hex[:7]
    key = project + ":prod"
    destination = project + ":received"
    guard = secrets.token_hex(24)
    digest = hashlib.sha256(guard.encode()).hexdigest()
    port = free_port()
    cfg = dict(project=project, instance="prod", method="compose", service="web",
               source="compose.yaml", compose_yaml=SOURCE, port=9188,
               bind=port, health="/ready", env={"MIGRATION_SECRET": guard})
    preview = mutate(panel, "preview", config=cfg)
    app = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
    base = "nodes/" + node + "/"
    dest_port = free_port()
    args = dict(node=node, source="local")
    req = dict(args, mode="move", instance=key, as_instance="received", bind=dest_port)
    operations = []
    opener = build_opener(ProxyHandler({}))

    def http(n, path):
        with opener.open(f"http://127.0.0.1:{n}/{path}", timeout=5) as reply:
            assert reply.status == 200
            return reply.read()

    def wait(plan, expected):
        for _ in range(480):
            result = panel.send("panel/migration-status", dict(args, id=plan["id"]))
            assert guard not in json.dumps(result)
            if result["state"] != "running":
                assert result["state"] == expected, result["targets"][0]["message"]
                return result
            time.sleep(.4)
        raise AssertionError("migration did not finish")

    def issue(targets, rights):
        answer = panel.send("panel/api-keys", dict(action="create",
            name="test-" + uuid.uuid4().hex[:6],
            policy=policy(zones=["migration"],targets=[{"node":x} for x in targets],
                          rights=rights,mode="allow")))
        operations.append(answer["key"]["id"])
        return answer["token"]

    try:
        # This marker cannot be reconstructed from the deployment configuration.
        marker = secrets.token_bytes(1048576)
        (home / "proof").write_bytes(marker)
        box = app["runtime"]["primary"].removeprefix("docker:")
        root("docker", "cp", str(home / "proof"), box + ":/data/proof")
        db = home / "proof.sqlite"
        with sqlite3.connect(db) as con:
            con.executescript("CREATE TABLE sample(i INTEGER); INSERT INTO sample VALUES(42);")
        root("docker", "cp", str(db), box + ":/data/proof.sqlite")
        assert http(port, "proof") == marker
        assert http(port, "ready").decode().split()[0] == digest
        # The target uses an independent project. Attach a foreign writer to
        # the source only after the plan and initial source preflight passed.
        current = root("docker", "inspect", "-f", "{{.Id}}|{{.State.StartedAt}}", box)
        mounts = json.loads(root("docker", "inspect", "-f", "{{json .Mounts}}", box))
        volume = next(m["Name"] for m in mounts if m["Destination"] == "/data")
        foreign = []
        def attach_writer():
            foreign.append(root("docker", "run", "-d", "--network", "none", "-v", volume + ":/shared",
                                "arivo-test:local", "/bin/busybox", "sleep", "180"))
        early = panel.send("panel/migration-review", req)
        broker.before_warm = attach_writer
        try:
            panel.send("panel/migration-start", dict(args, id=early["id"], confirm_data=True,
                                                     confirm_pause=True, confirm_stop=True))
            failed = wait(early, "failed")
            assert failed["migration"]["source_running"] is True
            assert len(foreign) == 1 and root("docker", "inspect", "-f", "{{.State.Running}}", foreign[0]) == "true"
            refusal = panel.send("panel/migration-review", req, 400)
            assert "Another container" in refusal["error"] and volume in refusal["error"]
            assert root("docker", "inspect", "-f", "{{.Id}}|{{.State.StartedAt}}", box) == current
            assert http(port, "proof") == marker and not panel.send(base+"projects")
        finally:
            broker.before_warm = None
            for container in foreign:
                root("docker", "rm", "-f", container)
        print("ok  a new volume writer between review and export leaves the source running unchanged")
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            busy.listen()
            panel.send("panel/migration-review", req | {"bind": busy.getsockname()[1]}, 400)
        panel.send(base+"transfer-data", {}, 403)
        wrong = issue(["local"], ["read", "install"])
        read = issue(["local", node], ["read"])
        admin = issue(["local", node], ["read", "install"])
        route = "control/panel/migration-"
        machine(panel, wrong, route + "review", req, 403)
        plan = machine(panel, read, route + "review", req)
        assert guard not in json.dumps(plan) and plan["migration"]["volumes"]["records"] >= len(marker)
        start = dict(args, id=plan["id"], confirm_data=True, confirm_pause=True, confirm_stop=True)
        panel.send("panel/placement-start", {"id": plan["id"]}, 400)
        panel.send("panel/migration-start", start | {"confirm_pause": False}, 400)
        machine(panel, read, route + "start", start | {"request_id": str(uuid.uuid4())}, 403)
        # Interruption while writers are paused must re-enable the old service.
        broker.reject.set()
        panel.send("panel/migration-start", start)
        aborted = wait(plan, "failed")
        assert not broker.reject.is_set() and aborted["migration"]["source_running"]
        assert http(port, "proof") == marker
        assert not panel.send(base + "projects")
        print("ok  failed migration resumes original HTTP and volume and does not create target")
        rpc = dict(jsonrpc="2.0", id=7, method="tools/call",
                   params=dict(name="panel_migration_review", arguments=req))
        assert machine(panel, wrong, "mcp", rpc)["result"]["isError"]
        result = machine(panel, admin, "mcp", rpc)["result"]
        assert not result["isError"]
        plan = json.loads(result["content"][0]["text"])
        start.update(id=plan["id"], request_id=str(uuid.uuid4()))
        proposal = machine(panel, admin, route+"start", start, 202)
        assert proposal["state"] == "pending" and guard not in json.dumps(proposal)
        assert http(port, "proof") == marker
        panel.send("panel/decision", dict(id=start["request_id"], approve=True))
        moved = wait(plan, "done")
        assert moved["migration"]["source_running"] is False
        assert moved["migration"]["checks"]["isolated"]
        assert moved["migration"]["sent"] == moved["migration"]["total"] > 0
        assert moved["migration"]["target_profile"]["bind"] == dest_port
        assert http(dest_port, "ready").decode().split()[0] == digest
        assert http(dest_port, "proof") == marker
        copy = home / "received.sqlite"
        copy.write_bytes(http(dest_port, "proof.sqlite"))
        with sqlite3.connect(copy) as con:
            assert con.execute("SELECT i FROM sample").fetchone() == (42,)
        transferred = next(v for v in panel.send(base+"projects") if v["id"]==destination)
        old = next(v for v in panel.node("projects") if v["id"]==key)
        assert transferred["runtime"]["running"] and not old["runtime"]["running"]
        assert transferred["domains"] == [] and transferred["publish"] == 0
        assert guard not in json.dumps([transferred, moved, panel.send("panel/placements")])
        assert machine(panel, admin, route+"start", start)["state"] == "done"
        assert panel.send("panel/migration-start", start)["state"] == "done"
        assert panel.send(base+"projects")[0]["runtime"]["release"]==transferred["runtime"]["release"]
        print("ok  owner-approved cross-agent volume, secret hash, SQLite, HTTP, exact release and duplicate protection")
    finally:
        for key_id in operations:
            panel.send("panel/api-keys", {"action":"revoke","id":key_id})
        purge_target(panel,base,destination)
        for item in panel.node("projects"):
            if item["id"]==key:
                remove(panel,item,True)


if __name__=="__main__":
    require_guest()
    assert os.environ.get("GITHUB_ACTIONS")=="true" and os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
    current=connect()
    with tempfile.TemporaryDirectory(prefix="arivo-transfer-") as work:
        with peer(current,Path(work)) as (node_id, broker):
            transfer(current,node_id,broker,Path(work))
