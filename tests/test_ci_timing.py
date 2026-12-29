"""Use synthetic counters only. No Docker or live credentials are needed."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import ci_timing as timing


class Timing(unittest.TestCase):
    def test_duration_of_separate_process_has_no_python_cpu(self):
        with tempfile.TemporaryDirectory() as work, patch.object(timing, "directory", Path(work)):
            timing.record_duration("rust-main", 12.34567)
            self.assertEqual(timing.report(Path(work)), [{"suite":"rust-main", "wall":12.346}])

    def test_operation_counters_do_not_persist_arguments(self):
        from http_smoke import Panel
        import lab_services
        with tempfile.TemporaryDirectory() as work, patch.object(timing, "directory", Path(work)), \
                patch.object(timing, "elapsed", {}), patch.object(Panel, "send"), \
                patch("lab_services.subprocess.check_output", return_value=""):
            Panel("private").node("backup-status", {"id":"private"})
            lab_services.root("docker", "inspect", "private")
            timing.save("example")
            row, = timing.report(Path(work))
            self.assertIn("backup", row)
            self.assertIn("docker", row)
            self.assertNotIn("private", json.dumps(row))

    def test_import_only_workflow_probe_does_not_report_an_upgrade(self):
        # test_ci_workflows emulates argv to exercise import-time behaviour.
        with tempfile.TemporaryDirectory() as work:
            subprocess.run(
                [sys.executable, "-B", "-c",
                 "import sys; sys.argv[0]='lab_published_upgrade.py'; import ci_timing"],
                cwd=Path(__file__).parent, check=True, timeout=10,
                env=os.environ | {"ARIVO_TIMING_DIR": work},
            )
            self.assertEqual(timing.report(Path(work)), [])

    def test_records_failures_without_arguments(self):
        @timing.measure("http")
        def rejecting(_body):
            raise RuntimeError("private content")

        with tempfile.TemporaryDirectory() as work, patch.object(timing, "directory", Path(work)), \
                patch.object(timing, "elapsed", {}):
            with self.assertRaises(RuntimeError):
                rejecting("private argument")
            timing.save("lab_example")
            output = timing.report(Path(work))
            self.assertNotIn("private", json.dumps(output))
            self.assertEqual(len(output), 1)
            self.assertGreaterEqual(output[0]["http"], 0)
            self.assertIn("cpu", output[0])

    def test_order_and_distinct_invocations(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work)
            for i, duration in enumerate((0.3, 5, 1)):
                (path / f"{i}.json").write_text(json.dumps({"suite":"lab_proxy", "wall":duration}))
            self.assertEqual([x["wall"] for x in timing.report(path)], [5, 1, 0.3])

    def test_signals_are_counted_without_container_metadata(self):
        self.assertEqual(timing.stop_counts("start\nkill 15\nkill 9\ndie\nstop\n"),
                         {"starts": 1, "stops": 1, "sigkill": 1})


if __name__ == "__main__":
    unittest.main()
