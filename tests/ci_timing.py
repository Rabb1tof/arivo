"""Opt-in CI measurements. Persist only suite names, elapsed seconds and counts."""
import atexit
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time


directory = Path(os.environ["ARIVO_TIMING_DIR"]) if os.environ.get("ARIVO_TIMING_DIR") else None
started = time.monotonic()
started_cpu = time.process_time()
since = time.time()
elapsed = {}


@contextmanager
def measure(kind):
    if not directory or not kind:
        yield
        return
    before = time.monotonic()
    try:
        yield
    finally:
        elapsed[kind] = elapsed.get(kind, 0) + time.monotonic() - before


def stop_counts(events):
    rows = events.splitlines()
    return {"starts": sum(row.strip() == "start" for row in rows),
            "stops": sum(row.strip() == "stop" for row in rows),
            "sigkill": sum(row.strip() in ("kill 9", "kill SIGKILL") for row in rows)}


def record_duration(name, seconds):
    if directory:
        directory.mkdir(parents=True, exist_ok=True)
        (directory / f"{name}-{os.getpid()}.json").write_text(
            json.dumps({"suite": name, "wall": round(seconds, 3)}))


def save(name):
    row = {"suite": name, "wall": round(time.monotonic() - started, 3),
           "cpu": round(time.process_time() - started_cpu, 3),
           **{key: round(value, 3) for key, value in elapsed.items()}}
    if os.environ.get("ARIVO_DOCKER_TIMINGS") == "yes" and name.startswith("lab_"):
        # Docker has a bounded history. Query once per script and never record
        # command lines, labels, environment, URLs, credentials or container IDs.
        try:
            events = subprocess.check_output([
                "sudo", "-n", "docker", "events", "--since", f"{since:.6f}",
                "--until", f"{time.time():.6f}", "--filter", "type=container",
                "--format", '{{.Action}} {{index .Actor.Attributes "signal"}}',
            ], text=True, timeout=5)
            row.update(stop_counts(events))
        except (OSError, subprocess.SubprocessError):
            print("Docker event counters unavailable", file=sys.stderr)
    directory.mkdir(parents=True, exist_ok=True)
    (directory / f"{name}-{os.getpid()}.json").write_text(json.dumps(row))


def report(path):
    rows = [json.loads(file.read_text()) for file in path.glob("*.json")]
    return sorted(rows, key=lambda row: row["wall"], reverse=True)


if __name__ == "__main__":
    if not directory:
        raise SystemExit("Set ARIVO_TIMING_DIR before generating the report")
    rows = report(directory)
    if rows:
        (directory.parent / "timings.json").write_text(json.dumps(rows, indent=2))
        print("### 10 самых долгих сценариев · секунды\n")
        print("| Сценарий | Всего | CPU | HTTP | Команды | Запуск | Остановка | Контейнеры ↑ / ↓ | SIGKILL |")
        print("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
        for row in rows[:10]:
            pairs = f"{row['starts']} / {row['stops']}" if "starts" in row else "—"
            cells = [row.get(k, "—") for k in ("suite", "wall", "cpu", "http", "commands", "launch", "stop")]
            print("|", " | ".join(map(str, [*cells, pairs, row.get("sigkill", "—")])), "|")
        print("\nЗапуск и остановка входят в HTTP. Время операций может пересекаться.")
        details = ("docker", "git", "git_compose", "playwright", "backup", "ssh_expiry", "pam_ready", "pam_cleanup")
        for row in rows:
            parts = [f"{key} {row[key]} с" for key in details if key in row]
            if parts:
                print(f"\n- {row['suite']} · " + " · ".join(parts))
elif directory:
    # Import probes and inline helpers can set argv without running that file.
    suite = Path(getattr(sys.modules["__main__"], "__file__", "") or "").stem
    if re.fullmatch(r"lab_[a-z_]+|[a-z_]+_scenarios|http_smoke", suite):
        atexit.register(save, suite)
