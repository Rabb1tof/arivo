"""Deterministic release decisions from stored module matches and fake metadata."""
from datetime import date
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import audit_proxies as audit


REVIEW = json.loads(Path(__file__).with_name("proxy_review.json").read_text())
CADDY = REVIEW["candidate"]
TODAY = date(2026, 12, 27)


def report(*ids):
    messages = [{"config": {"scan_mode": "binary", "scan_level": "module"}}]
    messages.extend({"finding": {"osv": value}} for value in ids)
    return "\n".join(map(json.dumps, messages))


def evaluate(**overrides):
    options = dict(name="caddy", version="2.11.9", arch="x86_64", digest=CADDY["archives"]["x86_64"],
                   ids=CADDY["advisories"], candidate=True, policy=REVIEW, today=TODAY)
    return audit.evaluate(**(options | overrides))


class Review(unittest.TestCase):
    def test_scanner_contract_and_deduplication(self):
        self.assertEqual(len(set(CADDY["advisories"])), 18)
        self.assertEqual(audit.findings(report("GO-2026-7051", "GO-2026-7051")), ["GO-2026-7051"])
        for bad in ["", report().replace("binary", "source"), report().replace("module", "symbol")]:
            with self.assertRaises(RuntimeError):
                audit.findings(bad)

    def test_review_is_pinned_to_the_two_archives_and_expires_at_utc_midnight(self):
        for arch, digest in CADDY["archives"].items():
            result = evaluate(arch=arch, digest=digest)
            self.assertEqual(result["state"], "reviewed")
            self.assertEqual(result["arch"], arch)
        for changes in (dict(arch="aarch64"), dict(name="traefik"), dict(digest="0" * 64),
                        dict(version="2.12.0"), dict(today=date(2027, 1, 27)),
                        dict(ids=["GO-2026-9999"]), dict(candidate=False)):
            with self.subTest(changes=changes):
                self.assertEqual(evaluate(**changes)["state"], "blocked")
        self.assertEqual(evaluate(ids=[], candidate=False)["state"], "clear")
        self.assertFalse(audit.prerelease("0.17.0", "refs/tags/v0.17.0"))
        self.assertFalse(audit.prerelease("0.17.0-rc.1", "refs/tags/v0.17.0"))
        self.assertTrue(audit.prerelease("0.17.0-rc.1", "refs/tags/v0.17.0-rc.1"))

    def test_version_architecture_and_archive_are_checked_against_the_real_pins(self):
        # No proxy binary is executed. Only the inventory text is simulated.
        packages = [
            ("caddy", "2.11.9", "github.com/caddyserver/caddy/v2"),
            ("traefik", "3.8.3", "github.com/traefik/traefik/v3"),
        ]
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            for name, version, module in packages:
                (folder / f"{name}.tar.gz").write_bytes(b"not the approved archive")
                for arch, goarch in audit.ARCHES.items():
                    inventory = f"\tmod\t{module}\tv{version}\tsynthetic\n\tbuild\tGOARCH={goarch}\n"
                    with self.assertRaisesRegex(RuntimeError, "archive is not pinned"):
                        audit.check_package(folder, name, inventory, arch)
                    with self.assertRaisesRegex(RuntimeError, "architecture"):
                        audit.check_package(folder, name, inventory.replace(goarch, "other"), arch)

    def test_both_release_archives_and_metadata_are_required(self):
        def release(version):
            return {"tag_name": "v" + version, "assets": [
                {"name": f"caddy_{version}_linux_{arch}.tar.gz", "digest": "sha256:" + digest,
                 "state": "uploaded"}
                for arch, digest in zip(["amd64", "arm64"], CADDY["archives"].values())
            ]}
        check = lambda doc: audit.upstream("caddy", "2.11.9", CADDY["archives"], doc)
        self.assertEqual(check(release("2.11.9"))["state"], "current")
        self.assertEqual(check(release("2.12.0"))["state"], "newer")
        missing = release("2.12.0")
        missing["assets"].pop()
        self.assertEqual(check(missing)["state"], "manual")
        self.assertEqual(check(None)["state"], "manual")
        invalid = release("2.11.9")
        invalid["assets"][0]["digest"] = "sha256:" + "0" * 64
        self.assertEqual(check(invalid)["state"], "mismatch")
        with patch("audit_proxies.urlopen", side_effect=TimeoutError()):
            self.assertIsNone(audit.latest("caddy"))

    def test_blocked_run_keeps_both_rows_and_writes_a_summary(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            rows = [evaluate(ids=["GO-2026-9999"]), evaluate(name="traefik", ids=[])]
            for row in rows:
                row["upstream"] = {"state": "manual"}
            with patch.dict("os.environ", {"GITHUB_STEP_SUMMARY": str(folder / "run.md")}), \
                    patch("sys.stdout", new=io.StringIO()):
                with self.assertRaises(RuntimeError):
                    audit.publish_report(folder, rows, REVIEW, TODAY)
            self.assertEqual(len(json.loads((folder / "proxy-review.json").read_text())["packages"]), 2)
            text = (folder / "run.md").read_text()
            for item in ["GO-2026-9999", "traefik", "2027-01-27", "x86_64", "вручную", REVIEW["owner"]]:
                self.assertIn(item, text)


if __name__ == "__main__":
    unittest.main()
