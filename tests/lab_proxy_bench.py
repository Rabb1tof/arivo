"""Matched local workloads on a single disposable guest, no external traffic."""

import json
import math
import os
import ssl
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from http.client import HTTPException
from pathlib import Path

from lab_proxy_wire import SITE, LocalHTTPS, read_exact

WORKERS = 4
RATE = 20  # per connection and second
PAYLOAD = b"x" * 8192


@contextmanager
def measure_switch(gateway, target, outcome):
    """Sample at ~5 Hz, then probe more often while the listener changes."""
    stopped = threading.Event()
    observations = []
    rejected_certificates = []

    def observe():
        while not stopped.is_set():
            try:
                body = gateway.request(SITE, "/load")[1]
                success = body == PAYLOAD
            except ssl.SSLCertVerificationError as error:
                # A closed listener is expected. An untrusted or mismatched
                # certificate during startup must not count as ordinary downtime.
                rejected_certificates.append(error.verify_message)
                success = False
            except (OSError, HTTPException, AssertionError):
                success = False
            observations.append((time.monotonic(), success))
            stopped.wait(0.2 if success else 0.02)

    with closing(LocalHTTPS(SITE, context=gateway.tls)) as previous:
        previous.request("GET", "/load")
        assert previous.getresponse().read() == PAYLOAD
        sock = previous.sock
        assert sock is not None
        observations.append((time.monotonic(), True))
        thread = threading.Thread(target=observe, daemon=True)
        thread.start()
        try:
            yield
        finally:
            stopped.set()
            thread.join(10)
            assert not thread.is_alive()
        assert not rejected_certificates, (target, outcome, rejected_certificates[:3])
        gateway.request(SITE, "/load")
        observations.append((time.monotonic(), True))
        try:
            previous.request("GET", "/load")
            kept = previous.getresponse().read() == PAYLOAD and previous.sock is sock
        except (OSError, HTTPException):
            kept = False
    gaps = []
    last_good = observations[0][0]
    for when, ok in observations[1:]:
        if ok:
            gaps.append(when - last_good)
            last_good = when
    print("proxy_switch " + json.dumps({
        "target": target, "outcome": outcome, "requests": len(observations),
        "errors": sum(not ok for _, ok in observations),
        "max_gap_between_successes_ms": round(max(gaps) * 1000, 2),
        "old_https_socket_retained": kept,
    }))


def sample(pid):
    proc = Path("/proc") / str(pid)
    stats = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    ticks = int(stats[11]) + int(stats[12])
    rss = int((proc / "status").read_text().split("VmRSS:")[1].split()[0])
    path = next(row[3:] for row in (proc / "cgroup").read_text().splitlines() if row.startswith("0::"))
    assert path.startswith("/system.slice/arivo-") and path.endswith(".service"), path
    group = Path("/sys/fs/cgroup") / path.lstrip("/")
    cpu = dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())
    return {
        "started": int(stats[19]), "cpu": ticks / os.sysconf("SC_CLK_TCK"), "rss": rss,
        "group_cpu": int(cpu["usage_usec"]) / 1e6,
        "group_mem": int((group / "memory.current").read_text()) // 1024,
    }


def measure(pids, running):
    start = time.perf_counter()
    rows = []
    while True:
        rows.append({name: sample(pid) for name, pid in pids.items()})
        if not running():
            break
        time.sleep(0.2)
    elapsed = time.perf_counter() - start
    result = {"seconds": round(elapsed, 3)}
    for name in pids:
        a, b = rows[0][name], rows[-1][name]
        assert b["started"] == a["started"], name
        result[name] = {
            "pid": pids[name],
            "cpu_one_core_pct": round(100 * (b["cpu"] - a["cpu"]) / elapsed, 3),
            "rss_kib": b["rss"], "rss_max_kib": max(row[name]["rss"] for row in rows),
            "cgroup_cpu_one_core_pct": round(100 * (b["group_cpu"] - a["group_cpu"]) / elapsed, 3),
            "cgroup_kib": b["group_mem"],
            "cgroup_max_kib": max(row[name]["group_mem"] for row in rows),
        }
    return result


def exercise(engine, kind, pids, endpoint):
    """Same connection count, rate, size and duration, including after a switch."""
    seconds = int(os.environ.get("ARIVO_PROXY_BENCH_SECONDS", "10"))
    assert 4 <= seconds <= 120
    count = seconds * RATE

    def worker(start):
        samples = []
        errors = 0
        try:
            if kind == "https":
                client = LocalHTTPS(SITE, context=endpoint.tls)
                client.connect()
            else:
                client = endpoint.connect(direct=kind == "tcp-direct")
            with closing(client):
                for i in range(count):
                    time.sleep(max(0, start + i / RATE - time.perf_counter()))
                    before = time.perf_counter()
                    if kind == "https":
                        client.request("GET", "/load")
                        r = client.getresponse()
                        ok = r.status == 200 and r.read() == PAYLOAD
                    else:
                        client.sendall(PAYLOAD)
                        ok = read_exact(client, len(PAYLOAD)) == PAYLOAD
                    if ok:
                        samples.append((time.perf_counter() - before) * 1000)
                    else:
                        errors += 1
        except (OSError, HTTPException, AssertionError):
            # A dropped long connection invalidates its remaining exchanges.
            errors = count - len(samples)
        return samples, errors, time.perf_counter()

    def idle(duration):
        end = time.perf_counter() + duration
        return measure(pids, lambda: time.perf_counter() < end)

    before = idle(1)
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
        start = time.perf_counter() + 0.25
        work = [pool.submit(worker, start) for _ in range(WORKERS)]
        load = measure(pids, lambda: any(not job.done() for job in work))
        results = [job.result() for job in work]
    samples = sorted(t for latencies, _, _ in results for t in latencies)
    errors = sum(n for _, n, _ in results)
    elapsed = max(seconds, max(end for _, _, end in results) - start)
    print("proxy_measure " + json.dumps({
        "engine": engine, "kind": kind, "connections": WORKERS, "bytes_per_reply": len(PAYLOAD),
        "target_rate_per_connection": RATE, "seconds": round(elapsed, 3),
        "success": len(samples), "errors": errors,
        "p95_ms": round(samples[math.ceil(0.95 * len(samples)) - 1], 3) if samples else None,
        "success_per_s": round(len(samples) / elapsed, 2),
        "reply_mib_per_s": round(len(samples) * len(PAYLOAD) / elapsed / 2**20, 3),
        "before": before, "load": load, "after": idle(2),
    }), flush=True)
    assert not errors and len(samples) == count * WORKERS, (kind, errors)
