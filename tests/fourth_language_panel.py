"""Sign in to a local panel and exercise a temporary downgrade without live destinations."""

import json
import secrets
import socket
import sqlite3
import subprocess
import time
import uuid
from contextlib import closing, contextmanager
from pathlib import Path
from urllib import error, request

from http_smoke import Panel


@contextmanager
def serve(binary, home, registry):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        listen = "127.0.0.1:" + str(sock.getsockname()[1])
    panel = Panel("http://" + listen)
    command = [binary, "--home", home, "serve", "--listen", listen]
    process = subprocess.Popen(
        command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    try:
        for _ in range(150):
            if process.poll() is not None:
                raise RuntimeError("The temporary panel stopped before sign-in")
            try:
                with request.urlopen(panel.base + "/i18n/registry.json", timeout=2) as reply:
                    assert json.load(reply) == registry, "Unexpected embedded registry"
                break
            except error.URLError:
                time.sleep(0.1)
        else:
            raise TimeoutError("The temporary panel did not start")
        yield panel
    finally:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=10)


def connect(home):
    return sqlite3.connect((home / "arivo.sqlite").as_uri() + "?mode=ro", uri=True)


def state(home):
    # Compare persisted documents in memory. Never print or retain their contents.
    with closing(connect(home)) as db:
        return dict(
            db.execute(
                "SELECT k,v FROM kv WHERE k='owner' OR k='channels' OR k GLOB 'member:*' OR "
                "k GLOB 'destination-language:*' OR k GLOB 'receipt:*' OR k GLOB 'job:*' OR "
                "k GLOB 'display-language:member:*'"
            )
        )


def saved_language(home):
    with closing(connect(home)) as db:
        [(value,)] = db.execute("SELECT v FROM kv WHERE k GLOB 'display-language:owner:*'")
        return json.loads(value)


def sign_in(panel, password):
    response = panel.send("auth/login", {"name": "owner", "password": password})
    panel.token = response["token"]
    return response["language"]


def pending_review(owner):
    # No routes are configured. Even the unused webhook is on loopback.
    owner.send(
        "panel/channel-set",
        {
            "channel": "webhook",
            "config": {
                "enabled": True,
                "secret": "https://localhost/unused",
                "language": "de",
            },
        },
    )
    invite = owner.send(
        "panel/team",
        {
            "action": "invite",
            "name": "editor",
            "role": "operator",
            "policy": {
                "targets": [{"node": "local"}],
                "zones": ["automation"],
                "rights": ["read", "change"],
                "mode": "ask",
            },
        },
    )
    editor = Panel(owner.base)
    editor.token = editor.send(
        "auth/join",
        {
            "name": "editor",
            "code": invite["code"],
            "password": secrets.token_urlsafe(24),
        },
    )["token"]
    editor.send("auth/language", {"language": "de"})
    operation = str(uuid.uuid4())
    proposal = {
        "request_id": operation,
        "job": {
            "title": "Synthetic inventory",
            "action": "inventory",
            "cron": "47 17 * * 2",
            "zone": "Europe/Moscow",
            "targets": ["local"],
        },
    }
    pending = editor.send("panel/job-save", proposal, 202)
    assert pending["state"] == "pending" and pending["operation_id"] == operation
    return editor, operation


def browser(panel, password, phase, editions, polish, fallback):
    # Pass the throwaway credentials over stdin only. The child opens a fresh
    # Chromium context with all non-loopback requests blocked.
    payload = {
        "origin": panel.base,
        "phase": phase,
        "password": password,
        "editions": editions,
        "polish": polish,
        "fallback": fallback,
    }
    subprocess.run(
        ["node", Path(__file__).with_name("fourth_language.cjs"), "browser"],
        input=json.dumps(payload),
        text=True,
        timeout=100,
        check=True,
    )


def canonical(panel, polish=None):
    release = panel.send("panel/release")["release"]
    entries = release["history"]
    assert entries[0]["version"] == release["current"] and entries[-1]["version"] == "0.1.0"
    assert all(item["language"] == "en" for item in entries)
    actual = {
        item["version"]: item["translations"]["pl"]["changes"]
        for item in entries
        if "pl" in item["translations"]
    }
    assert actual == ({"0.1.0": list(polish)} if polish else {})
    return [{"version": item["version"], "changes": item["changes"]} for item in entries]


def panel_checks(tmp, binary, original, ready_registry, original_registry, polish, fallback):
    home = tmp / "panel"
    home.mkdir(mode=0o700)
    code = subprocess.check_output([binary, "--home", home, "setup-code"], text=True).strip()
    password = secrets.token_urlsafe(24)
    with serve(binary, home, ready_registry) as owner:
        setup = owner.send("auth/begin", {"name": "owner", "code": code})
        session = owner.send(
            "auth/activate",
            {
                "method": "password",
                "ticket": setup["ticket"],
                "password": password,
            },
        )
        owner.token = session["token"]
        assert session["language"] == "en"
        owner.send("auth/language", {"language": "de"})
        editor, operation = pending_review(owner)
        before = state(home)
        assert f"receipt:{operation}" in before and "destination-language:webhook" in before
        editions = canonical(owner, polish)
        browser(owner, password, "primary", editions, polish, fallback)
        assert owner.send("auth/status")["session"]["language"] == "pl"
        assert editor.send("auth/status")["session"]["language"] == "de"
        assert saved_language(home) == "pl" and state(home) == before

        # The pending request body lives only in the running process. Use a
        # consistent SQLite backup for both binaries while that request stays live.
        snapshot = tmp / "downgrade"
        snapshot.mkdir(mode=0o700)
        (snapshot / "arivo.sqlite").touch(mode=0o600)
        with (
            closing(connect(home)) as source,
            closing(sqlite3.connect(snapshot / "arivo.sqlite")) as copy,
        ):
            source.backup(copy)
        for phase, executable, registry, expected in [
            ("older", original, original_registry, "en"),
            ("restored", binary, ready_registry, "pl"),
        ]:
            with serve(executable, snapshot, registry) as viewer:
                assert sign_in(viewer, password) == expected
                assert canonical(viewer, polish if expected == "pl" else None) == editions
                browser(viewer, password, phase, editions, polish, fallback)
                assert viewer.send("auth/status")["session"]["language"] == expected
                assert saved_language(snapshot) == "pl" and state(snapshot) == before
                assert viewer.send("panel/deliveries") == []
        assert state(home) == before
        assert owner.send("panel/inbox", {"summary": True})["decisions"] == 1
        assert owner.send("panel/deliveries") == []
        owner.send("panel/decision", {"id": operation, "approve": False})
        print(
            "ok  saved preference, pending approval, recipient and role survive fallback",
            flush=True,
        )
