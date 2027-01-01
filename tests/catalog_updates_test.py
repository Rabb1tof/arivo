import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import catalog_updates as c
import templates_docker as fixtures


class Catalog(unittest.TestCase):
    def setUp(self):
        for cached in (c.tags, c.manifest):
            cached.cache_clear()
            self.addCleanup(cached.cache_clear)

    def recipe(self, name):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        file = Path(tmp.name) / name / "compose.yaml"
        file.parent.mkdir()
        file.write_bytes((Path("templates") / name / file.name).read_bytes())
        return file

    @patch.dict(fixtures.os.environ, RUNNER_ENVIRONMENT="github-hosted")
    @patch.object(fixtures, "docker")
    def test_only_a_rate_limited_pinned_fixture_uses_the_same_content_from_cache(self, docker):
        digest = "sha256:" + "a" * 64
        image = "valkey/valkey:9@" + digest
        mirror = "mirror.gcr.io/valkey/valkey@" + digest
        for ref in ["valkey/valkey:9", "other/valkey:9@" + digest, image[:-1]]:
            self.assertEqual(fixtures.fixture_image(ref), ref)
        with patch.dict(fixtures.os.environ, RUNNER_ENVIRONMENT="self-hosted"):
            self.assertEqual(fixtures.fixture_image(image), image)
        docker.assert_not_called()
        self.assertEqual(fixtures.fixture_image(image), image)
        docker.assert_called_once_with("pull", "valkey/valkey@" + digest)
        docker.reset_mock()
        docker.side_effect = [RuntimeError("toomanyrequests"), ""]
        self.assertEqual(fixtures.fixture_image(image), mirror)
        self.assertEqual([call.args for call in docker.call_args_list],
                         [("pull", "valkey/valkey@" + digest), ("pull", mirror)])
        for errors in [[RuntimeError("unauthorized")],
                       [RuntimeError("toomanyrequests"), RuntimeError("digest mismatch")]]:
            docker.reset_mock()
            docker.side_effect = list(errors)
            with self.assertRaisesRegex(RuntimeError, str(errors[-1])):
                fixtures.fixture_image(image)
            self.assertEqual(docker.call_count, len(errors))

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

    def immich_pair(self):
        recipe = self.recipe("immich")
        # Pin the fixture independently of future template updates.
        recipe.write_text("""x-arivo:
  version: "4.0.1"
services:
  app:
    image: ghcr.io/immich-app/immich-server:v4.0.1
  immich-machine-learning:
    image: ghcr.io/immich-app/immich-machine-learning:v4.0.1
""")
        return recipe

    def test_linked_tag_lists_keep_the_latest_shared_version_with_a_bounded_retry(self):
        recipe = self.immich_pair()
        observed = []

        def registry(command, *, timeout, stderr):
            observed.append((command[1], command[-1]))
            if command[1] == "list-tags":
                self.assertGreaterEqual(timeout, 300)
                self.assertLessEqual(timeout, 600)
                self.assertEqual(command[2:4], ["--retry-times", "1"])
                extra = "v4.3.0" if command[-1].endswith("immich-server") else "v4.2.0"
                return json.dumps({"Tags": ["v4.1.0", extra, "v5.0.0"]}).encode()
            self.assertEqual(command[1:3], ["inspect", "--raw"])
            self.assertEqual(command[3:5], ["--retry-times", "2"])
            self.assertEqual(timeout, 100)
            return json.dumps({"manifests": [{"platform": {"os": "linux", "architecture": arch}}
                                              for arch in ("amd64", "arm64")]}).encode()

        with patch.object(c.subprocess, "check_output", side_effect=registry):
            edits, entries = c.review(recipe, True)
        self.assertEqual(len(edits), 2)
        self.assertEqual(recipe.read_text().count(":v4.1.0@sha256:"), 2)
        self.assertIn("v5.0.0 requires a separate review", str(entries))
        self.assertEqual(sum(cmd == "list-tags" for cmd, _ in observed), 2)
        self.assertEqual(sum(cmd == "inspect" for cmd, _ in observed), 2)

    def test_no_newer_primary_still_checks_the_paired_image(self):
        recipe = self.immich_pair()
        original = recipe.read_bytes()
        reads = []

        def registry(command, *, timeout, stderr):
            reads.append((command[1], command[-1].split("/")[-1]))
            if command[1] == "list-tags":
                return b'{"Tags":["v4.0.1","v5.0.0-rc.1","v4.0.0"]}'
            arches = ["amd64", "arm64"] if "immich-server" in command[-1] else ["amd64"]
            return json.dumps({"manifests": [{"platform": {"os": "linux", "architecture": arch}}
                                              for arch in arches]}).encode()

        with patch.object(c.subprocess, "check_output", side_effect=registry):
            with self.assertRaisesRegex(ValueError, "immich-machine-learning: incompatible"):
                c.review(recipe, True)
        self.assertEqual(reads, [("list-tags", "immich-server"), ("inspect", "immich-server:v4.0.1"),
                                 ("inspect", "immich-machine-learning:v4.0.1")])
        self.assertEqual(recipe.read_bytes(), original)

    def test_changed_digest_of_a_paired_image_without_a_new_release(self):
        recipe = self.immich_pair()
        old, new = ("sha256:" + digit * 64 for digit in ("1", "2"))
        original = recipe.read_text().replace(":v4.0.1", ":v4.0.1@" + old)
        recipe.write_text(original)
        arches = {"amd64", "arm64"}
        with (patch.object(c, "inspect", return_value=b'{"Tags":["v4.0.1"]}') as lists,
              patch.object(c, "manifest", side_effect=[(old, arches), (new, arches)]) as manifest):
            edits, _ = c.review(recipe, True)
        self.assertEqual(lists.call_count, 1)
        self.assertEqual(lists.call_args.args[-1], "docker://ghcr.io/immich-app/immich-server")
        self.assertEqual(manifest.call_count, 2)
        ref = "ghcr.io/immich-app/immich-machine-learning:v4.0.1@"
        self.assertEqual(edits, {ref + old: ref + new})
        self.assertEqual(recipe.read_text(), original.replace(ref + old, ref + new))

    def test_other_lists_keep_the_original_deadline(self):
        with patch.object(c.subprocess, "check_output", return_value=b'{"Tags":["8.0.0"]}') as execute:
            self.assertEqual(c.tags("redis"), {"8.0.0"})
        execute.assert_called_once_with(["skopeo", "list-tags", "docker://docker.io/library/redis"],
                                        timeout=100, stderr=subprocess.PIPE)

    def test_major_only_requires_both_tag_lists(self):
        recipe = self.immich_pair()
        manifests = ("sha256:" + "1"*64, {"amd64", "arm64"})
        with patch.object(c, "manifest", return_value=manifests), patch.object(c, "tags") as tags:
            tags.side_effect = lambda repo: ["v5.1.0", "v5.0.0"] if repo.endswith("-server") else ["v5.0.0"]
            edits, entries = c.review(recipe, True)
        self.assertFalse(edits)
        self.assertIn("v5.0.0 requires a separate review", str(entries))
        self.assertNotIn("v5.1.0", str(entries))

    def test_tag_timeout_is_fatal_and_does_not_change_the_recipe(self):
        recipe = self.immich_pair()
        original = recipe.read_bytes()
        stderr = io.StringIO()
        timeout = subprocess.TimeoutExpired(["skopeo"], 600, stderr=b"private diagnostics")
        replies = [b'{"Tags":["v4.1.0"]}', timeout]
        with patch.object(c.subprocess, "check_output", side_effect=replies), contextlib.redirect_stderr(stderr):
            with self.assertRaises(subprocess.TimeoutExpired):
                c.review(recipe, True)
        self.assertEqual(recipe.read_bytes(), original)
        self.assertIn("list-tags", stderr.getvalue())
        self.assertIn("ghcr.io/immich-app/immich-machine-learning", stderr.getvalue())
        self.assertNotIn("private diagnostics", stderr.getvalue())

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

    def test_single_architecture_lookup_bounds_transient_retries_and_keeps_raw_digest(self):
        raw = b'{"schemaVersion":2}'
        platform = b'{"Os":"linux","Architecture":"arm64"}'
        with patch.object(c.subprocess, "check_output", side_effect=[raw, platform]) as run:
            digest, arches = c.manifest("redis", "8.0.0")
        self.assertEqual(arches, {"arm64"})
        self.assertEqual(digest, "sha256:" + c.hashlib.sha256(raw).hexdigest())
        self.assertEqual(run.call_count, 2)
        for flag, invocation in zip(("--raw", "--no-tags"), run.call_args_list):
            self.assertEqual(invocation.args[0], ["skopeo", "inspect", flag, "--retry-times", "2",
                                                  "docker://docker.io/library/redis:8.0.0"])
            self.assertEqual(invocation.kwargs["timeout"], 100)

    def test_failed_manifest_still_rejects_the_candidate(self):
        recipe = self.immich_pair()
        original = recipe.read_bytes()
        failure = subprocess.CalledProcessError(1, ["skopeo"], stderr=b"private diagnostics")
        stderr = io.StringIO()
        with (patch.object(c, "tags", return_value={"v4.1.0"}),
              patch.object(c.subprocess, "check_output", side_effect=failure) as run,
              contextlib.redirect_stderr(stderr)):
            with self.assertRaises(subprocess.CalledProcessError):
                c.review(recipe, True)
        self.assertEqual(run.call_count, 1)
        self.assertEqual(recipe.read_bytes(), original)
        self.assertIn("inspect", stderr.getvalue())
        self.assertNotIn("private diagnostics", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
