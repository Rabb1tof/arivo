"""A loopback-only read-only Git endpoint on the disposable installer runner."""
import asyncio
import os
from pathlib import Path
import shlex
import subprocess
import tempfile

import asyncssh
from lab_services import connect, mutate


async def serve(check, work):
    repo = work / "repo"
    repo.mkdir()
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repo, stderr=subprocess.DEVNULL).decode().strip()
    git("init", "-b", "main")
    git("-c", "user.name=Arivo", "-c", "user.email=qa@example.invalid", "commit", "--allow-empty", "-m", "origin")
    head = git("rev-parse", "HEAD")
    authorized = set()
    commands = []
    class Server(asyncssh.SSHServer):
        def public_key_auth_supported(self):
            return True

        def validate_public_key(self, username, key):
            return username == "git" and key in authorized
    async def refs(process):
        args = shlex.split(process.command or "")
        if args != ["git-upload-pack", "/team/shop.git"]:
            process.exit(1)
            return
        commands.append(args)
        # A refs check needs only the public advertisement, never a push.
        listing = subprocess.check_output(["git", "upload-pack", "--advertise-refs", str(repo)])
        process.stdout.write(listing)
        await asyncio.wait_for(process.stdin.readexactly(4), timeout=12)
        process.exit(0)

    host = asyncssh.generate_private_key("ssh-ed25519")
    listener = await asyncssh.listen("127.0.0.1", 0, server_factory=Server,
        server_host_keys=[host], process_factory=refs, encoding=None)
    try:
        # Ubuntu 24.04's AsyncSSH wraps asyncio.Server without get_port().
        port = listener.sockets[0].getsockname()[1]
        repo_url = f"ssh://git@127.0.0.1:{port}/team/shop.git"
        await asyncio.to_thread(check, repo_url, host.export_public_key().decode().strip(), authorized, head)
        assert commands == [["git-upload-pack", "/team/shop.git"]]*3
    finally:
        listener.close()
        await listener.wait_closed()


def validate(panel, repo, host_key, authorized, head):
    call = lambda action, **kw: mutate(panel, "source-access", action=action, **kw)
    result = call("save", kind="git", provider="gitea", target=repo, scope="project",
                  project="keytest", generate=True, defer_host=True)
    identity = result["id"]
    try:
        assert result["needs_host_key"] and "PRIVATE" not in str(result)
        public = result["public_key"]
        params = dict(project="keytest", repo=repo, git_access=identity)
        call("refs", expected=400, **params)
        call("confirm-host", id=identity, public_key=public, known_host=host_key)
        call("refs", expected=400, **params)
        authorized.add(asyncssh.import_public_key(public))
        answer = call("refs", **params)
        assert any(row["sha"] == head and row["value"] == "main" for row in answer["items"])
        assert call("refs",verify_ref="main",**params)["commit"]==head
        call("refs",verify_ref="absent",expected=400,**params)
        call("refs", expected=400, **(params | {"project":"wrong"}))
        call("refs", expected=400, **(params | {"repo":repo.replace("shop.git","other.git")}))
        print("ok  read-only Git over SSH using the key created by the actual broker, pinned host and public grant")
    finally:
        call("revoke", id=identity)
    call("refs", expected=400, **params)


if __name__ == "__main__":
    assert os.environ.get("GITHUB_ACTIONS")=="true" and os.environ.get("RUNNER_ENVIRONMENT")=="github-hosted"
    panel=connect()
    with tempfile.TemporaryDirectory(prefix="arivo-ssh-repo-") as home:
        asyncio.run(serve(lambda *args: validate(panel, *args),Path(home)))
