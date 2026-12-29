"""Installed service checks on a disposable hosted runner only.

Connect only to Arivo. No endpoint, certificate or administrative credential is
provided to the client-access operations, and no secret is passed as argv.
"""
import json
import os
import secrets
import socket
import subprocess
import sys
import time
import uuid

from control_scenarios import machine, policy
from lab_domains import free_port
from lab_remove_instance import projects, remove
from lab_services import connect, mutate, require_guest


def hosted():
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        raise SystemExit("Service checks require a fresh GitHub-hosted runner")
    require_guest()


def clean_history(credential):
    # The generated credential goes through a pipe, never the command line.
    check = """
import sqlite3,sys
secret=sys.stdin.read()
with sqlite3.connect("file:/var/lib/arivo/arivo.sqlite?mode=ro",uri=True) as db:
    for t in ("events","operations","kv","requests"):
        for record in db.execute("SELECT * FROM "+t):
            if secret in str(record):
                raise SystemExit(2)
"""
    result = subprocess.run(["sudo", "-n", sys.executable, "-c", check], input=credential, text=True,
                            capture_output=True, timeout=15)
    assert result.returncode == 0, "could not confirm redacted history"


def listing(panel, app, wait=False):
    for attempt in range(45 if wait else 1):
        try:
            result = panel.node("client-list", dict(id=app["id"]))
            assert result["provider"] == app["template"]
            return result
        except AssertionError:
            if not wait or attempt == 44:
                raise
            time.sleep(1)


def reviewed(panel, app, action, **args):
    fields = dict(id=app["id"], action=action, **args)
    result = panel.node("client-plan", fields)
    assert result["id"] == app["id"] and result["provider"] == app["template"]
    return result["operation"], fields | dict(confirm=True, plan=result["plan"],
             prepared=result["prepared"], request_id=str(uuid.uuid4()))


def issue_once(panel, app, action, **args):
    op, fields = reviewed(panel, app, action, **args)
    assert op == "client-issue"
    panel.node(op, fields | dict(plan="0"*64, request_id=str(uuid.uuid4())), 400)
    result = panel.node(op, fields)
    secret = result["one_time"]["credential"]
    assert secret and result["applied"]
    repeat = panel.node(op, fields)
    assert repeat["repeat"] and "one_time" not in repeat
    assert secret not in json.dumps(listing(panel, app))
    assert secret not in json.dumps(panel.send("panel/inbox"))
    clean_history(secret)
    return secret


def browser_roundtrip(panel, app):
    """Use the installed panel and a live, disposable provider without exposing a key."""
    hosted()
    if os.environ.get("ARIVO_INSTALLED_UI") != "yes":
        return
    provider = app["template"]
    label = "ui" + uuid.uuid4().hex[:10]
    job = dict(provider=provider, id=app["id"], label=label)
    # The browser authenticates with the temporary owner fixture. Neither a
    # secret nor an arbitrary endpoint is accepted over this pipe.
    result = subprocess.run(["node", "tests/installed_clients.cjs"], input=json.dumps(job),
                            text=True, capture_output=True, timeout=180)
    if result.returncode:
        stage = result.stderr.strip()
        if stage not in {"setup", "login", "project", "list", "prepare", "user", "issue",
                          "issued", "revoke", "revoked", "verify"}:
            stage = "browser"
        raise AssertionError(f"{provider} live UI failed at {stage}")
    entries = listing(panel, app)["entries"]
    if provider == "headscale":
        assert any(row["kind"] == "user" and row["title"] == label for row in entries)
        assert any(row["kind"] == "invite" and label in row["subject"] and
                   row["state"] == "expired" for row in entries)
    else:
        assert not any(row["title"] == label for row in entries)
    print("ok  browser through installed panel and broker to live provider, issue and revoke", provider)


