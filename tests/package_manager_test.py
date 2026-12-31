"""Resolver guardrails only, never ask the host to perform a transaction."""
import ast
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

spec = importlib.util.spec_from_file_location("arivo_packages", Path(__file__).resolve().parents[1]/"packaging"/"packages.py")
packages = importlib.util.module_from_spec(spec)
spec.loader.exec_module(packages)


class Transactions(unittest.TestCase):
    def setUp(self):
        self.target=packages.row("nginx","amd64","","1.2","Ubuntu",True,125,280)
        self.dependency=packages.row("libapp","amd64","","1.0","Ubuntu",True,10,9)
        self.data={"manager":"apt","mode":"install","names":["nginx"],"catalog":["nginx"]}

    def plan(self, *items):
        return packages.details(self.data,list(items),[],set())

    def test_adapter_messages_have_validated_placeholders_and_stages(self):
        base = Path(__file__).resolve().parents[1]
        source = ast.parse((base / "packaging/packages.py").read_text(encoding="utf-8"))
        contracts = json.loads((base / "i18n/contracts.json").read_text(encoding="utf-8"))
        messages = json.loads((base / "i18n/locales/en/server.json").read_text(encoding="utf-8"))
        for call in ast.walk(source):
            if not isinstance(call, ast.Call) or getattr(call.func, "id", None) != "notice":
                continue
            if isinstance(call.args[0], ast.Constant):
                names = [call.args[0].value]
            else:
                self.assertEqual(ast.unparse(call.args[0]), "'stage_' + stage")
                names = ["stage_" + stage for stage in (
                    "download", "configure", "triggers", "unpack", "apply", "apply_dpkg", "verify_dpkg")]
            for name in names:
                key = "server.package." + name
                self.assertIn(key, messages)
                self.assertEqual(set(contracts.get(key, {}).get("args", {})), {k.arg for k in call.keywords}, key)

    def test_backport_is_compared_to_its_distribution_fix_not_upstream(self):
        try:
            import apt_pkg
        except ModuleNotFoundError:
            self.skipTest("requires Debian version comparison")
        apt_pkg.init_system()
        origin=SimpleNamespace(archive="stable-security",site="deb.debian.org",trusted=True,origin="Debian")
        def version(n):
            return SimpleNamespace(origins=[origin],version=n,source_name="sample",source_version=n)
        package=SimpleNamespace(shortname="sample-bin",is_installed=True,architecture=lambda: "amd64",
            installed=version("1:1.0-1+deb12u7"),candidate=version("1:1.0-1+deb12u9"))
        fixes=[dict(name="sample",source=True,vendor="Debian",fixed="1:1.0-1+deb12u6",code="DSA-1"),
               dict(name="sample",source=True,vendor="Debian",fixed="1:1.0-1+deb12u8",code="DSA-2")]
        results=packages.distro_fixes([package],fixes,apt_pkg.version_compare,set())
        self.assertEqual([x["status"] for x in results],["resolved","vendor"])
        pending=packages.distro_fixes([package],fixes,apt_pkg.version_compare,set(),{"sample-bin:amd64"})
        self.assertEqual([x["status"] for x in pending],["review","review"])
        origin.trusted=False
        uncertain=packages.distro_fixes([package],fixes,apt_pkg.version_compare,set())
        self.assertEqual([x["status"] for x in uncertain],["review","review"])

    def test_signed_mirror_list_can_have_an_empty_site(self):
        version=SimpleNamespace(uri="mirror+file:/etc/apt/apt-mirrors.txt/pool/universe/t/tree.deb")
        archive=SimpleNamespace(trusted=True,site="",origin="Ubuntu")
        self.assertTrue(packages.trusted_origin(archive,version,set()))
        self.assertFalse(packages.trusted_origin(archive,version,{""}))
        self.assertFalse(packages.trusted_origin(archive,SimpleNamespace(uri="file:/tmp/local.deb"),set()))
        archive.trusted=False
        self.assertFalse(packages.trusted_origin(archive,version,set()))

    def test_explicit_apt_trust_override_is_not_a_signed_origin(self):
        source = ("deb [trusted=yes] https://fixture-user:test@example.test:8443/debian stable main\n"
                  "deb [allow-weak=yes] https://[2001:db8::1]:8080/debian stable main\n"
                  "deb [allow-insecure=yes] file:/tmp/example ./\n")
        with patch.object(packages.glob, "glob", return_value=[]), \
             patch.object(Path, "is_file", return_value=True), patch.object(Path, "read_text", return_value=source):
            rejected = packages.unverified_sources()
        self.assertEqual(rejected, {"example.test", "2001:db8::1", ""})
        for site in ("EXAMPLE.test:8443", "[2001:db8::1]:8080"):
            self.assertFalse(packages.trusted_origin(SimpleNamespace(trusted=True,site=site),None,rejected))
        self.assertTrue(packages.trusted_origin(SimpleNamespace(trusted=True,site="other.test"),None,rejected))

    def test_deployment_packages_use_trusted_sources_and_modern_compose(self):
        for manager, client in [("apt","openssh-client"), ("dnf","openssh-clients"), ("dnf5","openssh-clients")]:
            for name in [client, "git", "smartmontools", "docker-compose"]:
                self.data.update(manager=manager, names=[name], catalog=[name])
                component=packages.row(name, "amd64", "", "2:2.33.1-1", "fixture", True)
                preview=self.plan(component)
                self.assertEqual(preview["blocked"],[])
                self.assertTrue(self.plan(component|dict(trusted=False))["blocked"])
                self.assertNotIn("sshd.service",preview["services"])
                if name=="docker-compose":
                    self.assertTrue(self.plan(component|dict(version="1.29.2"))["blocked"])

    def test_scoped_installer_and_dependent_upgrade_are_separate(self):
        with self.assertRaises(packages.Refused):
            packages.dispatch(self.data|{"names":["curl --other"]})
        plan=self.plan(self.target,self.dependency)
        self.assertEqual(plan["download"],135)
        self.assertEqual(plan["space"],289)
        self.assertIn("nginx.service",plan["services"])
        self.assertTrue(next(p for p in plan["changes"] if p["name"]=="libapp")["dependency"])
        for changed in [dict(current="0.9"),dict(trusted=False),dict(held=True)]:
            self.assertTrue(self.plan(self.target,self.dependency|changed)["blocked"])

    def test_recalculated_transaction_and_maintenance_window(self):
        now=int(time.time())
        plan=self.plan(self.target)
        req=self.data|dict(apply=True,confirm=True,transaction=plan["transaction"],start=now-20,end=now+120)
        self.assertTrue(packages.authorize(req,plan))
        with self.assertRaises(packages.Refused):
            packages.authorize(req,self.plan())
        empty=self.plan()
        self.assertFalse(packages.authorize(req|dict(transaction=empty["transaction"]),empty))
        for other in ("dnf", "dnf5"):
            self.assertFalse(packages.authorize(req|dict(manager=other),empty))
        for params in [dict(end=now-1),dict(start=now+60),dict(transaction="stale"),dict(confirm=False)]:
            with self.assertRaises(packages.Refused):
                packages.authorize(req|params,plan)
        for modification in [dict(version="other"),dict(source="elsewhere"),dict(checksum="changed")]:
            with self.assertRaises(packages.Refused):
                packages.authorize(req,self.plan(self.target|modification))
        kernel=packages.row("linux-image-generic","amd64","","2","Ubuntu",True,security=True)
        plan=self.plan(kernel)
        self.assertTrue(plan["possible_reboot"])
        req.update(transaction=plan["transaction"])
        with self.assertRaises(packages.Refused):packages.authorize(req,plan)
        self.assertTrue(packages.authorize(req|dict(impact=True),plan))

    def test_conflicting_native_lock_is_left_intact(self):
        from fcntl import LOCK_EX, lockf
        import subprocess
        import sys
        with tempfile.TemporaryDirectory() as work:
            file=Path(work)/"manager.lock"
            with file.open("w") as stream:
                stream.write("held")
                stream.flush()
                lockf(stream,LOCK_EX)
                # A child process obtains its own lock table, as a second apt user would.
                child="""import sys,importlib.util
from unittest.mock import patch
spec=importlib.util.spec_from_file_location("pkg",sys.argv[1])
p=importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)
real=open
with patch("builtins.open",side_effect=lambda *a,**kw:real(sys.argv[2],"rb")):
    try:p.check_locks("apt")
    except p.Refused:sys.exit(0)
    sys.exit(1)
"""
                subprocess.run([sys.executable,"-I","-B","-c",child,packages.__file__,file],check=True)
                self.assertEqual(file.read_text(),"held")

    def test_dnf_refuses_a_name_that_is_not_an_installed_identity(self):
        with self.assertRaises(packages.Refused):
            packages.rpm_request(dict(mode="upgrade",names=["fake:x86_64"]),{}, {},{},set(),lambda p:p)
        for bad in ["-d","file:///tmp/other.rpm","name;id","archive.zip"]:
            with self.assertRaises(packages.Refused):
                packages.dispatch(dict(mode="upgrade",manager="dnf",names=[bad]))


