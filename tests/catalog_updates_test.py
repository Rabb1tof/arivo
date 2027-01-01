import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import catalog_updates as c


class Catalog(unittest.TestCase):
    def recipe(self, name):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        file = Path(tmp.name) / name / "compose.yaml"
        file.parent.mkdir()
        file.write_bytes((Path("templates") / name / file.name).read_bytes())
        return file

    def test_only_the_same_flavor_is_updated(self):
        self.assertEqual(c.options("v1.1.1", ["1.9.9", "v2.0.0", "v1.3.0", "v1.5.0-rc.1"]),
                         ("v1.3.0", "v2.0.0"))
        self.assertEqual(c.options("17.12-alpine", ["17.13", "17.12.1-alpine", "17.14-alpine"])[0],
                         "17.14-alpine")
        self.assertEqual(c.options("9", ["10"])[0], "9")
        self.assertEqual(c.options("7.2.0-php8.5-apache",
                                   ["7.2.1-php8.6-apache", "7.2.2-php8.5-apache"])[0], "7.2.2-php8.5-apache")

    @patch.object(c, "manifest", return_value=("sha256:" + "1"*64, {"amd64", "arm64"}))
    def test_review_all_and_deduplicate_related_candidates(self, manifest):
        for file in sorted(Path("templates").glob("*/compose.yaml")):
            with patch.object(c, "tags", return_value=[]):
                c.review(self.recipe(file.parent.name), True)
        file = self.recipe("n8n")
        def candidates(repo):
            return {"n8nio/n8n": ["2.99.0", "2.98.1", "3.0.0"],
                    "n8nio/runners": ["2.98.1", "3.0.0"]}.get(repo, [])
        with patch.object(c, "tags", side_effect=candidates):
            edits, report = c.review(file, True)
            self.assertEqual(len(edits), 2)
            self.assertEqual(file.read_text().count("2.98.1@sha256:"), 2)
            self.assertIn("3.0.0 requires a separate review", str(report))
            self.assertIn("manifest amd64, arm64", str(report))
            self.assertFalse(c.review(file, True)[0])

    def test_missing_platform_unauthorized_source_and_mutable_vpn_are_blocked(self):
        with patch.object(c, "manifest", return_value=("sha256:" + "2"*64, {"amd64"})):
            with self.assertRaises(ValueError):
                c.review(self.recipe("wordpress"))
        with self.assertRaises(ValueError):
            c.pieces("attacker.example/postgres:17.1")
        file = self.recipe("wg-easy")
        file.write_text(c.re.sub(r"@sha256:\w+", "", file.read_text()))
        with self.assertRaises(ValueError):
            c.review(file)

    def test_manifest_digest_includes_all_platforms(self):
        raw = json.dumps({"manifests":[{"platform":{"os":"linux","architecture":arch}}
                                       for arch in ("amd64","arm64")]}).encode()
        with patch.object(c, "inspect", return_value=raw):
            digest, arches = c.manifest("redis", "8.0.0")
        self.assertEqual(arches, {"amd64", "arm64"})
        self.assertEqual(digest, "sha256:"+c.hashlib.sha256(raw).hexdigest())


if __name__ == "__main__":
    unittest.main()
