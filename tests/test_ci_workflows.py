"""Static checks for CI trust boundaries. No tokens or workflow commands are used."""

from pathlib import Path
import subprocess
import sys
import unittest

import yaml


DIR = Path(__file__).resolve().parents[1] / ".github" / "workflows"
CI = yaml.load((DIR / "ci.yml").read_text(), Loader=yaml.BaseLoader)
CATALOG = yaml.load((DIR / "template-updates.yml").read_text(), Loader=yaml.BaseLoader)


class Workflows(unittest.TestCase):
    def test_pull_requests_have_a_complete_gate(self):
        self.assertIn("pull_request", CI["on"])
        self.assertNotIn("pull_request_target", CI["on"])
        jobs = CI["jobs"]
        gate = jobs["gate"]
        self.assertEqual(gate["if"], "always()")
        self.assertEqual(gate["name"], "Arivo CI gate")
        self.assertEqual(set(gate["needs"]), set(jobs) - {
            "gate", "release", "catalog-release", "verify-release",
        })
        requirement = gate["steps"][0]["run"]
        self.assertIn(f"length == {len(gate['needs'])}", requirement)
        self.assertIn('all(.[]; .result == "success")', requirement)
        for job in gate["needs"]:
            spec = jobs[job]
            self.assertNotIn("if", spec, job)
            self.assertNotIn("environment", spec, job)
            self.assertNotIn("write", spec.get("permissions", {}).values(), job)
            self.assertNotIn("secrets.", str(spec), job)
            if job != "revision":
                checkout = next(step for step in spec["steps"]
                                if step.get("uses", "").startswith("actions/checkout@"))
                self.assertEqual(checkout["with"]["ref"], "${{ needs.revision.outputs.sha }}")
        for job in ("release", "catalog-release"):
            self.assertEqual(jobs[job]["needs"], "gate")
            self.assertIn("refs/tags/", jobs[job]["if"])

    def test_published_upgrade_matrix_keeps_each_baseline_isolated(self):
        matrix = CI["jobs"]["published-upgrade"]["strategy"]["matrix"]
        self.assertEqual(set(matrix["arch"]), {"x86_64", "aarch64"})
        self.assertEqual(set(matrix["baseline"]), {"v0.3.3", "v0.14.0-rc.1"})

    def test_importing_the_upgrade_fixture_preserves_its_binary_and_tag(self):
        check = """import sys
sys.path.insert(0,sys.argv[1])
sys.argv = ["lab_published_upgrade.py", *sys.argv[2:]]
arguments = sys.argv.copy()
import lab_published_upgrade as upgrade
assert sys.argv == arguments, sys.argv
assert sys.argv[2] in upgrade.SCHEMAS
"""
        for tag in CI["jobs"]["published-upgrade"]["strategy"]["matrix"]["baseline"]:
            subprocess.run([sys.executable, "-I", "-B", "-c", check, str(Path(__file__).parent),
                            "dist/arivo", tag], check=True, timeout=15)

    def test_discovery_cannot_publish_from_a_branch_push(self):
        self.assertIn("integration/roadmap", CATALOG["on"]["push"]["branches"])
        self.assertEqual(CATALOG["permissions"], {"contents": "read"})
        discover, propose, dispatch = (CATALOG["jobs"][name] for name in
                                      ("discover", "propose", "check-proposal"))
        self.assertNotIn("permissions", discover)
        self.assertNotIn("actions", propose["permissions"])
        self.assertIn("github.event.repository.default_branch", propose["if"])
        self.assertIn("github.event_name == 'schedule'", propose["if"])
        self.assertNotIn("'push'", propose["if"])
        self.assertEqual(dispatch["needs"], "propose")
        self.assertEqual(dispatch["permissions"], {"actions": "write", "pull-requests": "read"})
        self.assertNotIn("checkout", str(dispatch["steps"]))
        self.assertIn("gh workflow run ci.yml", str(dispatch["steps"]))

    def test_pinned_actions_and_no_checkout_credentials(self):
        for workflow in [CI, CATALOG]:
            for job in workflow["jobs"].values():
                for step in job["steps"]:
                    if "uses" in step:
                        self.assertRegex(step["uses"], r"^actions/[\w/-]+@[0-9a-f]{40}$")
                        if step["uses"].startswith("actions/checkout@"):
                            self.assertEqual(step["with"]["persist-credentials"], "false")


if __name__ == "__main__":
    unittest.main()
