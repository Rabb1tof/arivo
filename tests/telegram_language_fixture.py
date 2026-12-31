"""Polish Telegram example for a disposable copy of the language fixture.

Only the exercised phrases have Polish translations. Other entries use
synthetic English text with the required Polish plural categories.
"""

import json
from pathlib import Path
import subprocess
import sys


SAMPLES = {
    "updates.available.count": {
        "one": "Dostępna jest {count} aktualizacja",
        "few": "Dostępne są {count} aktualizacje",
        "many": "Dostępnych jest {count} aktualizacji",
        "other": "Liczba dostępnych aktualizacji: {count}",
    },
    "telegram.menu": "Menu główne",
    "telegram.refresh": "↻ Odśwież",
    "telegram.status": "Podsumowanie",
    "telegram.nodes": "Serwery",
    "telegram.cpu": "CPU",
    "telegram.ram": "RAM",
    "telegram.disk": "Dysk",
    "telegram.top": "Najważniejsze usługi",
    "telegram.traffic": "Ruch",
    "telegram.change": "Zmień serwer",
    "telegram.range_days": "{days} d",
    "telegram.range_hours": "{hours} godz.",
    "delivery.check": "Arivo · Test połączenia",
    "delivery.legend": "1 · Procesor   2 · Pamięć   3 · Dysk",
    "delivery.clock": "Czas moskiewski (MSK, UTC+3)",
    "server.report.status": (
        "{title}\n{server} · {time}\n\nProcesor · {cpu}\n{cores} vCPU\n\n"
        "Pamięć · {ram}\n{memory}\n\nDysk · {disk}\nWolne  {free}\n\nCzas pracy  {uptime}"
    ),
    "server.report.time": "{day}.{month} · {time} MSK",
    "server.report.summary": "Podsumowanie serwera",
    "server.report.online": "🟢 Podsumowanie serwera",
    "server.report.memory": "{used} z {total}",
    "server.report.missing": "Brak pomiarów",
    "server.report.unavailable": "brak danych",
    "server.report.minutes": "{minutes} min",
    "server.report.hours": "{hours} godz. {minutes} min",
    "server.report.days": "{days} d {hours} godz. {minutes} min",
}


def prepare_polish_telegram(root: Path) -> None:
    """Add Telegram to a synthetic docs-only or fresh fixture, then rebuild."""
    root = Path(root).resolve()

    def command(*args):
        subprocess.run(
            [sys.executable, "-I", "-B", "-X", "utf8", "tools/i18n.py", *args],
            cwd=root,
            check=True,
            timeout=60,
        )

    def read(path):
        return json.loads(path.read_text(encoding="utf-8"))

    def write(path, data):
        path.write_text(
            json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
        )

    command("add", "pl", "--name", "Polski", "--surfaces", "telegram")
    locales = root / "i18n" / "locales"
    for group in read(root / "i18n" / "surfaces.json")["telegram"]:
        path = locales / "pl" / f"{group}.json"
        data = read(path)
        for key, source in read(locales / "en" / f"{group}.json").items():
            if data.get(key) is not None:
                continue
            if isinstance(source, dict):
                source = {
                    case: source.get(case, source["other"])
                    for case in ("one", "few", "many", "other")
                }
            data[key] = SAMPLES.get(key, source)
        write(path, data)

    command("record", "pl", "--surfaces", "telegram")
    path = locales / "pl" / "locale.json"
    manifest = read(path)
    manifest["surfaces"]["telegram"] = "ready"
    write(path, manifest)
    command("build")
