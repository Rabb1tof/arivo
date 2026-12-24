"""Start a private throwaway service for the browser test. The first line is IPC."""
import json
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib import request, error

binary = Path(sys.argv[1]).resolve()
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    hub_port = sock.getsockname()[1]
with tempfile.TemporaryDirectory(prefix="arivo-ui-") as home:
    args = [str(binary), "--home", home]
    code = subprocess.check_output(args + ["setup-code"], text=True).strip()
    listen = "127.0.0.1:" + str(port)
    server = subprocess.Popen(args + ["serve", "--listen", listen], stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL)
    try:
        for i in range(60):
            try:
                request.urlopen("http://" + listen + "/healthz", timeout=1).close()
                break
            except error.URLError:
                time.sleep(.1)
        if sys.stdout.isatty():
            raise SystemExit("Use the browser test runner")
        print(json.dumps({"url": "http://" + listen, "code": code, "agent": f"127.0.0.1:{hub_port}"}), flush=True)
        if sys.stdin.readline().strip() == "reset":
            fresh = subprocess.check_output(args+["setup-code","--recover"], text=True).strip()
            print(json.dumps({"code":fresh}),flush=True)
            sys.stdin.readline()
    finally:
        server.terminate()
        server.wait(timeout=10)
