"""Verify read-only Compose adoption on an isolated Docker VM or hosted runner."""

import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from urllib.parse import urlsplit

from http_smoke import Panel
from lab_domains import free_port
from lab_services import connect, login_again, mutate, require_guest, root

BASE = Path("/srv/arivo/sources")


@contextmanager
def directory():
    require_guest()
    project = "linked" + uuid.uuid4().hex[:10]
    folder = BASE / project
    root("mkdir", "-p", str(BASE))
    assert BASE.resolve() == BASE and not folder.exists()
    root("install", "-d", "-m", "0700", "-o", str(os.getuid()), str(folder))
    try:
        yield project, folder
    finally:
        assert folder.resolve() == folder and folder.parent == BASE and folder.name == project
        for child in folder.iterdir():
            if child.is_symlink() or child.is_file():
                child.unlink()
            else:
                shutil.rmtree(child)
        root("rmdir", str(folder))


def workload(**extra):
    return (
        dict(
            image="arivo-test:local",
            pull_policy="never",
            init=True,
            stop_grace_period="1s",
            command=["/bin/busybox", "sleep", "10800"],
        )
        | extra
    )


def inventory(panel, project):
    rows = [r for r in panel.node("services", {"refresh": True})["items"] if r["stack"] == project]
    assert rows and all(not row.get("managed_by") for row in rows)
    return dict(
        project=project,
        engine=rows[0]["docker"]["engine"],
        ids=sorted(r["docker"]["id"] for r in rows),
    )


def inventory_without_inputs(panel, project, paths):
    # Detect even a read with no mtime change. The caller has already
    # finished creating the project and opening its files in Compose.
    import ctypes
    import select

    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    assert fd >= 0
    try:
        for path in paths:
            assert libc.inotify_add_watch(fd, os.fsencode(path), 0x01 | 0x20) >= 0
        current = inventory(panel, project)
        assert not select.select([fd], [], [], 0)[0], "inventory opened a Compose input"
        return current
    finally:
        os.close(fd)


def metadata(project):
    ids = sorted(
        root(
            "docker",
            "ps",
            "-aq",
            "--no-trunc",
            "--filter",
            "label=com.docker.compose.project=" + project,
        ).splitlines()
    )
    assert ids
    rows = json.loads(root("docker", "container", "inspect", *ids))
    before = {}
    for c in rows:
        meta = {k: c[k] for k in ("Id", "Name", "RestartCount", "NetworkSettings", "Image")}
        meta["state"] = {
            k: c["State"][k] for k in ("Status", "Pid", "StartedAt", "FinishedAt", "ExitCode")
        }
        meta["ports"] = c["HostConfig"]["PortBindings"]
        meta["mounts"] = sorted(c["Mounts"], key=lambda m: m["Destination"])
        before[c["Id"]] = meta
    return before


def snapshot(panel, project, folder):
    files = {}
    for f in folder.iterdir():
        if f.is_file() and not f.is_symlink():
            st = f.stat()
            files[f.name] = (
                st.st_ino,
                st.st_mtime_ns,
                st.st_ctime_ns,
                hashlib.sha256(f.read_bytes()).digest(),
            )
    volume = root("docker", "volume", "inspect", project + "_shared", "--format", "{{.Mountpoint}}")
    return (
        metadata(project),
        files,
        (folder / "files" / "test").read_text(),
        root("cat", volume + "/test"),
        panel.node("domains"),
        panel.node("git-rule", dict(project=project)),
    )


def without_reply(panel, data):
    dest = urlsplit(panel.base)
    assert dest.hostname == "127.0.0.1" and dest.scheme == "http"
    conn = http.client.HTTPConnection(dest.hostname, dest.port, timeout=140)
    try:
        conn.request(
            "POST",
            "/api/v1/nodes/local/compose-link",
            json.dumps(data),
            {
                "Content-Type": "application/json",
                "X-Arivo": "1",
                "Origin": panel.base,
                "Authorization": "Bearer " + panel.token,
            },
        )
    finally:
        conn.close()


