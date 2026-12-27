"""Offline checks for the PR revision gate. No checkout or API needed."""

from copy import deepcopy
import unittest

from ci_revision import verify


BASE, HEAD, MERGE = "b" * 40, "c" * 40, "d" * 40
REPO = "example/arivo"
BOT = "bot/arivo-catalog-0123456789abcdef"


def request(fork=False, catalog=False):
    live = {
        "number": 42, "state": "open", "mergeable": True, "merge_commit_sha": MERGE,
        "base": {"sha": BASE, "ref": "main", "repo": {"full_name": REPO}},
        "head": {"sha": HEAD, "ref": BOT if catalog else "changes",
                 "repo": {"full_name": "fork/arivo" if fork else REPO}},
    }
    source = {"repository": {"default_branch": "main", "fork": False}}
    if catalog:
        source["inputs"] = {"catalog_pr": "42"}
    else:
        source["pull_request"] = deepcopy(live)
    return dict(event="workflow_dispatch" if catalog else "pull_request",
                ref=f"refs/heads/{BOT}" if catalog else "refs/pull/42/merge",
                sha=HEAD if catalog else MERGE, repository=REPO, payload=source,
                pull=live, checkout=MERGE, parents=[BASE, HEAD])


class Revision(unittest.TestCase):
    def test_internal_fork_and_catalog_check_the_merge(self):
        for case in (request(), request(fork=True), request(fork=True) | {"payload": {}},
                     request(catalog=True)):
            self.assertEqual(verify(**case), {"sha": MERGE, "pull": "42", "base": BASE, "head": HEAD})

    def test_conflict_stale_parents_and_head_instead_of_merge(self):
        for catalog in (False, True):
            case = request(catalog=catalog)
            for changed in (
                {"parents": [HEAD, BASE]}, {"parents": [HEAD]}, {"checkout": HEAD},
                {"pull": case["pull"] | {"mergeable": None}},
                {"pull": case["pull"] | {"state": "closed"}},
                {"pull": case["pull"] | {"merge_commit_sha": BASE}},
            ):
                with self.subTest(catalog=catalog, changed=changed), self.assertRaises(ValueError):
                    verify(**(case | changed))
        case = request()
        case["payload"]["pull_request"]["head"]["sha"] = BASE
        with self.assertRaises(ValueError):
            verify(**case)

    def test_catalog_dispatch_requires_the_proposed_branch_and_base(self):
        wrong = request(catalog=True)
        wrong["pull"]["base"]["ref"] = "elsewhere"
        for case in (
            wrong, request(catalog=True, fork=True),
            request(catalog=True) | {"ref": "refs/heads/main"},
            request(catalog=True) | {"sha": BASE},
            request(catalog=True) | {"payload": {"inputs": {}}},
        ):
            with self.assertRaises(ValueError):
                verify(**case)

    def test_push_is_pinned_to_the_event(self):
        case = dict(event="push", ref="refs/heads/integration/roadmap", sha=HEAD,
                    repository=REPO, payload={}, pull=None, checkout=HEAD, parents=[BASE])
        self.assertEqual(verify(**case), {"sha": HEAD})
        with self.assertRaises(ValueError):
            verify(**(case | {"checkout": BASE}))


if __name__ == "__main__":
    unittest.main()
