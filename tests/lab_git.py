"""Local GitHub-compatible push using a temporary HTTPS origin in a lab VM."""
import base64
import hashlib
import hmac
import json
import os
import ssl
import subprocess
import tempfile
import threading
import time
import uuid
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler
from pathlib import Path
from urllib import error, request, parse
from ci_timing import measure
from lab_services import connect, root, mutate, snapshot_log
from lab_personal import polling, compose
from lab_remove_instance import remove
from lab_dependency_update import private_update, confirm


class GitEndpoint(BaseHTTPRequestHandler):
    def exchange(self):
        path = parse.urlsplit(self.path)
        access = getattr(self.server, "access", None)
        if access and path.path == "/api/v1/repos/team/sample/pulls":
            if self.headers.get("Authorization") != "token " + self.server.access:
                self.send_error(403)
                return
            body=json.dumps([{"user":{"login":"renovate[bot]"},"head":{"ref":"renovate/sample-2.x"},"base":{"ref":"main"},"number":71,"html_url":"https://other.invalid/fake"},
                             {"user":{"login":"visitor"},"head":{"ref":"dependabot/fake"},"base":{"ref":"main"},"number":72}]).encode()
            self.send_response(200)
            self.send_header("Content-Type","application/json")
            self.send_header("Content-Length",str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if access and path.path == "/api/v3/user/repos":
            if self.headers.get("Authorization") != "Bearer " + self.server.access:
                self.send_error(403)
                return
            params = parse.parse_qs(path.query)
            if params.get("visibility") != ["private"] or params.get("per_page") != ["100"]:
                self.send_error(400)
                return
            page = int(params["page"][0])
            group = "second" if page == 2 else "sample"
            body = json.dumps([
                {"full_name":"team/"+group,"clone_url":self.server.repo.replace("sample.git",group+".git"),"private":True,"default_branch":"main"},
                {"full_name":"fake","clone_url":"https://other.invalid/private.git","private":True},
                {"full_name":"public","clone_url":self.server.repo,"private":False}
            ]).encode()
            self.send_response(200)
            if page == 1:
                self.send_header("Link", '<https://other.invalid/never-follow>; rel="next"')
            self.send_header("Content-Type","application/json")
            self.send_header("Content-Length",str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if access and path.path == "/api/v1/user/repos":
            if self.headers.get("Authorization") != "token " + self.server.access:
                self.send_error(403)
                return
            body = json.dumps([{"full_name": "team/sample", "clone_url": self.server.repo, "default_branch":"main"},
                               {"full_name":"forged", "clone_url":"https://other.invalid/private.git"}]).encode()
            self.send_response(200)
            self.send_header("Content-Type","application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        writing = path.path.endswith("/git-receive-pack") or path.query == "service=git-receive-pack"
        if writing and not access:
            self.send_error(403)
            return
        if access:
            identity = ("writer:" + self.server.writer) if writing else ("reader:" + access)
            expected = "Basic " + base64.b64encode(identity.encode()).decode()
            if self.headers.get("Authorization") != expected:
                self.send_response(401)
                self.send_header("WWW-Authenticate", 'Basic realm="Private repository"')
                self.end_headers()
                return
        n = int(self.headers.get("Content-Length", 0))
        opts = dict(GIT_PROJECT_ROOT=self.server.base, GIT_HTTP_EXPORT_ALL="1",
                    PATH_INFO=path.path, QUERY_STRING=path.query, REQUEST_METHOD=self.command,
                    CONTENT_TYPE=self.headers.get("Content-Type", ""), CONTENT_LENGTH=str(n))
        if writing:
            opts.update(REMOTE_USER="writer", AUTH_TYPE="Basic")
            if self.command == "POST":
                self.server.writes += 1
        response = subprocess.run(["git", "http-backend"], input=self.rfile.read(n),
                                  capture_output=True, env=os.environ | opts, check=True).stdout
        hdr, body = response.split(b"\r\n\r\n", 1)
        self.send_response(200)
        for header in hdr.decode().splitlines():
            k, val = header.split(":", 1)
            self.send_header(k, val.strip())
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = exchange

    def log_message(self, fmt, *args):
        pass


def run(path, *args):
    with measure("git" if args[0] == "git" else None):
        return subprocess.check_output(args, cwd=path, stderr=subprocess.DEVNULL).decode().strip()


def notify(p, hook, url, branch, oid, provider="github", expected=200, updates=1, blocked_id=None):
    body = {"ref": "refs/heads/" + branch, "after": oid}
    if provider == "github":
        body["repository"] = {"clone_url": url}
        message = json.dumps(body).encode()
        mac = hmac.new(hook["secret"].encode(), message, hashlib.sha256).hexdigest()
        headers = {"X-GitHub-Event": "push", "X-Hub-Signature-256": "sha256=" + mac}
    else:
        body["project"] = {"git_http_url": url}
        message = json.dumps(body).encode()
        headers = {"X-Gitlab-Event": "Push Hook", "X-Gitlab-Token": hook["secret"]}
    before = {job["id"] for job in p.node("deployment-tasks")} if expected == 409 else set()
    push = request.Request(p.base + "/hooks/local/" + hook["id"], data=message,
                           headers={"Content-Type": "application/json", **headers})
    try:
        with request.urlopen(push, timeout=150) as response:
            if response.status == 202 and expected == 409:
                assert json.load(response)["queued"]
                deadline = time.monotonic() + 150
                while time.monotonic() < deadline:
                    current = [job for job in p.node("deployment-tasks")
                               if job["id"] not in before and job["target"] == blocked_id]
                    if current and current[0]["state"] != "running":
                        assert current[0]["state"] == "failed"
                        return
                    time.sleep(.2)
                raise AssertionError("deferred push did not report its deployment refusal")
            if response.status == 202 and expected == 200:
                receipt = json.load(response)
                assert receipt["queued"]
                deadline = time.monotonic() + 150
                # A deferred no-op has no changed revision to wait for. An
                # identical delivery must return the original receipt, not
                # an early success before the worker has finished.
                if updates == 0:
                    while time.monotonic() < deadline:
                        time.sleep(.2)
                        with request.urlopen(push, timeout=150) as repeated:
                            state = json.load(repeated)
                            assert state.get("duplicate") and state["updated"] == 0
                            if repeated.status == 200 and not state.get("queued"):
                                assert not any(item.get("repo") == url and item.get("branch") == branch
                                               and item["runtime"]["revision"] == oid for item in p.node("projects"))
                                return state
                            assert repeated.status == 202 and state["queued"]
                    raise AssertionError("deferred no-op did not finish")
                while time.monotonic() < deadline:
                    changed = [item for item in p.node("projects")
                               if item.get("repo") == url and item.get("branch") == branch
                               and item["runtime"]["revision"] == oid]
                    if len(changed) == updates and not any(
                        task["state"] == "running" for task in p.node("deployment-tasks")
                    ):
                        return {"updated": len(changed), "duplicate": bool(receipt.get("duplicate"))}
                    time.sleep(.2)
                raise AssertionError("accepted Git job did not finish")
            assert response.status == expected
            return json.load(response)
    except error.HTTPError as ex:
        assert ex.code == expected, (ex.code, expected)


def commit(path, message):
    (path / "change").write_text(message)
    run(path, "git", "add", ".")
    run(path, "git", "commit", "-m", message)
    return run(path, "git", "rev-parse", "HEAD")


def check_actions(p, url, path):
    project = "git" + uuid.uuid4().hex[:6]

    def project_rows():
        return {d["instance"]: d for d in p.node("projects") if d["project"] == project}

    common = dict(repo=url, branch="main")
    hints = mutate(p, "detect", **common)
    assert set(hints["files"]) == {"Dockerfile", "compose.yaml", "Makefile"}
    assert mutate(p, "detect", directory="manual", **common)["files"] == ["requirements.txt"]
    assert project_rows() == {}
    print("ok  git_detect_without_build")
    run(path, "git", "switch", "-c", "dev")
    prod = dict(project=project, **common, instance="prod", method="compose", service="api",
                source="compose.yaml", env={"PRIVATE": "only-in-main"})
    dev = dict(project=project, repo=url, branch="dev")
    test = dict(**dev, instance="test", method="docker", source="Dockerfile")
    exp = dict(**dev, instance="experimental", method="systemd", directory="manual",
               source="app.sh", build="chmod +x app.sh")
    try:
        for cfg in [prod, test, exp]:
            instance = mutate(p, "deploy", config=cfg)
            assert instance["runtime"]["running"]
            assert instance["runtime"]["revision"] == hints["commit"]
        initial = project_rows()
        assert p.node("git-rule", {"project": project})["rule"]["mode"] == "off"
        print("ok  git_compose_dockerfile_and_manual_subdirectory")
        rule = dict(mode="selected", branches=["dev"], max=0, watch=["test"], pattern="")
        hook = mutate(p, "save-rule", project=project, rule=rule)
        oid = commit(path, "first")
        notify(p, hook | {"secret": "wrong"}, url, "dev", oid, expected=403)
        assert project_rows() == initial
        assert notify(p, hook, url, "dev", oid)["updated"] == 1
        assert notify(p, hook, url, "dev", oid)["duplicate"] is True
        first = project_rows()
        assert first["test"]["runtime"]["revision"] == oid
        assert first["test"]["method"] == "docker" and first["test"]["version"] == oid[:12]
        history = p.node("events", {"target": first["test"]["id"]})
        assert [x["actor"] for x in history] == ["git", "owner"]
        assert oid[:12] in history[0]["message"]
        assert first["experimental"] == initial["experimental"] and first["prod"] == initial["prod"]
        print("ok  signed_git_event_updates_only_selected_instance_once")
        rule.update(watch=["experimental", "test"])
        changed = mutate(p, "save-rule", project=project, rule=rule)
        assert changed["secret"] is None and changed["id"] == hook["id"]
        oid = commit(path, "second")
        assert notify(p, hook, url, "dev", oid, "gitlab", updates=2)["updated"] == 2
        second = project_rows()
        for cfg in [test, exp]:
            item = second[cfg["instance"]]
            assert item["runtime"]["revision"] == oid and item["method"] == cfg["method"]
        assert second["prod"] == initial["prod"]
        mutate(p, "lifecycle", id=second["test"]["id"], action="rollback")
        restored = project_rows()
        assert restored["test"]["runtime"]["revision"] == first["test"]["runtime"]["revision"]
        assert restored["experimental"] == second["experimental"] and restored["prod"] == initial["prod"]
        print("ok  gitlab_two_selected_methods_and_isolated_rollback")
        # A separate administrator stopped the unit without using Arivo.
        native = second["experimental"]["runtime"]["targets"][0].removeprefix("systemd:")
        root("systemctl", "stop", native)
        p.node("services", {"refresh": True})
        stopped = project_rows()["experimental"]
        oid = commit(path, "third")
        assert notify(p, hook, url, "dev", oid)["updated"] == 1
        assert project_rows()["experimental"] == stopped and not stopped["runtime"]["running"]
        rule.update(mode="all")
        mutate(p, "save-rule", project=project, rule=rule)
        run(path, "git", "branch", "feature/blocked")
        assert notify(p, hook, url, "feature/blocked", oid, updates=0)["updated"] == 0
        assert len(project_rows()) == 3
        mutate(p, "lifecycle", id=second["experimental"]["id"], action="stop")
        print("ok  stopped_instance_and_zero_quota_remain_untouched")
        rule.update(max=1)
        new_hook = mutate(p, "save-rule", project=project, rule=rule, rotate=True)
        assert new_hook["id"] != hook["id"]
        run(path, "git", "branch", "feature/demo")
        notify(p, hook, url, "feature/demo", oid, expected=403)
        assert notify(p, new_hook, url, "feature/demo", oid)["updated"] == 1
        child = project_rows()["feature-demo"]
        assert child["automatic"] and child["method"] == "compose"
        assert not child["variables"] and not child["domains"] and child["branch"] == "feature/demo"
        run(path, "git", "branch", "feature/over-quota")
        assert notify(p, new_hook, url, "feature/over-quota", oid, updates=0)["updated"] == 0
        assert len(project_rows()) == 4 and project_rows()["prod"] == initial["prod"]
        print("ok  rotated_hook_creates_one_child_without_parent_secrets")
        only = dict(mode="existing", watch=["test"])
        for bad in (dict(max=1), dict(watch=[]), dict(watch=["missing"]), dict(branches=["dev"])):
            mutate(p, "save-rule", project=project, rule=only | bad, expected=400)
        mutate(p, "save-rule", project=project, rule=only)
        previous = project_rows()
        oid = commit(path, "selected only")
        assert notify(p, new_hook, url, "dev", oid)["updated"] == 1
        assert notify(p, new_hook, url, "feature/demo", oid, updates=0)["updated"] == 0
        assert notify(p, new_hook, url, "new-feature", oid, updates=0)["updated"] == 0
        updated = project_rows()
        assert updated.keys() == previous.keys() and updated["test"]["runtime"]["revision"] == oid
        assert all(updated[n] == previous[n] for n in updated if n != "test")
        print("ok  existing_only_rule_ignores_automatic_sibling_and_new_branches")
        oid = commit(path, "manual")
        manual = mutate(p, "deploy", update_id=updated["test"]["id"])
        assert manual["runtime"]["revision"] == oid and manual["version"] == oid[:12]
        assert manual["runtime"]["previous"] == updated["test"]["runtime"]["release"]
        assert project_rows() == updated | {"test": manual}
        print("ok  manual_git_update_reuses_one_instance_without_changing_project_rule")
        status = mutate(p, "project-version", id=manual["id"])
        assert status["kind"] == "git" and not status["available"]
        assert status["latest"] == status["current"] == oid
        wanted = commit(path, "pending")
        status = mutate(p, "project-version", id=manual["id"])
        assert status["available"] and status["latest"] == wanted
        assert project_rows()["test"] == manual
        newer = commit(path, "after confirmation")
        mutate(p, "deploy", update_id=manual["id"], check=status["check"], expected=400)
        assert project_rows()["test"] == manual
        status = mutate(p, "project-version", id=manual["id"])
        final = mutate(p, "deploy", update_id=manual["id"], check=status["check"])
        assert final["runtime"]["revision"] == newer
        assert project_rows()["prod"] == initial["prod"] and len(project_rows()) == 4
        print("ok  git_preview_checks_head_without_deploy_and_rejects_moved_branch")
        target = "build:" + final["id"]
        assert "Build completed" in snapshot_log(p, target)
        (path / "Dockerfile").write_text(
            "FROM arivo-test:local\n"
            "RUN echo snapshot-marker >&2; echo PASSWORD=sensitive-fixture >&2; exit 23\n")
        altered = commit(path, "intentionally failing Dockerfile")
        blocked = mutate(p, "project-version", id=final["id"])
        assert blocked["kind"] == "settings" and "check" not in blocked
        assert "snapshot-marker" not in json.dumps(blocked) and "sensitive-fixture" not in json.dumps(blocked)
        notify(p, new_hook, url, "dev", altered, expected=409, blocked_id=final["id"])
        assert project_rows()["test"] == final and "snapshot-marker" not in snapshot_log(p, target)
        print("ok  git_changed_dockerfile_requires_review_without_starting_a_build")
        update = p.node("dependency-plan", dict(id=final["id"], release=final["runtime"]["release"], reference="dev"))
        assert update["changed"] and "snapshot-marker" not in snapshot_log(p, target)
        failure = mutate(p, "dependency-apply", expected=400, **confirm(update))
        assert failure["code"] == "build_log" and failure["presentation"]["key"] == "server.build.failed"
        assert "snapshot-marker" not in json.dumps(failure) and "sensitive-fixture" not in json.dumps(failure)
        saved = snapshot_log(p, target)
        assert "snapshot-marker" in saved and "sensitive-fixture" not in saved
        assert project_rows()["test"] == final
        failure = mutate(p, "deploy", update_id=final["id"], expected=400)
        assert failure["code"] == "build_log" and failure["presentation"]["key"] == "server.build.failed"
        assert "snapshot-marker" not in json.dumps(failure) and "sensitive-fixture" not in json.dumps(failure)
        saved = snapshot_log(p, target)
        assert "snapshot-marker" in saved and "sensitive-fixture" not in saved
        assert project_rows()["test"] == final
        print("ok  failed_git_dockerfile_keeps_previous_instance_and_exports_sanitized_stderr")
        assert final["id"] in root("arivo", "uninstall", "--dry-run")
        assert project_rows()["test"] == final
        print("ok  uninstall_preview_accepts_instances_with_failed_build_logs")
    finally:
        for item in project_rows().values():
            if item["runtime"]["running"]:
                mutate(p, "lifecycle", id=item["id"], action="stop")


def dependency_branch(panel, server, item, found):
    source = item["runtime"]["revision"]
    path = Path(server.base) / "team" / "sample.git"
    query = dict(id=item["id"], artifact=source, base="main", release=found["release"],
                 changes=[dict(source="requirements.txt", name="sample", version="1.0.1", target="1.0.2")])
    checked = panel.node("dependency-branch-plan", query)
    approval = checked["approval"]
    branch = approval["branch"]
    assert approval["repo"] == server.repo and approval["files"] == ["manual/requirements.txt"]
    assert checked["compare"] == server.repo.removesuffix(".git") + "/compare/main..." + branch
    assert "do-not-export" not in json.dumps(checked)
    assert server.writes == 0 and run(path, "git", "branch", "--list", branch) == ""
    body = dict(**query, request_id=str(uuid.uuid4()), approval=approval, confirm=True,
                write={"login": "writer", "token": server.writer})
    done = panel.node("dependency-branch", body)
    assert done["verified"] and done["base_current"] and done["commit"] == run(path, "git", "rev-parse", branch)
    assert done == panel.node("dependency-branch", body)
    assert server.writes == 1
    assert source == run(path, "git", "rev-parse", "main") == run(path, "git", "rev-parse", branch + "^")
    assert run(path, "git", "diff", "--name-only", "main", branch) == "manual/requirements.txt"
    assert run(path, "git", "show", branch + ":manual/requirements.txt") == run(
        path, "git", "show", "main:manual/requirements.txt").replace("1.0.1", "1.0.2")
    ready = panel.node("dependency-plan", dict(id=item["id"], release=found["release"], reference=done["commit"]))
    assert ready["artifacts"][0]["target"] == done["commit"]
    assert ready["changed"] and ready["diff"]["count"] == 1
    assert ready["diff"]["rows"][0]["after"] == "1.0.2"
    assert server.writes == 1
    assert next(row for row in panel.node("projects") if row["id"] == item["id"]) == item
    for secret in [server.writer, server.access]:
        assert secret not in json.dumps([checked, done, panel.node("events", {"target": item["id"]})])
    print("ok  separate HTTPS write token creates one review branch without changing live Git source")


def exercise_replacement(panel, account, instance, login, server, source):
    attribute = "access" if account["kind"] == "git" else "password"
    secret = getattr(server, attribute)
    replacement = uuid.uuid4().hex
    def call(action, expected=200, **kwargs):
        return mutate(panel,"source-access",action=action,expected=expected,**kwargs)
    identity=account["id"]
    existing=call("usage",id=identity)
    assert existing["instances"]==[instance] and existing["found"]
    fields={k:account[k] for k in ("kind","target","provider","project","base")}
    fields.update(scope="project" if account["project"] else "server",
                  login=login,replace=identity,expected_instances=[instance],label="replacement")
    bad=uuid.uuid4().hex
    call("save",400,**fields,secret=bad)
    def prepare(value):
        return call("prepare-replacement",**fields,secret=value)["ticket"]
    def verify(ticket):
        return call("verify-replacement",id=identity,ticket=ticket)
    def switch(ticket,proof,status=200,confirm=True):
        return call("switch-replacement",status,id=identity,ticket=ticket,proof=proof,confirm=confirm)
    def live():
        if account["kind"]=="git":
            return call("refs",repo=source,git_access=identity,project=instance.split(":")[0],verify_ref="main")["commit"]
        return call("image",id=identity,image=source,project=instance.split(":")[0])["digest"]
    before=live()
    rejected=prepare(bad)
    report=verify(rejected)
    assert not report["proof"] and report["items"][0]["status"]!="verified"
    switch(rejected,None,400)
    assert live()==before and call("usage",id=identity)["entry"]["label"]==account["label"]
    call("cancel-replacement",id=identity,ticket=rejected)
    verify_ok=prepare(replacement)
    # This disposable provider accepts one value at a time. Alternate it
    # to prove which value is used before and after explicit approval.
    setattr(server, attribute, replacement)
    ok=verify(verify_ok)
    assert ok["proof"] and ok["items"]==[dict(id=instance,status="verified")]
    switch(verify_ok,ok["proof"],400,False)
    assert call("usage",id=identity)["entry"]["label"]==account["label"]
    setattr(server, attribute, secret)
    assert live()==before
    setattr(server, attribute, replacement)
    final=switch(verify_ok,ok["proof"])
    assert final["id"]==identity and final["label"]=="replacement" and live()==before
    switch(verify_ok,ok["proof"],400)
    detail=json.dumps([existing,report,ok,final,call("list"),panel.node("events")])
    assert all(value not in detail for value in (secret,bad,replacement))
    print("ok  "+account["kind"]+" replacement checks actual assignment, refusal is non-destructive, explicit switch once")


def private_repository(panel, server, ca):
    repo = server.repo
    server.access = uuid.uuid4().hex
    server.writer = uuid.uuid4().hex
    server.writes = 0
    project = "private" + uuid.uuid4().hex[:6]
    request = dict(kind="git", provider="gitea", project=project, target=repo,
                   login="reader", secret=server.access, ca=ca)
    mutate(panel, "detect", repo=repo, branch="main", expected=400)
    origin = repo.split("/team/")[0]+"/"
    github = mutate(panel, "source-access", action="save", scope="server",
                    **(request|dict(provider="github",target=origin,base=origin)))
    try:
        for page,project_name in [(1,"sample"),(2,"second")]:
            result=mutate(panel,"source-access",action="repositories",id=github["id"],page=page,private=True)
            assert result["page"]==page and result["more"]==(page==1)
            assert [r["name"] for r in result["repositories"]]==["team/"+project_name]
            assert server.access not in json.dumps(result)
        print("ok  GitHub API profile accesses only its own server, pages and private repositories")
    finally:
        mutate(panel,"source-access",action="revoke",id=github["id"])
    ssh="ssh://git@github.com/sample/fixture.git"
    generated=mutate(panel,"source-access",action="save",scope="server",kind="git",
                     target=ssh,provider="github",generate=True,defer_host=True)
    try:
        assert generated["public_key"].startswith("ssh-ed25519 ") and not generated["needs_host_key"]
        assert "PRIVATE KEY" not in json.dumps(mutate(panel,"source-access",action="list"))
        # Refusal is local, before invoking Git on another repository.
        mutate(panel,"source-access",action="refs",repo=ssh.replace("fixture","unrelated"),
               git_access=generated["id"],project="wrong",expected=400)
        print("ok  generated read-only project key is not reusable for a different repository")
    finally:
        mutate(panel,"source-access",action="revoke",id=generated["id"])
    account = mutate(panel, "source-access", action="save", scope="server", **request)
    try:
        rows = mutate(panel, "source-access", action="repositories", id=account["id"])
        assert [x["repo"] for x in rows["repositories"]] == [repo]
        profile = mutate(panel, "source-access", action="save", scope="once", **request)
        args = dict(repo=repo, project=project, git_access=profile["id"])
        refs = mutate(panel, "source-access", action="refs", **args)
        assert "main" in {r["value"] for r in refs["items"]}
        scan = mutate(panel, "detect", branch="main", **args)
        pinned=mutate(panel,"source-access",action="refs",verify_ref=scan["commit"],**args)
        assert pinned["commit"]==scan["commit"] and server.access not in json.dumps(pinned)
        assert scan["base_images"] == ["arivo-test:local"]
        mutate(panel, "detect", branch="main", **(args | {"project":"wrong"}), expected=400)
        cfg = dict(project=project, instance="prod", method="systemd", directory="manual",
                   source="app.sh", build="chmod +x app.sh", repo=repo, branch=scan["commit"],
                   connections={"git": profile["id"]})
        item = mutate(panel, "deploy", config=cfg)
        assert item["runtime"]["running"] and "connections" not in item
        assert server.access not in json.dumps([scan,refs,item,profile,account,panel.node("projects")])
        mutate(panel, "detect", branch="main", expected=400, **args)
        cfg.update(branch="main", connections={"git":account["id"]}, env={"MARKER":"app-secret-marker"})
        item = mutate(panel, "deploy", edit=True, merge_env=True, config=cfg)
        assert not mutate(panel, "project-version", id=item["id"])["available"]
        exercise_replacement(panel,account,item["id"],"reader",server,repo)
        found=panel.node("dependencies",dict(id=item["id"]))
        assert found["reported"] and found["artifact"]==item["runtime"]["revision"]
        assert any(p["name"]=="sample" and p["version"]=="1.0.1" for p in found["items"])
        assert "do-not-export" not in json.dumps(found)
        links=mutate(panel,"dependency-requests",id=item["id"])
        assert len(links["items"])==1 and links["items"][0]["link"]==repo.removesuffix(".git")+"/pulls/71"
        assert server.access not in json.dumps(links)
        events=panel.node("timeline",{"target":item["id"],"outcome":"done"})
        assert any(row["changes"] for row in events["items"])
        assert server.access not in json.dumps(events) and "do-not-export" not in json.dumps(events)
        print("ok  exact private commit lock file, sanitized Git update links and change history")
        dependency_branch(panel, server, item, found)
        item = private_update(panel, item, Path(server.base) / "team" / "sample.git", run, commit, server.access)
        remove(panel, item, True)
        print("ok  private_git_one_time_access_filtered_repository_list_pinned_commit_and_saved_update")
    finally:
        mutate(panel, "source-access", action="revoke", id=account["id"])
        server.access = None


def checked_first_deploy(panel, url, path):
    """The branch changes after review, without changing either launch file."""
    project = "pinned" + uuid.uuid4().hex[:8]
    branch = "check-" + uuid.uuid4().hex[:8]
    run(path, "git", "switch", "-c", branch)
    # A named volume guarantees a retained-data marker after removal.
    recipe = path / "compose.yaml"
    recipe.write_text(recipe.read_text() + "    volumes: [records:/data]\nvolumes:\n  records: {}\n")
    run(path, "git", "add", "compose.yaml")
    run(path, "git", "commit", "-m", "preserve application data on removal")
    cfg = dict(project=project, repo=url, branch=branch)
    specs = [dict(cfg, instance="api", method="compose", service="api", source="compose.yaml"),
             dict(cfg, instance="image", method="docker", source="Dockerfile"),
             dict(cfg, instance="worker", method="systemd", directory="manual", source="app.sh",
                  build="touch build-was-run && chmod +x app.sh")]

    def review(config):
        before = mutate(panel, "preview", config=config)
        data = dict(config=config, manual_create=True, edit=False, placement_revision=before["revision"])
        if before.get("hash"):
            data["preview"] = before["hash"]
        if before.get("build_review"):
            data["reviewed_builds"] = before["build_review"]
        return data

    try:
        public=mutate(panel,"source-access",action="refs",repo=url,verify_ref=branch)
        assert public["commit"]==run(path,"git","rev-parse","HEAD")
        prepared = [review(spec) for spec in specs]
        sha = commit(path, "documentation without recipe changes")
        for plan in prepared:
            config = plan["config"]
            assert plan["placement_revision"] != sha
            problem = mutate(panel, "deploy", expected=400, **plan)
            assert problem["presentation"]["key"] == "server.deploy.branch_changed", problem.get("error")
            key = "arivo-" + hashlib.sha256((project + ":" + config["instance"]).encode()).hexdigest()[:16]
            assert not root("docker", "ps", "-aq", "--filter", "label=io.arivo.instance=" + key)
            if config["method"] == "docker":
                assert not root("docker", "image", "ls", "-q", key)
            if config["method"] == "systemd":
                assert not root("find", "/var/lib/arivo-apps/" + key, "-name", "build-was-run", "-print")
        assert not any(app["project"]==project for app in panel.node("projects"))
        # A fresh owner review can still reinstall over deliberately retained
        # data. Group placement must continue to reject the same reserved name.
        current = review(specs[0])
        assert current["placement_revision"] == sha
        live = mutate(panel, "deploy", **current)
        assert live["runtime"]["revision"] == sha
        remove(panel, live, False)
        blocked = mutate(panel, "deploy", expected=400, config=specs[0],
                         placement_revision=sha, preview=current["preview"])
        assert blocked["presentation"]["key"] == "server.installer.retained"
        again = mutate(panel, "deploy", **review(specs[0]))
        assert again["runtime"]["revision"] == sha
        remove(panel, again, True)
        print("ok  a moved Git branch refuses first Docker, Compose and systemd launch before build")
        print("ok  only reviewed owner reinstall can recover retained Git data")
    finally:
        run(path, "git", "switch", "main")


def main(*, review_only=False):
    panel = connect()
    with tempfile.TemporaryDirectory() as folder:
        repo = Path(folder) / "team" / "sample.git"
        repo.mkdir(parents=True)
        run(repo, "git", "init", "-b", "main")
        run(repo, "git", "config", "user.name", "Integration test")
        run(repo, "git", "config", "user.email", "test@example.invalid")
        (repo / "manual").mkdir()
        (repo / "manual" / "requirements.txt").write_text("sample==1.0.1\n--index-url https://do-not-export@packages.example.org\n")
        (repo / "manual" / "app.sh").write_text("#!/bin/sh\nexec /bin/sleep 1200\n")
        (repo / "Makefile").write_text("all:\n\tfalse\n")
        (repo / "Dockerfile").write_text("FROM arivo-test:local\nCMD [\"/bin/sh\",\"-c\",\"trap 'exit 0' TERM; while :; do /bin/busybox sleep 1; done\"]\n")
        (repo / "compose.yaml").write_text("services:\n  api:\n    image: arivo-test:local\n    init: true\n    command: ['/bin/busybox','sleep','1111']\n    stop_grace_period: 1s\n")
        run(repo, "git", "add", ".")
        run(repo, "git", "commit", "-m", "start")
        run(folder, "openssl", "req", "-x509", "-nodes", "-days", "1", "-newkey", "rsa:2048",
            "-subj", "/CN=Arivo test CA", "-addext", "basicConstraints=critical,CA:TRUE",
            "-keyout", "key.pem", "-out", "cert.pem")
        # A trust anchor cannot double as the server certificate in rustls.
        run(folder, "openssl", "req", "-new", "-nodes", "-newkey", "rsa:2048",
            "-subj", "/CN=localhost", "-keyout", "leaf.key", "-out", "server.csr")
        (Path(folder) / "extensions").write_text(
            "basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:localhost\n")
        run(folder, "openssl", "x509", "-req", "-in", "server.csr", "-days", "1",
            "-CA", "cert.pem", "-CAkey", "key.pem", "-CAcreateserial", "-out", "leaf.crt",
            "-extfile", "extensions")
        ca = "/usr/local/share/ca-certificates/arivo-git-" + uuid.uuid4().hex + ".crt"
        root("install", "-m", "0644", str(Path(folder) / "cert.pem"), ca)
        try:
            root("update-ca-certificates")
            with ThreadingHTTPServer(("127.0.0.1", 0), GitEndpoint) as server:
                server.base = folder
                context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                context.load_cert_chain(Path(folder) / "leaf.crt", Path(folder) / "leaf.key")
                server.socket = context.wrap_socket(server.socket, server_side=True)
                worker = threading.Thread(target=server.serve_forever, daemon=True)
                worker.start()
                try:
                    server.repo = f"https://localhost:{server.server_port}/team/sample.git"
                    checked_first_deploy(panel, server.repo, repo)
                    if review_only:
                        return
                    private_repository(panel, server, (Path(folder) / "cert.pem").read_text())
                    polling(panel, server.repo, repo, run, commit)
                    compose(panel)
                    check_actions(panel, server.repo, repo)
                finally:
                    server.shutdown()
                    worker.join()
        finally:
            root("unlink", ca)
            root("update-ca-certificates")


if __name__ == "__main__":
    main()