def check_headscale(panel, app):
    """Called with the live instance from lab_network_templates on the integrated branch."""
    hosted()
    rows = listing(panel, app, True)
    assert rows["provider"] == "headscale"
    name = "clientqa"+uuid.uuid4().hex[:6]
    op, request = reviewed(panel, app, "add-user", name=name)
    assert op == "client-user" and panel.node(op, request)["applied"]
    users = listing(panel, app)["entries"]
    person = next(v for v in users if v["kind"] == "user" and v["title"] == name)
    token = issue_once(panel, app, "invite", target=person["target"])
    assert token.startswith("hskey-auth-")
    rows = listing(panel, app)["entries"]
    invite = next(v for v in rows if v["kind"] == "invite" and name in v["subject"])
    assert invite["state"] == "active" and invite["expires"] > time.time()
    op, data = reviewed(panel, app, "expire-invite", target=invite["target"])
    assert op == "client-revoke"
    assert panel.node(op, data)["applied"]
    rows = listing(panel, app)["entries"]
    assert any(v["target"] == invite["target"] and v["state"] == "expired" for v in rows)
    panel.node("client-plan", dict(id=app["id"], action="disconnect", target=invite["target"]), 400)
    # The isolated client already joined under qa in lab_network_templates.
    # Revoking the new invitation must not disconnect that device.
    node = next(v for v in rows if v["kind"] == "node" and v["title"] == "arivo-device" and v["subject"] == "qa")
    assert node["state"] != "expired"
    op, data = reviewed(panel, app, "disconnect", target=node["target"])
    assert op == "client-revoke"
    assert panel.node(op, data)["applied"]
    final = listing(panel, app)["entries"]
    assert any(v["target"] == node["target"] and v["state"] == "expired" for v in final)
    clean_history(token)
    browser_roundtrip(panel, app)
    print("ok  live Headscale user, one-use invitation, independent node expiry and private history")


def check_outline():
    hosted()
    panel = connect()
    client = free_port()
    while client in (9091, 18388):
        client = free_port()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.bind(("127.0.0.1", client))
    manager = free_port()
    while manager == client:
        manager = free_port()
    cfg = dict(project="outlineqa"+uuid.uuid4().hex[:6], instance="test", method="compose",
        source="templates/outline/compose.yaml", template="outline", service="app", port=0,
        env=dict(PUBLIC_HOST="127.0.0.1", SB_API_PREFIX=secrets.token_urlsafe(32)),
        ports=[dict(protocol="tcp", host=client, target=client),
               dict(protocol="udp", host=client, target=client),
               dict(protocol="tcp", host=manager, target=9091)])
    preview = mutate(panel, "preview", config=cfg)
    app = mutate(panel, "deploy", config=cfg, preview=preview["hash"])
    key = app["id"]
    try:
        initial = listing(panel, app, True)
        assert initial["local"] and not initial["issue_blocked"]
        label = "Live client"
        credential = issue_once(panel, app, "issue-key", name=label)
        assert credential.startswith("ss://")
        from lab_network_templates import verified_snapshot
        verified_snapshot(panel, app)
        row = next(v for v in listing(panel, app, True)["entries"] if v["title"] == label)
        clean_history(credential)
        op, body = reviewed(panel, app, "revoke-key", target=row["target"])
        assert op == "client-revoke"
        grant = policy(zones=["clients"], rights=["read", "delete"], mode="allow",
                       targets=[dict(node="local", project=cfg["project"], instance=cfg["instance"])])
        api = panel.send("panel/api-keys", dict(action="create", name=cfg["project"], policy=grant))
        try:
            pending = machine(panel, api["token"], "control/nodes/local/"+op, body, 202)
            assert pending["state"] == "pending" and credential not in json.dumps(pending)
            assert any(r["target"] == row["target"] for r in listing(panel, app)["entries"])
            panel.send("panel/decision", dict(id=pending["operation_id"], approve=True))
            assert all(r["target"] != row["target"] for r in listing(panel, app)["entries"])
            clean_history(credential)
        finally:
            panel.send("panel/api-keys", dict(action="revoke", id=api["key"]["id"]))
        browser_roundtrip(panel, app)
        print("ok  live Outline loopback API, certificate, non-replayable issue and approved revoke")
    finally:
        remove(panel, projects(panel)[key], True)


if __name__ == "__main__":
    check_outline()