def bind_case(panel):
    with directory() as (project, folder):
        secret = "fixture-" + secrets.token_hex(14)
        services = {
            "api": workload(
                deploy={"replicas": 2},
                environment=["SHARED=" + "$" + "{MODE}"],
                env_file=["side.env"],
                volumes=["shared:/data", "./files:/files:ro"],
            ),
            "site": workload(ports=[f"127.0.0.1:{free_port()}:8080"]),
            "task": workload(command=["/bin/busybox", "true"], volumes=["shared:/data:ro"]),
            "parked": workload(),
        }
        cfg = {"services": services, "volumes": {"shared": {}}}
        yaml = folder / "base.yaml"
        yaml.write_text(json.dumps(cfg))
        overlay = folder / "last.yml"
        overlay.write_text(json.dumps({"services": {"api": {"expose": [8080]}}}))
        one, two = folder / "first.env", folder / "second.env"
        one.write_text("MODE=before\n")
        two.write_text("MODE=" + secret + "\n")
        side = folder / "side.env"
        side.write_text("TOKEN=" + secret + "\n")
        (folder / "files").mkdir()
        (folder / "files" / "test").write_text("outside")
        cmd = [
            "docker",
            "compose",
            "-p",
            project,
            "-f",
            str(yaml),
            "-f",
            str(overlay),
            "--env-file",
            str(one),
            "--env-file",
            str(two),
        ]
        root(*cmd, "up", "--pull", "never", "-d")
        try:
            finished = root(*cmd, "ps", "--all", "-q", "task")
            assert root("docker", "wait", finished) == "0"
            api = root(*cmd, "ps", "-q", "api").splitlines()
            assert len(api) == 2
            root("docker", "exec", api[0], "/bin/busybox", "touch", "/data/test")
            parked = root(*cmd, "ps", "-q", "parked")
            root("docker", "stop", "-t", "2", parked)
            selection = inventory_without_inputs(panel, project, [yaml, overlay, one, two, side])
            assert len(selection["ids"]) == 5
            print("ok  listing containers did not open any YAML or environment inputs")
            query = dict(project=project, selection=selection)

            def preview(obj, ready=False):
                result = panel.node("compose-review", obj)
                assert secret not in json.dumps(result) and "basis" not in result
                fields = [r["field"] for r in result["review"]["issues"]]
                assert result["ready"] == ready and bool(result["token"]) == ready, fields
                return result

            def all_links():
                response = panel.node("compose-links")
                assert secret not in json.dumps(response)
                return [link for link in response["links"] if link["project"] == project]

            before = snapshot(panel, project, folder)
            started = time.time_ns()
            checked = preview(query, True)
            assert checked["review"]["source"]["files"] == [yaml.name, overlay.name]
            assert checked["review"]["source"]["environment"] == [one.name, two.name]
            assert checked["review"]["service_files"] == {"api": ["side.env"]}
            assert checked["review"]["variables"]["api"] == ["SHARED", "TOKEN"]
            assert not all_links()
            body = dict(**query, token=checked["token"], confirm=True)
            flipped = selection | dict(
                source=dict(files=[overlay.name, yaml.name], environment=[one.name, two.name])
            )
            mutate(panel, "compose-link", expected=400, **(body | dict(selection=flipped)))
            assert not all_links()
            again = dict(body, request_id=str(uuid.uuid4()))
            peer = Panel(panel.base)
            login_again(peer, Path(os.environ["RUNNER_TEMP"]) / ".owner-fixture")
            with ThreadPoolExecutor(max_workers=3) as pool:
                drop = pool.submit(without_reply, panel, dict(body, request_id=str(uuid.uuid4())))
                primary = pool.submit(panel.node, "compose-link", again)
                duplicate = pool.submit(
                    peer.node, "compose-link", dict(body, request_id=str(uuid.uuid4()))
                )
                drop.result()
                receipt = primary.result()
                assert receipt == duplicate.result()
            assert panel.node("compose-link", again) == receipt
            (linked,) = all_links()
            assert linked["version"] == receipt["version"] and linked["ids"] == selection["ids"]
            assert not any(row["project"] == project for row in panel.node("projects"))
            linked_ref = dict(project=project, version=receipt["version"])
            new = preview(linked_ref, True)
            draft = dict(service="api", image="arivo-test:proposed", replicas=3)
            saved = mutate(panel, "compose-draft", **linked_ref, draft=draft, token=new["token"])
            ref = dict(project=project, version=saved["version"])
            plan = panel.node("compose-plan", ref)
            assert plan["plan"]["current"] and not plan["plan"]["can_apply"]
            assert sorted(plan["plan"]["affected"]) == sorted(api)
            assert plan["plan"]["downtime"] and plan["plan"]["backup"] == "unknown"
            assert secret not in json.dumps(plan)
            assert before == snapshot(panel, project, folder)
            print(
                "ok  two owners, lost reply, two replicas, exited task, cancel first plan, same PID and storage"
            )
            changed = folder / "next.yml"
            changed.write_bytes(overlay.read_bytes())
            changed.replace(overlay)
            assert not panel.node("compose-plan", ref)["plan"]["current"]
            mutate(panel, "compose-link", expected=400, **body)
            mutate(panel, "compose-unlink", expected=400, **linked_ref, confirm=True)
            mutate(panel, "compose-unlink", **ref, confirm=True)
            assert not all_links()
            mutate(panel, "compose-link", expected=400, **body)
            assert metadata(project) == before[0]
            print(
                "ok  new inode with identical content invalidates plan and unlink leaves every object intact"
            )
            reverse = dict(selection, source=dict(environment=[two.name, one.name]))
            blocked = preview(dict(project=project, selection=reverse))
            assert any(r["field"] == "environment" for r in blocked["review"]["issues"])
            side.write_text("TOKEN=changed\n")
            blocked = preview(query)
            assert any(r["field"] == "environment" for r in blocked["review"]["issues"])
            side.write_text("TOKEN=" + secret + "\n")
            yaml.write_text(json.dumps(cfg | {"volumes": {"shared": {"name": project + "_empty"}}}))
            blocked = preview(query)
            assert any(r["field"] == "volumes" for r in blocked["review"]["issues"])
            assert not root(
                "docker", "volume", "ls", "-q", "--filter", "name=" + project + "_empty"
            )
            yaml.write_text(
                json.dumps(cfg | {"volumes": {"shared": {"name": "data-" + "$" + "{MODE}"}}})
            )
            blocked = preview(query)
            assert any(
                r["field"] == "volumes" and r["proposed"] == "changed"
                for r in blocked["review"]["issues"]
            )
            yaml.write_text(json.dumps(cfg))
            original = overlay.read_text()
            overlay.write_text(json.dumps({"services": {"api": {"expose": ["8090/udp"]}}}))
            blocked = preview(query)
            assert any(
                r["field"] == "ports" and "8090/udp" in r["proposed"]
                for r in blocked["review"]["issues"]
            )
            overlay.write_text(original)
            assert before[0] == metadata(project)
            stop = time.time_ns()
            since = lambda n: f"{n // 10**9}.{n % 10**9:09}"
            log = root(
                "docker",
                "events",
                "--since",
                since(started),
                "--until",
                since(stop),
                "--filter",
                "label=com.docker.compose.project=" + project,
                "--format",
                "{{.Action}}",
            )
            assert not log.strip(), "Docker object changed during review"
            print(
                "ok  ordered dotenv, changed env_file and physical volume mismatch blocked with no Docker events"
            )
            check = preview(query, True)
            # Simulate one explicit external replacement, outside the
            # no-change window above. Other replicas must not be touched.
            root("docker", "stop", "-t", "2", api[0])
            root("docker", "rm", api[0])
            root(*cmd, "up", "-d", "--no-recreate", "--no-deps", "--pull", "never", "api")
            after = inventory(panel, project)["ids"]
            assert set(selection["ids"]) - set(after) == {api[0]}
            assert len(after) == len(selection["ids"])
            mutate(panel, "compose-link", expected=400, **query, token=check["token"], confirm=True)
            assert not all_links()
            assert secret not in json.dumps(panel.node("events"))
            print("ok  replaced container invalidates the previous confirmation before link")
        finally:
            root(*cmd, "down", "-t", "2", "-v")


