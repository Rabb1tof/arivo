"""Static checks for CI trust boundaries. No tokens or workflow commands are used."""

from pathlib import Path
import re
import subprocess
import sys
import unittest

import yaml


DIR = Path(__file__).resolve().parents[1] / ".github" / "workflows"
CI = yaml.load((DIR / "ci.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
CATALOG = yaml.load((DIR / "template-updates.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)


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

    def test_release_artifacts_are_available_before_native_upgrade(self):
        jobs = CI["jobs"]
        for arch, suffix in (("x86_64", ""), ("aarch64", "-arm")):
            build = jobs["build" + suffix]
            self.assertEqual(build["env"]["ARCH"], arch)
            self.assertNotIn("build_baseline.sh", str(build))
            self.assertIn("tests/load_scenarios.py", str(build))
            self.assertIn("arivo-linux-", str(build))
            native = jobs["native-upgrade" + suffix]
            self.assertEqual(native["needs"], ["revision", "build" + suffix])
            self.assertEqual(native["runs-on"], build["runs-on"])
            self.assertIn("tests/lab_upgrade.py", str(native))
            self.assertIn("sha256sum -c arivo.sha256", str(native))
        self.assertEqual(jobs["install"]["needs"], ["revision", "build", "lab-tools"])

    def test_both_binaries_run_every_install_group_and_proxy(self):
        jobs = CI["jobs"]
        required = {"apps", "server", "lifecycle", "data", "ssh", "proxy-none", "proxy-caddy", "proxy-traefik"}
        for job, parts in (("install", required), ("coverage-tests", required | {"core", "browser"})):
            strategy = jobs[job]["strategy"]
            suites = strategy["matrix"]["suite"]
            self.assertEqual(strategy["fail-fast"], "false")
            self.assertCountEqual(suites, parts)
            self.assertLessEqual(int(strategy["max-parallel"]), 6 if job == "coverage-tests" else 5)
        self.assertEqual(jobs["coverage-tests"]["needs"], ["revision", "coverage-build", "lab-tools"])
        self.assertEqual(jobs["coverage"]["needs"], ["revision", "coverage-build", "coverage-tests"])
        self.assertNotIn("arivo-linux-", str(jobs["coverage-tests"]))
        self.assertNotIn("arivo-instrumented", str(jobs["install"]))
        coverage = Path(__file__).with_name("coverage.sh").read_text(encoding="utf-8")
        suites = re.search(r"^parts=\(([^)]+)\)$", coverage, re.M).group(1).split()
        self.assertCountEqual(suites, jobs["coverage-tests"]["strategy"]["matrix"]["suite"])

    def test_installer_preserves_shared_fixtures_and_all_lab_entry_points(self):
        source = Path(__file__).with_name("ci_install.sh").read_text(encoding="utf-8")
        calls = re.findall(r"^\s*(?:run_lab (\w+) )?(?:/usr/bin/)?python3 -u tests/lab_(\w+)\.py",
                           source, re.M)
        expected = {
            "apps": "services ports monitoring stream deploy examples",
            "lifecycle": "domains remove_instance access external",
            "server": "catalog maintenance systemd control git ssh_git cleanup registry",
            "data": "clients migration backup network_templates",
            "ssh": "os_access ssh_keys ssh_terminal linux_accounts",
            "": "bootstrap lan ssh_config uninstall panel_container",
        }
        self.assertEqual({group for group, _ in calls}, set(expected))
        for group, scripts in expected.items():
            self.assertEqual([name for key, name in calls if key == group], scripts.split())

    def test_lab_packages_come_from_the_same_run(self):
        jobs = CI["jobs"]
        self.assertEqual(jobs["lab-tools"]["needs"], "revision")
        for key in ["install", "coverage-tests"]:
            downloads = [step for step in jobs[key]["steps"]
                         if step.get("with", {}).get("name") == "arivo-lab-tools"]
            self.assertEqual(len(downloads), 1)
            self.assertTrue(downloads[0]["uses"].startswith("actions/download-artifact@"))
            self.assertNotIn("run-id", downloads[0]["with"])
            self.assertIn("tests/ci_packages.sh", str(jobs[key]))
        self.assertNotIn("apt-get download busybox", Path(__file__).with_name("ci_install.sh").read_text())

    def test_both_rust_runs_keep_single_threaded_processes(self):
        for name in ("quality", "coverage-tests"):
            self.assertEqual(CI["jobs"][name]["env"]["RUST_TEST_THREADS"], "1")
        self.assertIn("ci_rust.py", str(CI["jobs"]["quality"]))
        self.assertIn("ci_rust.py", Path(__file__).with_name("coverage.sh").read_text())

    def test_new_ssh_controls_and_isolated_coverage_remain_in_the_gate(self):
        tests = Path(__file__).parent
        install=(tests/"ci_install.sh").read_text(encoding="utf-8")
        self.assertRegex(install, r'if \[\[ [^\n]*ARIVO_LAB_VM[^\n]*arivo-lab-\*[^\n]*\n +python3 -u tests/lab_ssh_config\.py\nfi')
        self.assertIn("tests/check_ssh_protection.sh",str(CI["jobs"]["quality"]))
        controls=(tests/"controls.cjs").read_text(encoding="utf-8")
        coverage=(tests/"ui_coverage.cjs").read_text(encoding="utf-8")
        for group, suite in [
            ("navigation_controls", "navigation-controls"),
            ("operations_review_controls", "operations-review-controls"),
            ("ssh_identity_controls", "ssh-identity-controls"),
            ("ssh_admin_browser", "ssh-admin-controls"),
            ("ssh_protection_browser", "ssh-protection-controls"),
        ]:
            self.assertEqual(controls.count(f"require('./{group}.cjs')"), 1)
            self.assertIn(f"'{suite}'",coverage)
            self.assertIn(f"'{suite}'",(tests/f"{group}.cjs").read_text(encoding="utf-8"))

    def test_instrumented_install_keeps_runtime_profiles_and_the_release_size_limit(self):
        tests = Path(__file__).parent
        build = (tests/"coverage.sh").read_text(encoding="utf-8")
        installed = (tests/"coverage_services.sh").read_text(encoding="utf-8")
        copy = (tests/"coverage_copy.sh").read_text(encoding="utf-8")
        for script in [build, installed]:
            self.assertIn("bash tests/coverage_copy.sh", script)
        self.assertIn('if (( bytes > 67108864 ))', copy)
        self.assertIn('[[ $before == "$after" ]]', copy)
        for part in ["cnts", "names", "data"]:
            self.assertIn("-x __llvm_prf_" + part, copy)
            self.assertNotIn("--remove-section=__llvm_prf_" + part, copy)
        self.assertIn('llvm-cov" export', build)
        self.assertIn('-object "$app"', build)
        self.assertIn("arguments+=(--require-all)", build)
        self.assertNotIn("pack-relative-relocs", str(CI))

    def test_no_browser_or_cargo_cache_on_release_tags(self):
        for name, spec in CI["jobs"].items():
            for step in spec.get("steps", []):
                if step.get("uses", "").startswith("actions/cache/restore@"):
                    self.assertRegex(step["if"], r"github.ref_type (!= 'tag'|== 'branch')", name)
                    self.assertNotIn("target", step["with"]["path"])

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
