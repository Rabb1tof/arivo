"""Unprivileged checks for the commands used by disposable Linux fixtures."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

from lab_proxy_wire import Gateway, PANEL
from lab_services import login_again, stoppable
from lab_deploy import build_command, hold_build
from lab_examples import run_scenarios


@unittest.skipUnless(sys.platform == "linux", "the fixtures run on Linux")
class Workers(unittest.TestCase):
    def test_queued_git_noop_waits_for_receipt_and_rejects_an_unexpected_deploy(self):
        from io import BytesIO
        from lab_git import notify
        hook = {"secret":"fixture-only", "id":"example"}
        origin, branch, oid = "https://git.example.test/unit.git", "sibling", "c" * 40
        panel = Mock(base="http://127.0.0.1:9999")

        def response(status, **fields):
            stream = BytesIO(json.dumps(fields).encode())
            stream.status = status
            return stream

        def check():
            pending = response(202, queued=True)
            duplicate = response(202, updated=0, duplicate=True, queued=True)
            done = response(200, updated=0, duplicate=True, queued=False)
            with patch("lab_git.request.urlopen", side_effect=[pending, duplicate, done]) as send, \
                    patch("lab_git.time.sleep"):
                self.assertEqual(notify(panel, hook, origin, branch, oid, updates=0)["updated"], 0)
                self.assertEqual(send.call_count, 3)
                self.assertEqual(len({call.args[0].data for call in send.call_args_list}), 1)

        panel.node.return_value = [{"repo": origin, "branch": branch, "runtime": {"revision":"a"*40}}]
        check()
        panel.node.return_value[0]["runtime"]["revision"] = oid
        with self.assertRaises(AssertionError):
            check()

    def test_examples_keep_both_paths_without_restarting_the_browser_host(self):
        events = []
        with patch("lab_examples.lifecycle", side_effect=lambda *args: events.append("compose")), \
                patch("lab_examples.hold_build") as hold, patch("lab_examples.free_port", return_value=12345), \
                patch("lab_examples.subprocess.run", side_effect=lambda *args, **kw: events.append("browser")) as node:
            hold.return_value.__enter__.return_value = Path("/run/arivo-fixture/hold")
            for mode, ui, expected in (("compose", "yes", ["compose"]),
                                       ("browser", "yes", ["browser"]),
                                       ("all", "yes", ["compose", "browser"]),
                                       ("all", "no", ["compose"])):
                with self.subTest(mode=mode, ui=ui), patch.dict(os.environ, ARIVO_INSTALLED_UI=ui):
                    events.clear()
                    run_scenarios(Mock(), "https://localhost:9000", mode)
                    self.assertEqual(events, expected)
                    if "browser" in events:
                        self.assertEqual(node.call_args.args[0], ["node", "tests/installed_browser.cjs"])
                        self.assertTrue(node.call_args.kwargs["check"])
                        self.assertEqual(node.call_args.kwargs["env"]["ARIVO_EXAMPLES"], "https://localhost:9000")

    def test_synchronous_panel_route_writes_wait_for_one_ack_only(self):
        gateway = Gateway.__new__(Gateway)
        gateway.tls = object()
        for action, waits in (("panel/access-confirm", True), ("panel/access-domain", True),
                              ("nodes/local/overview", False), ("nodes/local/proxy-apply", False)):
            with self.subTest(action=action), patch("lab_proxy_wire.LocalHTTPS") as connection:
                conn = connection.return_value
                conn.getresponse.return_value.status = 200
                conn.getresponse.return_value.read.return_value = b'{}'
                gateway.api(PANEL, action)
                conn.request.assert_called_once()
                if waits:
                    conn.sock.settimeout.assert_called_once_with(15)
                else:
                    conn.sock.settimeout.assert_not_called()
                conn.getresponse.assert_called_once()
                conn.close.assert_called_once()

    def test_only_wait_for_the_remaining_part_of_an_already_used_step(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "owner")
            panel = Mock()
            panel.send.return_value = {"token": "logged-in"}
            for used, delay in [(8, 0), (9, 20.1)]:
                path.write_text(json.dumps({"password": "test", "secret": "unused", "otp_step": used}))
                with patch("lab_services.time.time", side_effect=[280, 300 if delay else 280]), \
                        patch("lab_services.time.sleep") as sleep, patch("lab_services.code_for", return_value="otp"):
                    login_again(panel, path)
                if delay:
                    self.assertAlmostEqual(sleep.call_args.args[0], delay)
                else:
                    sleep.assert_not_called()
                self.assertEqual(json.loads(path.read_text())["otp_step"], 10 if delay else 9)

    def test_worker_forwards_failure(self):
        run = subprocess.run(["/bin/sh", "-ec", stoppable("sh -c 'exit 23'")])
        self.assertEqual(run.returncode, 23)

    def test_worker_stops_while_child_is_running(self):
        command = stoppable("sh -c 'echo ready; exec sleep 15'")
        with subprocess.Popen(["/bin/sh", "-ec", command], stdout=subprocess.PIPE,
                              text=True, start_new_session=True) as proc:
            try:
                self.assertEqual(proc.stdout.readline(), "ready\n")
                proc.send_signal(signal.SIGTERM)
                self.assertEqual(proc.wait(timeout=3), 0)
            finally:
                # This test runs outside Docker, without PID namespace teardown.
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass

    def test_build_released_by_runner_and_after_failure(self):
        def fake_root(command, *args):
            if command == "mktemp":
                return tempfile.mkdtemp(dir=temp)
            if command == "rmdir":
                Path(args[0]).rmdir()
            else:
                self.assertEqual(command, "chown")

        with tempfile.TemporaryDirectory() as temp, patch("lab_deploy.root", fake_root):
            with self.assertRaisesRegex(RuntimeError, "aborted"):
                with hold_build() as marker:
                    self.assertTrue(marker.exists())
                    raise RuntimeError("aborted")
            self.assertFalse(marker.parent.exists())
            with hold_build() as marker:
                with subprocess.Popen(["sh", "-ec", build_command(marker)]) as build:
                    with self.assertRaises(subprocess.TimeoutExpired):
                        build.wait(timeout=.25)
                    marker.unlink()
                    self.assertEqual(build.wait(timeout=3), 0)
            self.assertFalse(marker.parent.exists())


if __name__ == "__main__":
    unittest.main()
