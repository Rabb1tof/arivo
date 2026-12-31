"""Only on disposable GitHub runners. Exercise the installed privileged broker."""
import json
import os
from pathlib import Path
import subprocess
import uuid

from control_scenarios import machine, policy
from lab_services import connect, mutate, root


def run():
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        raise SystemExit("Local account changes require a disposable GitHub-hosted runner")
    panel = connect()
    prefix = "arvqa" + uuid.uuid4().hex[:8]
    user, team, extra, renamed = (prefix + suffix for suffix in ("user", "team", "extra", "next"))
    homes = Path("/var/lib/arivo-users")
    home = homes / user

    def known(path, name):
        return any(line.startswith(name + ":") for line in Path(path).read_text().splitlines())

    def review(action, name, **fields):
        data = dict(action=action, name=name, **fields)
        plan = panel.node("linux-account-plan", data)
        data.update(prepared=plan["prepared"], plan=plan["plan"], confirm=True)
        if plan["operation"] == "linux-account-delete":
            data.update(confirm_name=name)
        return plan["operation"], data

    def apply(action, name, **fields):
        op, data = review(action, name, **fields)
        result = mutate(panel, op, **data)
        assert result["applied"] and result["ok"]

    def denied(action, name, **fields):
        panel.node("linux-account-plan", dict(action=action, name=name, **fields), 400)

    for name in (team, extra, renamed, user):
        assert not known("/etc/passwd", name)
        assert not known("/etc/group", name)
        assert not (homes / name).exists()
    listing = panel.node("linux-accounts")
    assert listing["available"], listing.get("reason")
    assert not next(item for item in listing["users"] if item["user"] == "root")["writable"]
    for forbidden in ("root", "arivo", "runner", "nobody"):
        denied("user-delete", forbidden)
    for forbidden in ("root", "sudo", "docker", "arivo", "wheel"):
        denied("group-delete", forbidden)
    denied("user-create", user, login=True, group="sudo")
    denied("group-create", "-badname")
    denied("group-create", team, gid=0)
    try:
        apply("group-create", team)
        assert known("/etc/group", team)
        apply("group-create", extra)
        gid = root("getent", "group", extra).split(":")[2]
        apply("group-rename", extra, next_name=renamed)
        assert not known("/etc/group", extra)
        assert root("getent", "group", renamed).split(":")[2] == gid
        denied("group-create", extra)
        denied("group-rename", renamed, next_name="sudo")
        request = dict(login=False, group=team, label="Testing")
        op, data = review("user-create", user, **request)
        mutate(panel, op, expected=400, **(data | {"plan": "stale"}))
        mutate(panel, op, expected=400, **(data | {"login": True}))
        denied("user-create", user, **request, password="must-not-be-passed")
        denied("user-create", user, **request, uid=0)
        assert not known("/etc/passwd", user)
        mutate(panel, op, **data)
        uid = int(root("id", "-u", user))
        assert 20000 <= uid < 60000
        assert root("stat", "-c", "%u", str(home)) == str(uid)
        assert root("passwd", "--status", user).split()[1] == "L"
        assert root("getent", "passwd", user).endswith(":/usr/sbin/nologin")
        assert root("id", "-gn", user) == team
        root("install", "-o", user, "-g", team, "-m", "0600", "/dev/null", str(home / "retained"))
        denied("group-delete", team)
        denied("join", user, group="docker")
        denied("join", user, group="sudo")
        denied("join", user, group="arivo")
        denied("leave", user, group=team)
        apply("user-edit", user, label="Reviewer", login=True)
        account = root("getent", "passwd", user).split(":")
        assert account[4:] == ["Reviewer", str(home), "/bin/bash"]
        assert root("id", "-u", user) == str(uid)
        assert any(row["user"] == user and row["login"] for row in panel.node("ssh-users")["users"])
        assert panel.node("ssh-access", {"user": user})["original"] == []
        key = panel.send("panel/api-keys", dict(action="create", name=prefix,
            policy=policy(zones=["linux-accounts"], rights=["read", "change"], mode="allow")))
        try:
            op, data = review("join", user, group=renamed)
            path = "control/nodes/local/" + op
            request = data | dict(request_id=str(uuid.uuid4()))
            pending = machine(panel, key["token"], path, request, 202)
            assert pending["state"] == "pending" and renamed not in root("id", "-Gn", user).split()
            panel.send("panel/decision", dict(id=pending["operation_id"], approve=True))
            assert renamed in root("id", "-Gn", user).split()
            assert machine(panel, key["token"], path, request)["state"] == "done"
        finally:
            panel.send("panel/api-keys", dict(action="revoke", id=key["key"]["id"]))
        denied("group-delete", renamed)
        denied("group-rename", renamed, next_name=prefix + "busy")
        apply("leave", user, group=renamed)
        assert renamed not in root("id", "-Gn", user).split()
        op, data = review("user-delete", user)
        mutate(panel, op, expected=400, **(data | {"confirm_name": team}))
        mutate(panel, "linux-account-apply", expected=400, **data)
        # Replacing a record's metadata outside Arivo must invalidate the plan.
        root("usermod", "-c", "Changed elsewhere", user)
        mutate(panel, op, expected=400, **data)
        root("usermod", "-c", "Reviewer", user)
        assert known("/etc/passwd", user)
        apply("user-delete", user)
        assert not known("/etc/passwd", user)
        assert root("stat", "-c", "%u", str(home / "retained")) == str(uid)
        denied("user-create", user, login=True, group=team)
        next_id = panel.node("linux-account-plan", dict(action="user-create", name=prefix + "later", login=False, group=team))
        assert next_id["number"] > uid
        apply("group-delete", renamed)
        apply("group-delete", team)
        assert not known("/etc/group", team) and not known("/etc/group", renamed)
        # A previous holder of the name is not proof of a group deletion.
        denied("group-create", extra)
        denied("group-create", user)
        prior = int(root("stat", "-c", "%g", str(home / "retained")))
        repeat = dict(action="group-create", name=team)
        plan = panel.node("linux-account-plan", repeat)
        assert plan["previous_gid"] == prior and plan["number"] > prior
        assert plan["labels"]["notice"]["key"] == "server.ssh_linux.group_reuse_effect"
        assert plan["notice"] and str(prior) in plan["summary"]
        repeat.update(confirm=True, prepared=plan["prepared"], plan=plan["plan"])
        for invalid in [{}, {"confirm_name": extra}]:
            mutate(panel, "linux-account-apply", expected=400, **(repeat | invalid))
        assert not known("/etc/group", team)
        result = mutate(panel, "linux-account-apply", confirm_name=team, **repeat)
        assert result["applied"] and result["object"] == team
        recreated = root("getent", "group", team).split(":")
        assert int(recreated[2]) == plan["number"] and not recreated[3]
        assert int(root("stat", "-c", "%g", str(home / "retained"))) == prior
        denied("group-create", team)
        apply("group-delete", team)
        mutate(panel, "linux-account-apply", expected=400, confirm_name=team, **repeat)
        assert not known("/etc/group", team)
        events = panel.node("linux-accounts")["audit"]
        assert any(row["login"] == prefix for row in events)
        assert "must-not-be-passed" not in json.dumps(events)
        assert root("stat", "-c", "%u:%a", str(homes / ".accounts.json")) == "0:600"
        print("ok  local group/user lifecycle, independent approval, fixed IDs and retained home")
    finally:
        # Never pass -r or --force. Only names proven absent before this run.
        if known("/etc/passwd", user):
            subprocess.run(["sudo", "-n", "userdel", user], capture_output=True)
        for group in (renamed, extra, team):
            if known("/etc/group", group):
                subprocess.run(["sudo", "-n", "groupdel", group], capture_output=True)


if __name__ == "__main__":
    run()
