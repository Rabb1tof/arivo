"""Independent hub and agent processes, separate databases, real loopback mTLS."""
from contextlib import contextmanager
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import unittest

from http_scenarios import BINARY, operation, raw, serve


@contextmanager
def agent(home):
    child = subprocess.Popen([BINARY, "--home", home, "agent"], stderr=subprocess.DEVNULL)
    try:
        yield child
    finally:
        child.terminate()
        child.wait(timeout=10)
    assert child.returncode == 0


def join(home, invitation, *flags, accepted=True):
    result = subprocess.run([BINARY, "--home", home, "join", "--yes", *flags],
                            input=invitation + "\n", text=True, capture_output=True, timeout=15)
    assert (result.returncode == 0) == accepted, "unexpected agent registration result"
    assert invitation not in result.stderr + result.stdout


class AgentTests(unittest.TestCase):
    def setUp(self):
        fixture = serve()
        self.panel, code, _ = fixture.__enter__()
        self.addCleanup(fixture.__exit__, None, None, None)
        self.panel.enroll(code)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.addr = f"127.0.0.1:{sock.getsockname()[1]}"
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)

    def invite(self, name="edge", control=True, updates=True):
        data = self.panel.send("panel/invite", dict(name=name, address=self.addr, local=True,
                                                    control=control, updates=updates))
        self.assertGreater(data["expires"], time.time())
        self.assertEqual(len(data["fingerprint"]), 64)
        return data["code"]

    def wait_for(self, name="edge", online=True):
        deadline = time.monotonic() + 16
        while time.monotonic() < deadline:
            for item in self.panel.send("panel/nodes"):
                if item.get("name") == name and item["online"] == online:
                    if not online or item["snapshot"]["ts"]:
                        return item
            time.sleep(.1)
        self.fail("Timed out waiting for agent state")

    def test_one_time_invite_local_grants_stream_and_revocation(self):
        invite = self.invite()
        join(self.home, invite)
        cfg = self.home / "agent.json"
        self.assertEqual(cfg.stat().st_mode & 0o777, 0o600)
        self.assertNotIn(invite, cfg.read_text())
        with tempfile.TemporaryDirectory() as second:
            join(second, invite, "--control", accepted=False)
            self.assertFalse((Path(second) / "agent.json").exists())
        with agent(self.home):
            current = self.wait_for()
            self.assertFalse(current["control"] or current["updates"])
            self.assertNotIn("identity", current)
            prefix = "nodes/" + current["id"] + "/"
            self.assertTrue(self.panel.send(prefix + "overview")["host"]["boot_id"])
            self.panel.send(prefix + "save-storage", operation(minutes=5), 400)
            for action, args in [("remove-instance", {"delete_data": True}),
                                 ("bind-domains", {"domains": []}),
                                 ("lifecycle", {"action": "stop"})]:
                denial = self.panel.send(prefix + action, operation(id="api:prod", **args), 400)
                self.assertEqual(denial["error"], "Агент в режиме наблюдения")
            self.panel.send(prefix + "system-update", operation(action="apply"), 400)
            self.assertEqual(self.panel.send(prefix + "storage")["minutes"], 1)
            with raw(self.panel, "/api/v1/" + prefix + "stream") as stream:
                self.assertEqual(stream.status, 200)
                row = next(json.loads(l[5:]) for l in stream if l.startswith(b"data:"))
                self.assertTrue(row["ts"])
                self.panel.send("panel/revoke", {"id": current["id"]})
                self.assertEqual(len(self.panel.send("panel/nodes")), 1)
                # A snapshot may already have been in flight. The stream must end.
                self.assertLess(len(stream.read(65536)), 65536)
                self.assertEqual(stream.read(), b"")
            self.panel.send(prefix + "overview", expected=400)
            self.panel.send("panel/revoke", {"id": current["id"]}, 400)

    def test_replace_requires_new_consent_and_preserves_a_working_identity_on_failure(self):
        join(self.home, self.invite(control=False), "--control", "--updates")
        cfg = self.home / "agent.json"
        first = cfg.read_bytes()
        new = self.invite("replacement", updates=False)
        join(self.home, new, "--control", accepted=False)
        join(self.home, "not-an-invitation", "--replace", accepted=False)
        self.assertTrue(first == cfg.read_bytes())
        with agent(self.home):
            self.assertFalse(self.wait_for()["control"])
        join(self.home, new, "--replace", "--control", "--updates")
        with agent(self.home):
            second = self.wait_for("replacement")
            self.assertTrue(second["control"])
            self.assertFalse(second["updates"])
            self.panel.send("nodes/" + second["id"] + "/system-update", operation(action="check"), 400)

    def test_disabling_connections_voids_unused_invitations(self):
        pending = self.invite()
        self.panel.send("panel/disable-fleet")
        # Re-enable the same listener. Previously issued codes must be unusable.
        new = self.invite("new")
        join(self.home, pending, accepted=False)
        join(self.home, new)
        self.assertEqual(len(self.panel.send("panel/nodes")), 2)

    def test_disconnect_drops_commands_and_does_not_change_the_hub(self):
        join(self.home, self.invite(), "--control")
        with agent(self.home):
            user = self.wait_for()
            prefix = "nodes/" + user["id"] + "/"
            self.panel.send(prefix + "save-storage", operation(minutes=5))
            self.assertEqual(self.panel.send(prefix + "storage")["minutes"], 5)
            self.assertEqual(self.panel.node("storage")["minutes"], 1)
        self.wait_for(online=False)
        self.panel.send(prefix + "save-storage", operation(minutes=1), 400)
        with agent(self.home):
            self.assertEqual(self.wait_for()["id"], user["id"])
            self.assertEqual(self.panel.send(prefix + "storage")["minutes"], 5)
            self.panel.send("panel/disable-fleet")
            self.wait_for(online=False)
            self.panel.send(prefix + "overview", expected=400)


if __name__ == "__main__":
    unittest.main(verbosity=2)
