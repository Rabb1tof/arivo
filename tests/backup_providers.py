"""Required restic round trips with ephemeral loopback-only S3 and SFTP servers.

Use tests/check_backup_providers.sh in CI. The Rust test must never receive
real provider or SSH credentials.
"""
import asyncio
import logging
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading

import asyncssh
import boto3
from moto.server import create_backend_app
from werkzeug.serving import make_server


def wrapper(work, restic, s3, ssh):
    # The production client uses system trust and root-owned SSH paths.
    # Substitute only local fixture addresses, test keys and the temporary CA.
    launch = work / "restic-fixture"
    launch.write_text(f"""#!/usr/bin/python3
import os,sys
args=sys.argv[1:]
dest=os.environ["RESTIC_REPOSITORY"]
if dest.startswith("s3:https://127.0.0.1:{s3}/"):
    os.environ["SSL_CERT_FILE"]={str(work / 'ca.pem')!r}
elif dest.startswith("sftp:archive@backup.invalid:"):
    os.environ["RESTIC_REPOSITORY"]=dest.replace("backup.invalid","127.0.0.1")
    index=next(i for i,v in enumerate(args) if v.startswith("sftp.args="))
    args[index]=args[index].replace("/etc/arivo/backup_ed25519",{str(work / 'client')!r}).replace("/etc/arivo/backup_known_hosts",{str(work / 'known')!r})+" -p {ssh}"
else:
    raise SystemExit("fixture only")
os.execv({restic!r},["restic",*args])
""",encoding="utf-8")
    launch.chmod(0o700)
    return launch


async def run(work):
    restic = shutil.which(os.environ.get("RESTIC_BINARY","restic"))
    if not restic:
        raise SystemExit("Specify RESTIC_BINARY or put restic on PATH")
    key = asyncssh.generate_private_key("ssh-ed25519")
    client = asyncssh.generate_private_key("ssh-ed25519")
    client.write_private_key(work/"client")
    (work/"client").chmod(0o600)
    (work/"authorized").write_bytes(client.export_public_key())
    files = work/"sftp"
    files.mkdir()
    (files/"arivo").mkdir()
    server = await asyncssh.listen("127.0.0.1",0,server_host_keys=[key],
                                    authorized_client_keys=str(work/"authorized"),
                                    sftp_factory=lambda chan:asyncssh.SFTPServer(chan,chroot=str(files)))
    port = server.get_port()
    (work/"known").write_text(f"[127.0.0.1]:{port} "+key.export_public_key().decode())
    subprocess.run(["openssl","req","-x509","-newkey","rsa:2048","-nodes","-days","1",
                    "-subj","/CN=127.0.0.1","-addext","subjectAltName=IP:127.0.0.1",
                    "-keyout",work/"test-key","-out",work/"ca.pem"],check=True,capture_output=True)
    s3 = make_server("127.0.0.1",0,create_backend_app("s3"),threaded=True,
                     ssl_context=(str(work/"ca.pem"),str(work/"test-key")))
    threading.Thread(target=s3.serve_forever,daemon=True).start()
    try:
        access=boto3.client("s3",endpoint_url=f"https://127.0.0.1:{s3.server_port}",verify=str(work/"ca.pem"),
                            aws_access_key_id="testing",aws_secret_access_key="testing",region_name="us-east-1")
        access.create_bucket(Bucket="arivo-fixture")
        program = wrapper(work,restic,s3.server_port,port)
        env=os.environ.copy()
        env.update(ARIVO_TEST_RESTIC=str(program),ARIVO_TEST_S3_PORT=str(s3.server_port))
        proc=await asyncio.create_subprocess_exec(
            "cargo", "test", "--offline", "--locked", "backups::store::tests::loopback_only_providers",
            "--", "--ignored", "--exact", env=env)
        rc=await proc.wait()
        if rc:
            raise SystemExit(rc)
        if not any(files.rglob("config")) or not access.list_objects_v2(Bucket="arivo-fixture")["KeyCount"]:
            raise SystemExit("Both local repositories must contain a real restic backup")
        print("ok  HTTPS S3 and verified-host-key SFTP, reindex from repository, verified restoration")
    finally:
        s3.shutdown()
        s3.server_close()
        server.close()
        await server.wait_closed()


if __name__=="__main__":
    logging.getLogger("werkzeug").setLevel(logging.ERROR)
    for name in list(os.environ):
        if name.startswith(("AWS_", "RESTIC_", "BOTO_")) and name != "RESTIC_BINARY":
            del os.environ[name]
    os.environ.pop("SSH_AUTH_SOCK", None)
    os.environ.update(NO_PROXY="localhost,127.0.0.1", no_proxy="localhost,127.0.0.1",
                      AWS_CONFIG_FILE=os.devnull, AWS_SHARED_CREDENTIALS_FILE=os.devnull,
                      AWS_EC2_METADATA_DISABLED="true", AWS_IGNORE_CONFIGURED_ENDPOINT_URLS="true")
    with tempfile.TemporaryDirectory() as d:
        asyncio.run(run(Path(d)))
