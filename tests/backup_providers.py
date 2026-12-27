"""Opt-in restic round trips with ephemeral loopback-only S3 and SFTP servers.

Run in an isolated Python environment with moto[s3], flask, flask-cors and
asyncssh. The executable selected for the Rust test never receives real keys.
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
log=os.open({str(work/'result.log')!r},os.O_WRONLY|os.O_CREAT|os.O_APPEND,0o600)
os.dup2(log,2)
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
        proc=await asyncio.create_subprocess_exec("cargo","test","--offline","--locked","loopback_only_providers","--","--ignored",env=env)
        rc=await proc.wait()
        if rc:
            if (work/"result.log").exists():
                print((work/"result.log").read_text()[-600:])
            raise SystemExit(rc)
        assert any(files.rglob("config"))
        assert access.list_objects_v2(Bucket="arivo-fixture")["KeyCount"]>0
        print("ok  HTTPS S3 and verified-host-key SFTP, reindex from repository, verified restoration")
    finally:
        s3.shutdown()
        server.close()
        await server.wait_closed()


if __name__=="__main__":
    logging.getLogger("werkzeug").setLevel(logging.ERROR)
    os.environ["NO_PROXY"]="localhost,127.0.0.1"
    with tempfile.TemporaryDirectory() as d:
        asyncio.run(run(Path(d)))
