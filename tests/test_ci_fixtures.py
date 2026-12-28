"""Unprivileged checks for the commands used by disposable Linux fixtures."""
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from lab_services import stoppable
from lab_deploy import build_command, hold_build


@unittest.skipUnless(sys.platform == "linux", "the fixtures run on Linux")
class Workers(unittest.TestCase):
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