def source_case(panel):
    with directory() as (project, folder):
        marker = secrets.token_hex(18)
        service = workload(environment=["MODE=" + "$" + "{MODE}"], env_file=["side.env"])
        raw = json.dumps({"services": {"web": service}})
        file = folder / "docker-compose.yml"
        side = folder / "side.env"
        env = folder / ".env"
        file.write_text(raw)
        side.write_text("TOKEN=" + marker + "\n")
        env.write_text("MODE=" + marker + "\n")
        command = ["docker", "compose", "-p", project, "--project-directory", str(folder)]

        def check(selection, ok, **source):
            q = dict(project=project, selection=selection | dict(source=source))
            view = panel.node("compose-review", q)
            assert marker not in json.dumps(view)
            assert view["ready"] == ok, [r["field"] for r in view["review"]["issues"]]
            assert bool(view["token"]) == ok
            return view

        def start(args, raw=None):
            subprocess.run(
                ["sudo", "-n", *args, "up", "--pull", "never", "-d"],
                check=True,
                cwd=folder,
                input=raw,
                text=True,
                capture_output=True,
                timeout=140,
            )
            return inventory(panel, project)

        def stop():
            root("docker", "compose", "-p", project, "-f", str(file), "down", "-t", "2", "-v")

        default = command + ["-f", str(file)]
        chosen = start(default)
        try:
            assert inventory_without_inputs(panel, project, [file, env, side]) == chosen
            before = metadata(project)
            view = check(chosen, True)
            assert view["review"]["source"]["environment"] == [".env"]
            assert view["review"]["service_files"] == {"web": ["side.env"]}
            # File drift before the first link must not be trusted just because
            # the network name, ID, ownership labels and endpoints still match.
            changed = {"services": {"web": service}, "networks": {"default": {"internal": True}}}
            file.write_text(json.dumps(changed))
            try:
                mismatch = check(chosen, False)
                assert any(row["field"] == "network" for row in mismatch["review"]["issues"])
                assert metadata(project) == before
            finally:
                file.write_text(raw)
            print("ok  a network isolation mismatch blocks linking without touching running containers")
            env.unlink()
            check(chosen, False)
            env.write_text("MODE=\n")
            check(chosen, False)
            env.write_text("MODE=" + marker + "\n")
            side.chmod(0)
            check(chosen, False)
            side.chmod(0o600)
            file.write_text(
                json.dumps(
                    {
                        "include": ["https://elsewhere.invalid/ignored.yml"],
                        "services": {"web": service},
                    }
                )
            )
            check(chosen, False)
            file.write_text(json.dumps({"version": "unrecognised", "services": {"web": service}}))
            check(chosen, False)
            file.write_text(raw)
            other = folder / "compose.yaml"
            other.write_text(raw)
            check(chosen, False, directory=str(folder))
            check(chosen, True, directory=str(folder), files=[file.name])
            other.unlink()
            changed = folder / "moved.yml"
            file.rename(changed)
            check(chosen, False)
            check(chosen, True, directory=str(folder), files=[changed.name])
            changed.rename(file)
            assert before == metadata(project)
            print(
                "ok  docker-compose.yml, default .env, service file, relocation, ambiguity and denied sources"
            )
        finally:
            stop()
        chosen = start(["env", "MODE=shell-override", *default])
        try:
            before = metadata(project)
            check(chosen, False)
            assert before == metadata(project)
            print("ok  shell substitution is not inferred from the live container")
        finally:
            stop()
        chosen = start(command + ["-f", "-"], raw)
        try:
            before = metadata(project)
            check(chosen, False)
            check(chosen, True, directory=str(folder), files=[file.name])
            assert before == metadata(project)
            print("ok  stdin needs a separate explicit source")
        finally:
            stop()
        file.rename(folder / "compose.yaml")
        file = folder / "compose.yaml"
        overlay = folder / "compose.override.yaml"
        overlay.write_text(json.dumps({"services": {"web": {"environment": ["EXTRA=applied"]}}}))
        chosen = start(command)
        try:
            before = metadata(project)
            assert check(chosen, True)["review"]["source"]["files"] == [file.name, overlay.name]
            check(chosen, False, files=[file.name])
            assert before == metadata(project)
            print("ok  Compose default override is part of the ordered source")
        finally:
            stop()
        overlay.unlink()
        file = file.rename(folder / "custom.yml")
        alt = folder / "other.env"
        alt.write_text("MODE=custom\n")
        chosen = start(
            ["env", "COMPOSE_FILE=" + str(file), "COMPOSE_ENV_FILES=" + str(alt), *command]
        )
        try:
            before = metadata(project)
            view = check(chosen, True)
            assert view["review"]["source"]["files"] == [file.name]
            assert view["review"]["source"]["environment"] == [alt.name]

            def git(*args):
                return subprocess.check_output(
                    [
                        "git",
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@example.invalid",
                        *args,
                    ],
                    cwd=folder,
                    text=True,
                    stderr=subprocess.DEVNULL,
                ).strip()

            git("init", "--template=", "--initial-branch=main")
            git("add", file.name)
            git("commit", "-m", "fixture")
            rev = git("rev-parse", "HEAD")
            check(chosen, False)
            reviewed = check(chosen, True, commit=rev)
            git("commit", "--allow-empty", "-m", "next")
            mutate(
                panel,
                "compose-link",
                expected=400,
                project=project,
                selection=chosen | dict(source=dict(commit=rev)),
                token=reviewed["token"],
                confirm=True,
            )
            assert before == metadata(project)
            assert not any(r["project"] == project for r in panel.node("compose-links")["links"])
            print(
                "ok  COMPOSE_FILE and COMPOSE_ENV_FILES, concurrent change to confirmed Git revision"
            )
        finally:
            stop()


def run():
    require_guest()
    panel = connect()
    assert panel.send("panel/nodes")[0]["broker"] is True
    bind_case(panel)
    source_case(panel)


if __name__ == "__main__":
    run()
