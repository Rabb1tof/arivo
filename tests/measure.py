"""Read-only process and service measurements. No memory dumps or secret data."""
import argparse
import csv
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time


def values(path):
    if not path.exists():
        return {}
    result = {}
    for line in path.read_text().splitlines():
        cols = line.split()
        if len(cols) >= 2 and cols[1].isdigit():
            result[cols[0].rstrip(":")] = int(cols[1])
    return result


def sample(pid, group):
    proc = Path("/proc") / str(pid)
    status = values(proc / "status")
    stats = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    memory = values(proc / "smaps_rollup")
    io = values(proc / "io")
    cpu = values(group / "cpu.stat")
    events = values(group / "memory.events")
    all_io = {}
    for line in (group / "io.stat").read_text().splitlines():
        for kv in line.split()[1:]:
            k, v = kv.split("=")
            all_io[k] = all_io.get(k, 0) + int(v)
    return {
        "time": int(time.time()), "pid": pid, "started": int(stats[19]),
        "rss_kib": memory["Rss"], "pss_kib": memory["Pss"],
        "vm_hwm_kib": status["VmHWM"], "vm_swap_kib": status.get("VmSwap", 0),
        "fd": len(os.listdir(proc / "fd")), "threads": status["Threads"],
        "user_system_ticks": int(stats[11]) + int(stats[12]),
        "cgroup_usec": cpu["usage_usec"], "oom": events.get("oom_kill", 0),
        "cgroup_kib": int((group / "memory.current").read_text()) // 1024,
        "group_peak_kib": int((group / "memory.peak").read_text()) // 1024,
        "read": io.get("read_bytes", 0), "written": io.get("write_bytes", 0),
        "cgroup_read": all_io.get("rbytes", 0), "cgroup_written": all_io.get("wbytes", 0),
        "wal": (Path("/var/lib/arivo/arivo.sqlite-wal").stat().st_size
                if Path("/var/lib/arivo/arivo.sqlite-wal").exists() else 0)
    }


def measure(seconds, interval, handle):
    pid = int(subprocess.check_output(["systemctl", "show", "arivo.service", "-p", "MainPID", "--value"]))
    group = Path("/sys/fs/cgroup/system.slice/arivo.service")
    count = 0
    start = time.monotonic()
    t = start
    first = sample(pid, group)
    writer = csv.DictWriter(handle, fieldnames=first)
    writer.writeheader()
    rss, pss = [], []
    while True:
        row = sample(pid, group)
        if row["started"] != first["started"]:
            raise RuntimeError("arivo restarted")
        writer.writerow(row)
        handle.flush()
        count += 1
        rss.append(row["rss_kib"])
        pss.append(row["pss_kib"])
        elapsed = time.monotonic() - start
        if elapsed >= seconds:
            break
        t += interval
        time.sleep(max(0, min(t - time.monotonic(), seconds - elapsed)))
    ticks = row["user_system_ticks"] - first["user_system_ticks"]
    print(json.dumps({
        "seconds": round(elapsed, 2), "samples": count, "median_RSS_KiB": statistics.median(rss),
        "median_PSS_KiB": statistics.median(pss), "last_RSS_KiB": rss[-1],
        "max_RSS_KiB": max(rss), "VmHWM_KiB": row["vm_hwm_kib"],
        "cgroup_peak_KiB": row["group_peak_kib"], "fd_delta": row["fd"] - first["fd"],
        "CPU_one_core_percent": round(100 * ticks / os.sysconf("SC_CLK_TCK") / elapsed, 5),
        "CPU_group_percent": round((row["cgroup_usec"]-first["cgroup_usec"])/elapsed/10000, 5),
        "bytes_written": row["cgroup_written"] - first["cgroup_written"],
        "oom_kills": row["oom"] - first["oom"],
    }))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--seconds", type=int, default=1800)
    parser.add_argument("--interval", type=float, default=5)
    parser.add_argument("--output", type=argparse.FileType("x"), required=True)
    opt = parser.parse_args()
    measure(opt.seconds, opt.interval, opt.output)
