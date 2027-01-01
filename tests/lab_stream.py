"""Exercise one real Docker log source and three simultaneous subscribers."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import re
import subprocess
import time
import uuid
from lab_services import connect, root


def read_burst(stream, deadline):
    partial = ""
    expect = 1
    for line in stream:
        if time.monotonic() >= deadline:
            raise TimeoutError("Docker log burst did not finish")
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
    container = root("docker", "run", "--rm", "-d", "--init", "--network", "none", "--name", name,
                     "arivo-test:local", "/bin/sh", "-ec", script)
    try:
        info = panel.node("services", {"refresh": True})
        item = next(item for item in info["items"] if item["name"] == name)
        assert re.fullmatch(r"[a-f0-9]{64}", container) and item["docker"]["id"] == container
        with ExitStack() as stack:
            clients = [stack.enter_context(panel.stream("logs/docker:" + name)) for _ in range(3)]
            # The API resolves the service name to one immutable ID. Check it
            # before starting workers that wait for the producer to be released.
            assert readers(container) == 1 and readers(name) == 0
            started = time.monotonic()
            with ThreadPoolExecutor(max_workers=3) as pool:
                futures = [pool.submit(read_burst, s, started + 30) for s in clients]
                root("docker", "exec", container, "/bin/busybox", "touch", "/start")
                counts = [f.result(timeout=30) for f in futures]
            elapsed = time.monotonic() - started
            assert counts == [5000, 5000, 5000], counts
            print(f"ok  three_viewers_one_source_no_gaps {counts}, {5000/elapsed:.1f} rows/s")
        for _ in range(120):
            if readers(container) == 0 and readers(name) == 0:
                print("ok  last_viewer_closed_real_log_process")
                return
            time.sleep(.1)
        raise AssertionError("docker logs survived the last viewer")
    finally:
        root("docker", "stop", "--time", "1", container)


if __name__ == "__main__":
    main()