class DpkgRecovery(unittest.TestCase):
    def setUp(self):
        self.data = dict(manager="apt", mode="configure", names=[])
        self.state = {
            "curl:amd64": dict(version="2", status="iU ", pending="", awaited=""),
            "agent:all": dict(version="1", status="iF ", pending="", awaited=""),
            "hooks:amd64": dict(version="3", status="it ", pending="test-hook", awaited=""),
            "waiting:amd64": dict(version="1", status="iW ", pending="", awaited="hooks"),
        }

    def plan(self):
        cache = MagicMock(dpkg_journal_dirty=False, broken_count=0)

        def package(key):
            entry = self.state["agent:all" if key == "agent" else key]
            return SimpleNamespace(installed=SimpleNamespace(version=entry["version"]),
                                   installed_files=["/usr/lib/systemd/system/test.service"])
        cache.get.side_effect = package
        issues = packages.recovery_issues(cache, self.state)
        return packages.recovery_plan(self.data, cache, self.state, issues, self.state, "amd64")

    def test_recovery_distinguishes_matching_versions_from_unrelated_packages(self):
        unknown = self.plan()
        self.assertTrue(all(row["matches_plan"] is None for row in unknown["changes"]))
        self.data["last_plan"] = [dict(id="agent:amd64", version="1"), dict(id="curl:amd64", version="1"),
                                  dict(id="hooks:arm64", version="3"), dict(id="waiting:amd64", version="1")]
        review = self.plan()
        self.assertEqual({row["id"]: row["matches_plan"] for row in review["changes"]},
                         {"agent:all": True, "curl:amd64": False, "hooks:amd64": False, "waiting:amd64": True})
        self.assertNotEqual(review["transaction"], unknown["transaction"])
        with patch.object(packages, "preflight", side_effect=packages.Refused("reached preflight")):
            request = dict(self.data, confirm=True, impact=True, apply=True, transaction=review["transaction"],
                           start=int(time.time()) - 1, end=int(time.time()) + 600)
            with self.assertRaisesRegex(packages.Refused, "reached preflight"):
                packages.apply_apt(request, review, None, "amd64", None, None)

    def test_partial_transaction_is_visible_even_without_a_local_receipt(self):
        output = ("curl\tamd64\t2\tiU \t\t\nsudo\tamd64\t1\tii \t\t\n"
                  "libc-bin\tamd64\t3\tit \t\thook\nhelper\tall\t2\tii \t\t\n")
        with patch.object(packages.subprocess, "check_output", return_value=output):
            records = packages.dpkg_records(Path("/mock"))
        actual = lambda targets: {p["id"]: p["state"] for p in packages.package_states(records, targets, "amd64")}
        self.assertEqual(actual([]), {"curl:amd64": "configure", "libc-bin:amd64": "triggers"})
        expected = [dict(id=name + ":amd64", version="2") for name in ["curl", "sudo", "helper"]]
        self.assertEqual(actual(expected), {"curl:amd64": "configure", "libc-bin:amd64": "triggers",
                                            "sudo:amd64": "unchanged", "helper:all": "installed"})
        with self.assertRaises(packages.Refused):
            packages.check_result(records, expected[:1], "amd64")
        records["curl:amd64"]["status"] = records["libc-bin:amd64"]["status"] = "ii "
        with self.assertRaises(packages.Refused):
            packages.check_result(records, expected, "amd64")
        records["sudo:amd64"]["version"] = "2"
        packages.check_result(records, expected, "amd64")
        self.assertEqual(actual([dict(id="missing:amd64",version="2")]),{"missing:amd64":"unchanged"})

    def test_configuration_review_binds_versions_status_and_triggers(self):
        plan = self.plan()
        self.assertEqual(plan["services"], ["test.service"])
        self.assertFalse(plan["blocked"])
        self.assertEqual(plan["download"], 0)
        request = dict(self.data, confirm=True, impact=True, apply=True, transaction=plan["transaction"],
                       start=int(time.time()) - 1, end=int(time.time()) + 600)
        self.assertTrue(packages.authorize(request, plan))
        for field in ("impact", "confirm"):
            with self.assertRaises(packages.Refused):
                packages.authorize(request | {field: False}, plan)
        for key, field, value in [("curl:amd64", "version", "3"), ("agent:all", "status", "iU "),
                                  ("hooks:amd64", "pending", "different")]:
            with patch.dict(self.state[key], {field: value}), self.assertRaises(packages.Refused):
                packages.authorize(request, self.plan())
        for flag in ("hU ", "iHR", "iH ", "rF ", "iW ", "it "):
            with patch.dict(self.state["curl:amd64"], {"status": flag}):
                self.assertTrue(self.plan()["blocked"])
        with patch.dict(self.state["waiting:amd64"], {"awaited": "missing"}):
            self.assertTrue(self.plan()["blocked"])
        with patch.object(packages, "check_locks"), self.assertRaises(packages.Refused):
            packages.dispatch(self.data | dict(names=["curl"]))

    def test_new_trigger_requires_another_confirmation(self):
        extra = dict(version="1", status="it ", pending="unreviewed", awaited="")
        for key in ["extra:amd64", "hooks:amd64"]:
            with patch.object(packages, "dpkg_step") as run, \
                 patch.object(packages, "dpkg_records", return_value={key: extra}), \
                 self.assertRaises(packages.Refused):
                packages.configure(None, None, self.state)
            run.assert_called_once_with(None, "--configure", ["curl:amd64", "agent:all"])
        pending = {"hooks:amd64": self.state["hooks:amd64"]}
        with patch.object(packages, "dpkg_step") as run, patch.object(packages, "dpkg_records", return_value=pending):
            packages.configure(None, None, self.state)
        self.assertEqual(run.call_args_list[1].args, (None, "--triggers-only", ["hooks:amd64"]))

    def test_denial_is_before_unpack_and_failure_reconciles_real_states(self):
        data = dict(manager="apt", mode="upgrade", names=["curl:amd64","sudo:amd64"], apply=True, confirm=True,
                    start=int(time.time()) - 1, end=int(time.time()) + 600)
        changes = [packages.row(pkg, "amd64", "1", "2", "Debian", True) for pkg in ("curl", "sudo")]
        plan = packages.details(data, changes, [], set())
        data["transaction"] = plan["transaction"]
        operation = MagicMock(side_effect=RuntimeError("private-value"))
        with patch.object(packages, "preflight", side_effect=packages.Refused("no SUID")), self.assertRaises(packages.Refused):
            packages.apply_apt(data, plan, None, "amd64", None, operation)
        operation.assert_not_called()
        blocked = packages.details(data, [changes[0] | dict(trusted=False), changes[1]], [], set())
        with self.assertRaises(packages.Refused):
            packages.apply_apt(data, blocked, None, "amd64", None, operation)
        operation.assert_not_called()
        actual = {"curl:amd64": self.state["curl:amd64"], "sudo:amd64": dict(version="1", status="ii ")}
        with patch.object(packages, "preflight"), patch.object(packages, "dpkg_records", return_value=actual) as read, \
             self.assertRaises(packages.Refused) as failure:
            packages.apply_apt(data, plan, None, "amd64", None, operation)
        operation.assert_called_once()
        read.assert_called_once()
        report = failure.exception.message
        self.assertEqual(report["key"], "server.package.outcome")
        self.assertEqual(report["args"]["note"], packages.notice("partial", installed=0, total=2, incomplete=1))
        self.assertEqual(report["args"]["reason"]["args"]["stage"], packages.notice("stage_apply_dpkg"))
        self.assertNotIn("private-value", str(failure.exception))

    def test_locked_empty_candidate_cannot_stand_in_for_an_applied_version(self):
        data = dict(manager="apt", mode="upgrade", names=["sudo:amd64"], apply=True, confirm=True,
                    start=int(time.time()) - 1, end=int(time.time()) + 600)
        change = packages.row("sudo", "amd64", "1", "2", "Debian", True)
        approved = packages.details(data, [change], [], set())
        data["transaction"] = approved["transaction"]
        operation = MagicMock()
        def verify(request, status="ii ", version="1", fresh=False):
            records = {"sudo:amd64": dict(status=status, version=version)}
            plan = approved if fresh else packages.details(data, [], [], set())
            with patch.object(packages, "dpkg_records", return_value=records):
                return packages.apply_apt(request, plan, None, "amd64", None, operation)
        with self.assertRaises(packages.Refused):
            verify(data)
        receipt = data | dict(expected=[dict(id="sudo:amd64", version="2")])
        for params in [dict(), dict(status="iU ", version="2"), dict(fresh=True)]:
            with self.assertRaises(packages.Refused):
                verify(receipt, **params)
        with self.assertRaises(packages.Refused):
            verify(receipt | dict(end=int(time.time()) - 1),version="2")
        repeated = verify(receipt,version="2")
        self.assertEqual(repeated["transaction"], approved["transaction"])
        self.assertFalse(repeated["changes"])
        operation.assert_not_called()

    def test_apt_error_uses_stable_stage_ids_and_never_forwards_native_output(self):
        for stage, key in [("download", "sources"), ("configure", "not_done")]:
            error = packages.safe_failure(stage, "agent:all", "https://secret:private-value@example.invalid")
            reply = packages.refusal(error.message)
            self.assertNotIn("private-value", json.dumps(reply))
            self.assertEqual(reply["presentation"], packages.notice(
                "package_problem", stage=packages.notice("stage_" + stage), package="agent:all",
                detail=packages.notice(key)))

    def test_lock_is_reacquired_and_diagnostics_are_redacted(self):
        apt = MagicMock()
        with patch.object(packages.subprocess, "Popen") as start:
            process = start.return_value.__enter__.return_value
            process.stdout.readline.side_effect = [b"status: agent : error : private-value\n", b""]
            process.wait.return_value = 1
            with self.assertRaises(packages.Refused) as failure:
                packages.dpkg_step(apt, "--configure", ["agent:all"])
            self.assertNotIn("private-value", str(failure.exception))
            self.assertIn("agent", str(failure.exception))
            self.assertEqual(start.call_args.args[0][-2:], ["--configure", "agent"])
            self.assertNotIn("--pending", start.call_args.args[0])
            self.assertIn("--no-triggers", start.call_args.args[0])
            self.assertEqual(start.call_args.kwargs["env"]["DPKG_FRONTEND_LOCKED"], "true")
        apt.pkgsystem_unlock_inner.assert_called_once()
        apt.pkgsystem_lock_inner.assert_called_once()
        with patch.object(packages.tempfile, "TemporaryFile", side_effect=PermissionError("private-value")):
            with self.assertRaises(packages.Refused) as error:
                packages.preflight()
            self.assertEqual(error.exception.message, packages.notice("preflight"))
            for tag in ("en", "ru", "de"):
                source = Path(__file__).resolve().parents[1] / "i18n/locales" / tag / "server.json"
                self.assertIn("SUID/SGID", json.loads(source.read_text(encoding="utf-8"))[error.exception.message["key"]])
            self.assertNotIn("private-value", str(error.exception))


if __name__=="__main__":
    unittest.main()
