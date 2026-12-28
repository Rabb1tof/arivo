"""Use synthetic counters only. No Docker or live credentials are needed."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import ci_timing as timing


class Timing(unittest.TestCase):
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
