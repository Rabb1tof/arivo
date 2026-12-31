"""Check CI structure and the predecessor guard with a credential-free fixture."""

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile
import unittest

import yaml


DIR = Path(__file__).resolve().parents[1] / ".github" / "workflows"
CI = yaml.load((DIR / "ci.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
CATALOG = yaml.load((DIR / "template-updates.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)


class Contributions(unittest.TestCase):
    def test_catalog_comparison_after_the_first_merge_into_an_untagged_branch(self):
        # Real Git history and diff. The isolated fixture captures the recipe
        # names instead of signing a catalog or launching Docker.
        script = Path(__file__).resolve().with_name("check_catalog.sh")
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            tests = folder / "tests"
            tests.mkdir()
            (tests / "catalog_updates_test.py").touch()
            (tests / "catalog_sign.sh").touch()
            (tests / "catalog_updates.py").write_text(
                "import sys, pathlib\n"
                "pathlib.Path(sys.argv[2]).write_text(' '.join(sys.argv[sys.argv.index('--')+1:]))\n"
                "pathlib.Path(sys.argv[4]).touch()\n"
            )
            cargo = folder / "cargo"
            cargo.write_text("#!/bin/sh\nexit 0\n")
            cargo.chmod(0o700)
            summary = folder / "summary"
            env = dict(PATH=work + os.pathsep + os.environ["PATH"], HOME=work,
                       GIT_CONFIG_NOSYSTEM="1", GITHUB_STEP_SUMMARY=str(summary),
                       GITHUB_OUTPUT=str(folder / "output"))

            def git(*args):
                subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=ci@example.test", *args],
                               cwd=work, env=env, check=True, capture_output=True, timeout=15)

            def compare():
                summary.write_text("")
                return subprocess.run(["bash", str(script)], cwd=work, env=env, text=True,
                                      capture_output=True, timeout=20)

            git("init", "--initial-branch=main")
            git("commit", "--allow-empty", "-m", "Initial project")
            git("switch", "-c", "integration")
            for name in ("before", "after"):
                recipe = folder / "templates" / name / "compose.yaml"
                recipe.parent.mkdir(parents=True)
                recipe.write_text("services: {}\n")
                git("add", "templates")
                git("commit", "-m", "Add " + name)
            git("switch", "main")
            git("merge", "--no-ff", "-m", "Merge reviewed integration", "integration")
            self.assertNotEqual(compare().returncode, 0, "missing history must fail the check")
            git("tag", "v0.19.0-rc.1", "HEAD^2^")
            result = compare()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Comparing recipes with v0.19.0-rc.1", result.stdout)
            self.assertEqual(summary.read_text(), "after")
            git("tag", "catalog-baseline", "HEAD^1")
            result = compare()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Comparing recipes with catalog-baseline", result.stdout)
            self.assertEqual(summary.read_text(), "after before")

    def test_language_inputs_and_fourth_language_fixture_are_checked_before_release(self):
        quality = CI["jobs"]["quality"]
        self.assertIn("quality", CI["jobs"]["gate"]["needs"])
        script = "\n".join(step.get("run", "") for step in quality["steps"])
        self.assertIn("python3 -I -B tools/i18n.py check --generated", script)
        self.assertIn("python3 -I -B tests/language_catalogs.py", script)
        self.assertIn("python3 -I -B tools/installer_catalog.py check", script)
        self.assertIn("python3 -I -B tests/language_docs.py", script)
        self.assertIn("--only-binary=:all: --require-hashes -r tools/inventory-requirements.txt", script)
        for scanner in ["tests/language_inventory.py", "tests/language_guard.py", "tools/i18n_guard.py"]:
            self.assertIn(f'"$reviewer" -I -B {scanner}', script)
        parallel = next(step["run"] for step in quality["steps"]
                        if "tests/fourth_language.py" in step.get("run", ""))
        self.assertIn('ARIVO_FOURTH_LANGUAGE_TARGET="$PWD/target"', parallel)
        self.assertLess(parallel.index('cp target/debug/arivo "$ARIVO_TEST_BINARY"'),
                        parallel.index('python3 -I -B tests/fourth_language.py'))
        self.assertIn('npm run test:browser -- "$ARIVO_TEST_BINARY" || status=$?', parallel)
        self.assertIn('wait "$language_pid" || status=$?', parallel)
        self.assertTrue(parallel.strip().endswith('exit "$status"'))
        baseline = (Path(__file__).parent / "build_baseline.sh").read_text(encoding="utf-8")
        self.assertIn(" i18n ", baseline)
        self.assertIn("tools/i18n.py", baseline)

    def test_dependency_updates_follow_the_repository_default_branch(self):
        dependabot = yaml.safe_load((DIR.parent / "dependabot.yml").read_text(encoding="utf-8"))
        self.assertEqual({row["package-ecosystem"] for row in dependabot["updates"]},
                         {"cargo", "npm", "github-actions"})
        for row in dependabot["updates"]:
            self.assertNotIn("target-branch", row)
            self.assertIn("dependencies", row["labels"])

    def test_generated_contributions_include_review_and_revision_context(self):
        proposal = CATALOG["jobs"]["propose"]["steps"][-1]["run"]
        self.assertIn("git commit -m 'Update reviewed Arivo application image candidates'", proposal)
        self.assertIn("--title 'Update application images in the Arivo catalog'", proposal)
        self.assertIn('--body-file "$RUNNER_TEMP/proposal/report.md"', proposal)
        gate = CI["jobs"]["gate"]["steps"][-1]
        self.assertEqual(gate["env"]["REVISION"], "${{ needs.revision.outputs.sha }}")
        self.assertIn('echo "All required checks passed for $REVISION." >> "$GITHUB_STEP_SUMMARY"',
                      gate["run"])

    def test_signed_histories_and_legacy_manifest_in_a_disposable_channel(self):
        source = DIR.parents[1]
        sign = CI["jobs"]["release"]["steps"][-2]["run"]
        self.assertIn('tools/i18n.py notes --links "$GITHUB_REPOSITORY" "$GITHUB_REF_NAME"', sign)
        self.assertLess(sign.index("unset SIGNING_KEY"), sign.index("tools/i18n.py notes"))
        tool = [sys.executable, "-I", "-B", str(source / "tools/i18n.py"), "notes"]
        tag = next(
            x[3:]
            for x in (source / "CHANGELOG.md").read_text().splitlines()
            if x.startswith("## v")
        )
        links = subprocess.check_output([*tool, "--links", "example/arivo", tag], text=True)
        wrong = subprocess.run(
            [*tool, "--links", "example/arivo", "v999.0.0-test.1"], capture_output=True, check=False
        )
        self.assertNotEqual(wrong.returncode, 0)
        files = subprocess.check_output(tool, text=True).splitlines()
        self.assertTrue({"CHANGELOG.md", "CHANGELOG.ru.md", "CHANGELOG.de.md"} <= set(files))
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            key = folder / "test.pem"
            payload = folder / "fixture"
            payload.write_bytes(b"fixture")
            mirror = folder / "channel"
            subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)
            for arch in ("x86_64", "aarch64"):
                env = {"PATH": os.environ["PATH"], "ARIVO_ARCH": arch, "ARIVO_VERSION": tag[1:]}
                subprocess.run(
                    ["sh", source / "packaging/package.sh", payload, key, mirror, mirror.as_uri()],
                    check=True,
                    env=env,
                    capture_output=True,
                    timeout=30,
                )
            expected = set()
            for filename in files:
                # Every approved history is signed. Only those covering the
                # published version can be linked from its release page.
                headings = (source / filename).read_text(encoding="utf-8").splitlines()
                self.assertEqual(
                    f"https://github.com/example/arivo/blob/{tag}/{filename}" in links,
                    f"## {tag}" in headings,
                )
                notes = mirror / filename
                sig = notes.with_suffix(".sig")
                self.assertEqual(notes.read_bytes(), (source / filename).read_bytes())
                self.assertEqual(sig.stat().st_size, 64)
                verify = [
                    "openssl",
                    "pkeyutl",
                    "-verify",
                    "-pubin",
                    "-inkey",
                    mirror / "release.pub",
                    "-rawin",
                    "-in",
                    notes,
                    "-sigfile",
                ]
                subprocess.run([*verify, sig], check=True, capture_output=True)
                if filename != "CHANGELOG.md":
                    self.assertNotEqual(
                        subprocess.run(
                            [*verify, mirror / "CHANGELOG.sig"], check=False, capture_output=True
                        ).returncode,
                        0,
                    )
                expected.update([notes.name, sig.name])
            sums = (mirror / "SHA256SUMS").read_text().splitlines()
            signed = [line.split()[-1] for line in sums if "CHANGELOG" in line]
            self.assertCountEqual(signed, expected)
            self.assertEqual({p.name for p in mirror.glob("CHANGELOG*")}, expected)
            subprocess.run(
                ["sha256sum", "-c", "SHA256SUMS"], cwd=mirror, capture_output=True, check=True
            )
            for arch in ("x86_64", "aarch64"):
                manifest = json.loads((mirror / f"arivo-linux-{arch}.json").read_bytes())
                self.assertEqual(
                    set(manifest), {"arch", "version", "bytes", "sha256", "archive_sha256"}
                )
                self.assertEqual(manifest["version"], tag[1:])

    def test_release_text_and_channel_with_a_local_publisher(self):
        script = CI["jobs"]["release"]["steps"][-1]["run"]
        self.assertIn('gh release create "$GITHUB_REF_NAME"', script)
        for tag, prerelease in [("v1.2.3-rc.1", True), ("v1.2.3", False)]:
            with self.subTest(tag=tag), tempfile.TemporaryDirectory() as work:
                root = Path(work)
                dist = root / "dist"
                dist.mkdir()
                for name in ("install.sh", "uninstall.sh", "install-panel.txt"):
                    (dist / name).write_text("fixture " + name + "\n")
                (root / "CHANGELOG.md").write_text(
                    f"## {tag}\n\n- Check updates for München\n\n## v1.2.2\n\n- Other entry\n"
                )
                # The optional Polish history covers only an earlier tag.
                for name in ("CHANGELOG.md", "CHANGELOG.ru.md", "CHANGELOG.de.md", "CHANGELOG.pl.md"):
                    (dist / name).write_text("fixture " + name)
                    (dist / name.replace(".md", ".sig")).write_bytes(b"fixture")
                (root / "history-links.md").write_text(
                    " · ".join(
                        f"[{name}](https://github.com/example/arivo/blob/{tag}/CHANGELOG{suffix}.md)"
                        for name, suffix in (
                            ("English", ""),
                            ("Русский", ".ru"),
                            ("Deutsch", ".de"),
                        )
                    )
                    + "\n"
                )
                env = {
                    "PATH": os.environ["PATH"],
                    "RUNNER_TEMP": work,
                    "GITHUB_REPOSITORY": "example/arivo",
                    "GITHUB_REF_NAME": tag,
                    "GITHUB_RUN_ID": "123",
                    "ARIVO_CHANNEL": "https://example.invalid/" + tag,
                }
                result = subprocess.run(
                    [
                        "bash",
                        "-eu",
                        "-o",
                        "pipefail",
                        "-c",
                        'gh() { printf "%s\\n" "$@"; }\n' + script,
                    ],
                    capture_output=True,
                    check=True,
                    text=True,
                    cwd=work,
                    env=env,
                    timeout=10,
                )
                args = result.stdout.splitlines()
                self.assertEqual(args[:3], ["release", "create", tag])
                self.assertIn("--verify-tag", args)
                self.assertEqual("--prerelease" in args, prerelease)
                self.assertEqual("--latest=false" in args, prerelease)
                self.assertEqual("--latest" in args, not prerelease)
                self.assertEqual(args[args.index("--title") + 1], "Arivo " + tag)
                notes = (root / "release.md").read_text()
                self.assertIn("Check updates for München", notes)
                self.assertNotIn("Other entry", notes)
                for suffix in ("", ".ru", ".de"):
                    self.assertIn(f"/blob/{tag}/CHANGELOG{suffix}.md", notes)
                    self.assertIn(f"dist/CHANGELOG{suffix}.md", args)
                    self.assertIn(f"dist/CHANGELOG{suffix}.sig", args)
                self.assertNotIn(f"/blob/{tag}/CHANGELOG.pl.md", notes)
                self.assertIn("dist/CHANGELOG.pl.md", args)
                self.assertIn("dist/CHANGELOG.pl.sig", args)
                self.assertIn("--profile basic", notes)
                self.assertIn("--profile observe", notes)
                self.assertIn("--keep-apps", notes)
                self.assertIn("removes Arivo apps and their data", notes)
                self.assertEqual("This is a prerelease" in notes, prerelease)
                self.assertEqual("sudo arivo update" in notes, not prerelease)
                for name in ("install.sh", "uninstall.sh"):
                    self.assertIn(f"{env['ARIVO_CHANNEL']}/{name}", notes)
                    self.assertIn(hashlib.sha256((dist / name).read_bytes()).hexdigest(), notes)

    def test_issue_forms_preserve_language_choice_and_reporting_contracts(self):
        forms = DIR.parent / "ISSUE_TEMPLATE"
        config = yaml.safe_load((forms / "config.yml").read_text(encoding="utf-8"))
        self.assertIs(config["blank_issues_enabled"], False)
        private = "https://github.com/Rabb1tof/arivo/security/advisories/new"
        self.assertIn(private, {link["url"] for link in config["contact_links"]})
        expected = [
            ("bug", "bug", {"version", "environment", "steps", "expected", "actual"}),
            ("feature", "enhancement", {"need", "outcome"}),
            ("question", "question", {"goal"}),
            ("docs", "documentation", {"page", "problem"}),
        ]
        english = [f"0{i}-{name}.yml" for i, (name, _, _) in enumerate(expected, 1)]
        choices = sorted(path.name for path in forms.glob("*.yml") if path.name != "config.yml")
        self.assertEqual(choices[:4], english)
        titles = ["Bug report", "Feature request", "Setup question", "Documentation"]
        seen = set()
        for i, (name, label, required) in enumerate(expected, 1):
            contract = {}
            for language, filename in [("en", english[i - 1]), ("ru", f"1{i}-{name}-ru.yml")]:
                with self.subTest(filename=filename):
                    form = yaml.safe_load((forms / filename).read_text(encoding="utf-8"))
                    self.assertNotIn(form["name"], seen)
                    seen.add(form["name"])
                    self.assertEqual(form["labels"], [label])
                    self.assertIn(private, form["body"][0]["attributes"]["value"])
                    fields = {}
                    labels = set()
                    for row in form["body"]:
                        if row["type"] == "markdown":
                            continue
                        field = row["id"]
                        self.assertRegex(field, r"^[A-Za-z0-9_-]+$")
                        self.assertNotIn(field, fields)
                        text = row["attributes"]["label"]
                        self.assertTrue(text.strip())
                        self.assertNotIn(text, labels)
                        labels.add(text)
                        fields[field] = (row["type"], row.get("validations", {}).get("required", False))
                    self.assertEqual({key for key, (_, needed) in fields.items() if needed}, required)
                    if name in {"bug", "feature"}:
                        self.assertTrue({"acceptance", "effects", "risks", "boundaries"} <= fields.keys())
                    if language == "en":
                        self.assertEqual(form["name"], titles[i - 1])
                        self.assertNotIn("english_summary", fields)
                        contract = fields
                    else:
                        self.assertTrue(form["name"].startswith("Русский · "))
                        self.assertEqual(fields.pop("english_summary"), ("textarea", False))
                        self.assertEqual(fields, contract)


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

    def test_predecessor_and_release_build_independently_on_matching_runners(self):
        jobs = CI["jobs"]
        for arch, suffix in (("x86_64", ""), ("aarch64", "-arm")):
            build = jobs["build" + suffix]
            self.assertEqual(build["env"]["ARCH"], arch)
            self.assertEqual(build["needs"], "revision")
            self.assertNotIn("build_baseline.sh", str(build))
            self.assertIn("tests/load_scenarios.py", str(build))
            self.assertIn("arivo-linux-", str(build))
            producer = jobs["dependencies" + suffix]
            self.assertEqual(producer["needs"], "revision")
            self.assertEqual(producer["runs-on"], build["runs-on"])
            self.assertEqual(producer["env"]["ARCH"], arch)
            self.assertIn("tests/audit_proxies.py", str(producer))
            self.assertIn("tests/build_baseline.sh", str(producer))
            self.assertIn("cargo fetch --locked", str(producer))
            self.assertIn("prior_sha256", producer["outputs"])
            native = jobs["native-upgrade" + suffix]
            self.assertEqual(native["needs"], ["revision", "build" + suffix, "dependencies" + suffix])
            self.assertEqual(native["runs-on"], build["runs-on"])
            self.assertEqual(native["env"]["ARCH"], arch)
            self.assertIn(f"needs.dependencies{suffix}.outputs.prior_sha256", native["env"]["PRIOR_SHA256"])
            self.assertNotIn("build_baseline.sh", str(native))
            self.assertNotIn("cargo ", str(native))
            prior = "arivo-prior-${{ env.ARCH }}"
            for job, action in [(producer, "upload"), (native, "download")]:
                transfers = [step["with"] for step in job["steps"]
                             if step.get("uses", "").startswith(f"actions/{action}-artifact@")
                             and step["with"].get("name") == prior]
                self.assertEqual(len(transfers), 1)
                self.assertNotIn("run-id", transfers[0])
                self.assertNotIn("dist", transfers[0]["path"])
            self.assertNotIn("arivo-prior", str(jobs["release"]))
            self.assertIn("arivo-linux-*", str(jobs["release"]))
            self.assertIn("tests/lab_upgrade.py", str(native))
            self.assertEqual(str(native).count("sha256sum -c arivo.sha256"), 2)
        self.assertEqual(jobs["install"]["needs"], ["revision", "build", "lab-tools"])

    @unittest.skipUnless(sys.platform == "linux", "the native jobs run on Linux")
    def test_prior_is_checked_before_it_becomes_executable(self):
        steps = CI["jobs"]["native-upgrade"]["steps"]
        check = next(s["run"] for s in steps if s.get("name") == "Verify synthetic predecessor")
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "prior"
            path.mkdir()
            binary = path / "arivo-prior"
            binary.write_bytes(b"fixture")
            env = dict(PATH=os.defpath, ARCH=platform.machine(), RUNNER_TEMP=work,
                       PRIOR_SHA256=hashlib.sha256(binary.read_bytes()).hexdigest())
            for case, changes in (("foreign architecture", {"ARCH":"other"}),
                                  ("missing digest", {"PRIOR_SHA256":""}),
                                  ("damaged file", {"PRIOR_SHA256":"0"*64}),
                                  ("original", {})):
                with self.subTest(case=case):
                    result = subprocess.run(["bash", "-e", "-c", check], cwd=work,
                                            env=env | changes, capture_output=True, timeout=5)
                    self.assertEqual(result.returncode == 0, not changes)
                    self.assertEqual(os.access(binary, os.X_OK), not changes)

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
            "lifecycle": "domains remove_instance access examples external",
            "server": "catalog maintenance systemd control git ssh_git cleanup registry",
            "data": "clients migration backup network_templates",
            "ssh": "os_access ssh_keys ssh_terminal linux_accounts",
            "": "bootstrap lan ssh_config examples uninstall panel_container",
        }
        self.assertEqual({group for group, _ in calls}, set(expected))
        for group, scripts in expected.items():
            self.assertEqual([name for key, name in calls if key == group], scripts.split())
        self.assertIn("run_lab apps python3 -u tests/lab_examples.py browser", source)
        self.assertIn("run_lab lifecycle python3 -u tests/lab_examples.py compose", source)
        self.assertEqual(source.count("tests/lab_examples.py"), 3)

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
        # Keep the application on the regular debug profile. Size overrides are
        # only for individual, uninstrumented dependencies in the CI build.
        lock = (tests.parent / "Cargo.lock").read_text(encoding="utf-8")
        external = set(re.findall(r'^name = "([^"]+)"\nversion = "[^"]+"\nsource = ', lock, re.M))
        selection = re.search(r"local -a compact=\(([^)]+)\)", build)
        self.assertIsNotNone(selection)
        names = selection[1].split()
        self.assertTrue(names)
        self.assertEqual(len(names), len(set(names)))
        self.assertFalse(set(names) - external)
        self.assertIn('for dependency in "${compact[@]}"', build)
        self.assertEqual(build.count("opt-level"), 1)
        self.assertIn('profile.dev.package.$dependency.opt-level=', build)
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
        self.assertIn("main", CATALOG["on"]["push"]["branches"])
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
