"""Single-client latency and resource lifecycle checks against the real HTTP API.

Run only on the private test fixture. It creates its own SQLite database and
fills one synthetic day of minute buckets, never touching installed data.
"""
import json
import math
from pathlib import Path
import sqlite3
import statistics
import time
import uuid

from control_scenarios import machine, policy
from http_scenarios import serve, raw


def p95(values):
    return round(sorted(values)[math.ceil(.95 * len(values)) - 1], 2)


def receipt_window(panel, db):
    """Active approvals may be older than every item in the recent page."""
    issued=panel.send("panel/api-keys",dict(action="create", name="window",
                      policy=policy(zones=["panel"],rights=["read","change"],mode="ask")))
    token=issued["token"]
    path="control/panel/save-settings"
    change={"style":"light","request_id":str(uuid.uuid4())}
    pending=machine(panel,token,path,change,202)
    key="receipt:"+pending["operation_id"]
    assert pending["state"]=="pending"
    def bell(summary=False,action="list"):
        return panel.send("panel/inbox",dict(action=action,summary=summary))
    with sqlite3.connect(db) as con:
        seed=json.loads(con.execute("SELECT v FROM kv WHERE k=?",(key,)).fetchone()[0])
        seed["created"]-=1
        con.execute("UPDATE kv SET v=? WHERE k=?",(json.dumps(seed),key))
    def populate(a,b):
        for i in range(a,b):
            operation=str(uuid.UUID(int=i+1))
            yield "receipt:"+operation,json.dumps(seed | dict(id=operation,created=seed["created"]+1,state="done"))
    medians={}
    previous=0
    for total in (0,1000,10000,50000):
        with sqlite3.connect(db) as con:
            con.executemany("INSERT INTO kv(k,v) VALUES(?,?)",populate(previous,total))
        previous=total
        full=bell()
        assert len([r for r in full["items"] if "operation_id" in r])==min(total,120)+1
        assert [r["operation_id"] for r in full["items"] if r.get("can_decide")]==[pending["operation_id"]]
        slim=bell(True)
        assert slim=={"unread":full["unread"],"decisions":1}
        times=[]
        for _ in range(11):
            started=time.perf_counter()
            assert bell(True)["decisions"]==1
            times.append((time.perf_counter()-started)*1000)
        medians[total]=round(statistics.median(times),2)
    assert bell(True,"read-all")=={"unread":0,"decisions":1}
    assert bell()["unread"]==0
    assert machine(panel,token,path,change,202)["operation_id"]==pending["operation_id"]
    panel.send("panel/decision",dict(id=change["request_id"],approve=True))
    assert machine(panel,token,path,change)["state"]=="done"
    assert bell(True)["decisions"]==0
    assert panel.send("panel/settings")["style"]=="light"
    with sqlite3.connect(db) as con:
        assert con.execute("SELECT count(*) FROM kv WHERE k GLOB 'receipt:*'").fetchone()[0]==50001
    print("ok  bounded_receipts_keep_pending_and_idempotency median_ms", medians)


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
        with sqlite3.connect(db) as conn:
            conn.execute("UPDATE samples SET cpu=1.325 WHERE series='sample-day' AND ts=?",(start+750*60,))
        with raw(panel,path,body,{"If-None-Match":tag}) as fresh:
            assert fresh.status==200 and fresh.getheader("ETag")!=tag
            assert any(r["cpu"]==1.325 for r in json.load(fresh))
            fresh_tag=fresh.getheader("ETag")
        with raw(panel,path,body,{"If-None-Match":fresh_tag,"Authorization":"Bearer unknown-fixture"},session=False) as refused:
            assert refused.status==401
        print("ok  history_backfill_invalidates_tag_and_auth_runs_before_304")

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
        receipt_window(panel, db)


if __name__ == "__main__":
    main()
