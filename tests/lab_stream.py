"""Exercise one real Docker log source and three simultaneous subscribers."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import re
import subprocess
import time
import uuid
from lab_services import connect, root


def read_burst(stream):
    partial = ""
    expect = 1
    for line in stream:
        if not line.startswith(b"data:"):
            continue
        item = json.loads(line[5:])
        assert not item["gap"] and not item["end"], "gap or unexpected disconnect"
        lines = (partial + item["text"]).split("\n")
        partial = lines.pop()
        for row in lines:
            if "end-burst" in row:
                return expect - 1
            marker = re.search(r"packet:(\d+) ", row)
            if marker:
                seq = int(marker.group(1))
                assert seq == expect, (seq, expect)
                expect += 1
    raise AssertionError("stream closed before end of burst")


def readers(name):
    lines = subprocess.check_output(["ps", "-eo", "args="], text=True)
    return sum(s.startswith("/usr/bin/docker logs ") and s.endswith(" " + name)
               for s in lines.splitlines())


def main():
    panel = connect()
    name = "burst-" + uuid.uuid4().hex[:8]
    script = """echo ready
while [ ! -f /start ]; do /bin/busybox sleep 0.1; done
n=0
while [ "$n" -lt 50 ]; do
 /bin/busybox awk -v base="$n" 'BEGIN{for(i=1;i<=100;i++) printf "packet:%d %0230d\\n",base*100+i,0}'
 n=$((n+1))
 /bin/busybox sleep .075
done
echo end-burst
exec /bin/busybox sleep 300"""
    root("docker", "run", "--rm", "-d", "--init", "--network", "none", "--name", name,
         "arivo-test:local", "/bin/sh", "-ec", script)
    try:
        info = panel.node("services", {"refresh": True})
        assert any(item["name"] == name for item in info["items"])
        with ExitStack() as stack, ThreadPoolExecutor(max_workers=3) as pool:
            clients = [stack.enter_context(panel.stream("logs/docker:" + name)) for _ in range(3)]
            futures = [pool.submit(read_burst, s) for s in clients]
            assert readers(name) == 1
            started = time.monotonic()
            root("docker", "exec", name, "/bin/busybox", "touch", "/start")
            counts = [f.result(timeout=30) for f in futures]
            elapsed = time.monotonic() - started
            assert counts == [5000, 5000, 5000], counts
            print(f"ok  three_viewers_one_source_no_gaps {counts}, {5000/elapsed:.1f} rows/s")
        for _ in range(120):
            if readers(name) == 0:
                print("ok  last_viewer_closed_real_log_process")
                return
            time.sleep(.1)
        raise AssertionError("docker logs survived the last viewer")
    finally:
        root("docker", "stop", "--time", "1", name)


if __name__ == "__main__":
    main()
