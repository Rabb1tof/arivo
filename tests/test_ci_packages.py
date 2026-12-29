"""Only fake packages in a private PATH without sudo or a real apt-get."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("ci_packages.sh").resolve()


class LabTools(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.bundle = self.work / "lab-tools"
        self.env = dict(PATH=temp.name, RUNNER_TEMP=temp.name, TMPDIR=temp.name,
                        GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                        GITHUB_OUTPUT=str(self.work / "outputs"), REVISION="abc123")
        for cmd in "mkdir mktemp timeout sha256sum cmp cp cat cut install find".split():
            (self.work / cmd).symlink_to(shutil.which(cmd))
        self.fake("id", "echo 1000")
        self.fake("git", 'echo "$REVISION"')
        self.fake("dpkg", "echo amd64")
        self.fake("dpkg-query", "echo installed")
        self.fake("apt-get", """
echo "$*" >> "$RUNNER_TEMP/calls"
if [ "$1" = download ] && [ -n "${STALE:-}" ]; then exit 1; fi
case " $* " in
  *" download "*) echo data > restic_1.deb; echo test > busybox-static_1.deb ;;
esac
""")
        self.fake("dpkg-deb", """mkdir busy
echo '#!/bin/sh' > busy/busybox
echo 'exit 0' >> busy/busybox""")

    def fake(self, name, script):
        path = self.work / name
        path.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
        path.chmod(0o700)

    def invoke(self, suite, success=True):
        result = subprocess.run(["/bin/bash", SCRIPT, suite], env=self.env, cwd=self.work,
                                text=True, capture_output=True, timeout=10)
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)

    def prepare(self):
        self.invoke("prepare")
        self.env["LAB_MANIFEST"] = (self.work / "outputs").read_text().strip().removeprefix("manifest=")

    def test_single_download_then_offline_consumers_reject_corruption(self):
        self.prepare()
        for suite in ("lifecycle", "proxy-none", "proxy-caddy", "proxy-traefik"):
            self.invoke(suite)
        self.assertEqual((self.work / "calls").read_text().splitlines(), ["download busybox-static restic"])
        self.env["REVISION"] = "different"
        self.invoke("lifecycle", False)
        self.env["REVISION"] = "abc123"
        for name in ("restic.deb", "busybox", "SHA256SUMS"):
            path = self.bundle / name
            original = path.read_bytes()
            path.write_bytes(b"damaged")
            self.invoke("lifecycle", False)
            path.write_bytes(original)

    def test_stale_indexes_retry_uses_the_signed_ubuntu_source(self):
        self.env["STALE"] = "1"
        self.prepare()
        self.invoke("lifecycle")
        calls = (self.work / "calls").read_text()
        self.assertEqual(calls.count("download busybox-static restic"), 2)
        self.assertIn("update -qq", calls)
        self.assertIn("signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg",
                      next(self.work.glob("*/ubuntu.list")).read_text())

    def test_host_guard_blocks_preparation(self):
        del self.env["GITHUB_ACTIONS"]
        self.invoke("prepare", False)
        self.assertFalse(self.bundle.exists())

    def test_restic_install_uses_local_file_and_never_retries_with_apt(self):
        self.prepare()
        # Stop just before a real install. No host files, sudo or network.
        self.fake("sudo", """
echo "$*" >> "$RUNNER_TEMP/installs"
case "$*" in *"update -qq") exit 0 ;; esac
exit 1
""")
        for suite in ("apps", "data", "core"):
            with self.subTest(suite=suite):
                log = self.work / "installs"
                log.write_text("")
                self.invoke(suite, False)
                commands = log.read_text().splitlines()
                self.assertEqual(commands[-1], f"dpkg --install {self.bundle}/restic.deb")
                self.assertEqual(len(commands), 2 if suite == "core" else 1)
                if suite == "core":
                    self.assertIn("update -qq", commands[0])


if __name__ == "__main__":
    unittest.main()
