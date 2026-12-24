"""Single-client latency and resource lifecycle checks against the real HTTP API.

Run only on the private test fixture. It creates its own SQLite database and
fills one synthetic day of minute buckets, never touching installed data.
"""
import json
import math
from pathlib import Path
import sqlite3
import time

from http_scenarios import serve, raw


def p95(values):
    return round(sorted(values)[math.ceil(.95 * len(values)) - 1], 2)


def main():
    with serve() as (panel, code, cli):
        panel.enroll(code)
        db = Path(cli[2]) / "arivo.sqlite"
        assert db.parent.name.startswith("arivo-tests-")
        with sqlite3.connect(db) as conn:
            assert conn.execute("PRAGMA journal_mode").fetchone()[0] == "wal"
            # Keep the oldest point a full minute inside the 24-hour window.
            start = int(time.time()) - 1439 * 60
            conn.executemany(
                "INSERT INTO samples(resolution,ts,series,cpu,ram,disk,rx,tx,rd,wr,cpu_max,ram_max,elapsed) "
                "VALUES(60,?,'sample-day',?,?,?,?,?,?,?,95,200000000,60)",
                [(start + i*60, i % 93, 150000000 + i, 2400000000, 60*i, 120*i, 180*i, 240*i)
                 for i in range(1440)])
        conn.close()

        path = "/api/v1/nodes/local/history"
        body = json.dumps({"series": "sample-day", "range": 86400}).encode()
        with raw(panel, path, body) as first:
            rows = json.load(first)
            tag = first.getheader("ETag")
        assert len(rows) == 1440 and tag
        assert rows[0]["rx"] == 0 and rows[-1]["tx"] == 2878
        assert all(b["ts"] - a["ts"] == 60 for a, b in zip(rows, rows[1:]))
        delays = {"overview": [], "history_200": [], "history_304": []}
        for _ in range(50):
            t = time.perf_counter()
            assert panel.node("overview")["ts"] > 0
            delays["overview"].append((time.perf_counter() - t)*1000)
            for status, headers in [(200, {}), (304, {"If-None-Match": tag})]:
                t = time.perf_counter()
                with raw(panel, path, body, headers) as response:
                    payload = response.read()
                    elapsed = (time.perf_counter() - t)*1000
                    if response.status != status:
                        # Crossing a minute can legitimately drop the oldest
                        # point. Refresh the fixture tag, then recheck caching.
                        assert status == 304 and response.status == 200 and len(json.loads(payload)) == 1439
                        tag = response.getheader("ETag")
                        continue
                    assert response.getheader("ETag")
                    delays["history_" + str(status)].append(elapsed)
                    if status == 200:
                        assert len(json.loads(payload)) in [1439, 1440]
                    else:
                        assert payload == b""
        assert all(len(times) >= 49 for times in delays.values())
        print("ok  full_day_and_conditional_history p95_ms", {k: p95(v) for k,v in delays.items()})

        def wait_for_drop(maximum):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                usage = panel.node("usage")
                if usage["subscribers"] <= maximum:
                    return usage
                time.sleep(.05)
            raise AssertionError("closed stream retained its subscription")

        before = wait_for_drop(0)
        for i in range(100):
            if i % 10 == 0:
                wait_for_drop(4)
            with panel.stream() as stream:
                data = next(json.loads(line[5:]) for line in stream if line.startswith(b"data:"))
                assert data["ts"] and data["host"]["boot_id"]
        after = wait_for_drop(0)
        assert after["fd"] <= before["fd"] + 3, (before["fd"], after["fd"])
        print("ok  one_hundred_http_sse_cycles_no_subscriptions_left fd_delta",
              after["fd"] - before["fd"])


if __name__ == "__main__":
    main()
