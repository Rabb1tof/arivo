"""Resolver guardrails only, never ask the host to perform a transaction."""
import importlib.util
import os
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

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

    def test_backport_is_compared_to_its_distribution_fix_not_upstream(self):
        from types import SimpleNamespace
        try:
            import apt_pkg
        except ModuleNotFoundError:
            self.skipTest("requires Debian version comparison")
        apt_pkg.init_system()
        origin=SimpleNamespace(archive="stable-security",site="deb.debian.org",trusted=True,origin="Debian")
        def version(n):
            return SimpleNamespace(origins=[origin],version=n,source_name="sample",source_version=n)
        package=SimpleNamespace(shortname="sample-bin",is_installed=True,
            installed=version("1:1.0-1+deb12u7"),candidate=version("1:1.0-1+deb12u9"))
        fixes=[dict(name="sample",source=True,vendor="Debian",fixed="1:1.0-1+deb12u6",code="DSA-1"),
               dict(name="sample",source=True,vendor="Debian",fixed="1:1.0-1+deb12u8",code="DSA-2")]
        results=packages.distro_fixes([package],fixes,apt_pkg.version_compare,set())
        self.assertEqual([x["status"] for x in results],["resolved","vendor"])
        origin.trusted=False
        uncertain=packages.distro_fixes([package],fixes,apt_pkg.version_compare,set())
        self.assertEqual([x["status"] for x in uncertain],["review","review"])

    def test_signed_mirror_list_can_have_an_empty_site(self):
        from types import SimpleNamespace
        version=SimpleNamespace(uri="mirror+file:/etc/apt/apt-mirrors.txt/pool/universe/t/tree.deb")
        archive=SimpleNamespace(trusted=True,site="",origin="Ubuntu")
        self.assertTrue(packages.trusted_origin(archive,version,set()))
        self.assertFalse(packages.trusted_origin(archive,version,{""}))
        self.assertFalse(packages.trusted_origin(archive,SimpleNamespace(uri="file:/tmp/local.deb"),set()))
        archive.trusted=False
        self.assertFalse(packages.trusted_origin(archive,version,set()))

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
        self.assertFalse(packages.authorize(req,self.plan()))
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


if __name__=="__main__":
    unittest.main()
