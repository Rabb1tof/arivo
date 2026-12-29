"""Exercise libtest partitioning and failure propagation without building Rust."""
from collections import Counter
import contextlib
import io
import json
from subprocess import CompletedProcess
import threading
import unittest
from unittest.mock import patch

import ci_rust


class RustRunner(unittest.TestCase):
    def test_require_the_whole_test_target(self):
        message = json.dumps({"executable": "arivo-tests", "profile": {"test": True}})
        other = json.dumps({"executable": "build-script", "profile": {"test": False}})
        self.assertEqual(ci_rust.cargo_binary([other, message]), "arivo-tests")
        for messages in ([], [other], [message, message]):
            with self.assertRaises(ValueError):
                ci_rust.cargo_binary(messages)

    def test_missing_duplicate_or_empty_group_fails_before_execution(self):
        full = Counter(["main", "backup"])
        for left, right in [(["main"], ["other"]), (["main"], ["main", "backup"]), ([], list(full))]:
            with patch.object(ci_rust, "discover", side_effect=[full, Counter(left), Counter(right)]), \
                    patch.object(ci_rust, "run_group") as run:
                with self.assertRaises(RuntimeError):
                    ci_rust.run("tests")
                run.assert_not_called()

    def test_parallel_children_use_one_thread_each_and_either_can_fail(self):
        for failure in ("none", "main", "backup"):
            barrier = threading.Barrier(2, timeout=5)

            def fake(command, **_):
                backup = ci_rust.RETENTION + "real"
                group = "main" if "--skip" in command else "backup"
                if "--list" in command:
                    names = ["main", backup] if ci_rust.RETENTION not in command else (
                        ["main"] if group == "main" else [backup])
                    return CompletedProcess(command, 0, "".join(n + ": test\n" for n in names))
                self.assertIn("--test-threads=1", command)
                barrier.wait()
                return CompletedProcess(command, int(group == failure), group)

            with self.subTest(failure=failure), patch("subprocess.run", side_effect=fake), \
                    patch.object(ci_rust, "record_duration") as record, \
                    contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(ci_rust.run("tests"), int(failure != "none"))
                self.assertEqual(record.call_count, 2)
                self.assertIn("main", output.getvalue())
                self.assertIn("backup", output.getvalue())


if __name__ == "__main__":
    unittest.main()
