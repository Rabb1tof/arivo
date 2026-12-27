"""Bind every CI job to one tree. This process receives no GitHub credentials."""

import json
import os
from pathlib import Path
import re
import subprocess


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def verify(event, ref, sha, repository, payload, pull, checkout, parents):
    """Check the actual Git parents as well as the current PR and event."""
    catalog = (payload.get("inputs") or {}).get("catalog_pr", "")
    internal = event == "workflow_dispatch" and bool(catalog)
    bot_ref = re.fullmatch(r"refs/heads/(bot/arivo-catalog-[0-9a-f]{16})", ref)
    require(re.fullmatch(r"[a-f0-9]{40}", sha), "Invalid event revision")
    if event != "pull_request" and not internal:
        require(not bot_ref, "Run catalog CI with the original pull request number")
        require(checkout == sha, "Checkout differs from the event")
        return {"sha": checkout}
    require(pull and pull["state"] == "open", "Pull request is closed or unavailable")
    require(pull["base"]["repo"]["full_name"] == repository, "Wrong base repository")
    require(pull["mergeable"] is True, "Pull request has no clean merge")
    require(pull["merge_commit_sha"] == checkout, "Merge result changed. Refresh the pull request")
    require(re.fullmatch(r"[a-f0-9]{40}", checkout), "Invalid merge revision")
    base, head = pull["base"]["sha"], pull["head"]["sha"]
    require(parents == [base, head], "Merge has stale or unexpected parents")
    number = str(pull["number"])
    if internal:
        require(not payload["repository"]["fork"], "Catalog runs require the original repository")
        require(number == catalog and bot_ref, "Wrong catalog request or branch")
        require(pull["head"]["repo"]["full_name"] == repository, "Catalog source must be local")
        require(pull["head"]["ref"] == bot_ref[1] and sha == head, "Catalog branch changed")
        require(pull["base"]["ref"] == payload["repository"]["default_branch"], "Wrong catalog base")
    else:
        require(ref == f"refs/pull/{number}/merge" and checkout == sha, "Expected the PR merge commit")
        request = payload.get("pull_request")
        if request:
            require(request["head"]["sha"] == head and request["base"]["sha"] == base,
                    "Pull request changed since the event")
    return {"sha": checkout, "pull": number, "base": base, "head": head}


def main():
    env = os.environ
    source = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_text())
    path = Path(env["RUNNER_TEMP"]) / "arivo-pull.json"
    current = json.loads(path.read_text()) if path.exists() else None
    rev = subprocess.check_output(
        ["git", "show", "-s", "--format=%H %P", "HEAD"], text=True
    ).split()
    identity = verify(env["GITHUB_EVENT_NAME"], env["GITHUB_REF"], env["GITHUB_SHA"],
                      env["GITHUB_REPOSITORY"], source, current, rev[0], rev[1:])
    with Path(env["GITHUB_OUTPUT"]).open("a") as out:
        for key, value in identity.items():
            print(f"{key}={value}", file=out)
    with Path(env["GITHUB_STEP_SUMMARY"]).open("a") as summary:
        print("Проверяемая ревизия", identity["sha"], file=summary)
        if "pull" in identity:
            print("\nРодители результата слияния", identity["base"], "и", identity["head"], file=summary)


if __name__ == "__main__":
    main()
