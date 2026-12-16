"""Reads and checks plugin/hosts.json: the SolidCraft versions that a plugin supports.

Moved from Shipshape (``plugin/hosts.py``) in Shipshape 0.8.0. Each plugin keeps a small
``plugin/hosts.py`` that calls :func:`main` with its own ``hosts.json``. Run with no plugin file:
``python -m marinekit.tools.hosts --file plugin/hosts.json <command>``.

Usage:
    hosts.py check            Check the rules (docs/solidcraft-versions.md). Exit 1 on a problem.
    hosts.py list             One version per line, oldest first.
    hosts.py matrix           The hosts as JSON, for a GitHub Actions matrix.
    hosts.py features VERSION The Cargo features for VERSION, comma-separated (can be empty).
    hosts.py nearest VERSION  The newest host that is not newer than VERSION (the oldest host if all
                              are newer). CI builds the plugin for this host to test a new SolidCraft.
    hosts.py newest           The newest host. Its package is also the release's <id>-<version>.zip
                              (SolidCraft Workshop and update check).
    hosts.py weeks [DATE]     The weeks that the hosts cover, and the weeks with no host, up to DATE
                              (default: today, UTC).
"""

from __future__ import annotations

import datetime as dt
import json
import re
import sys
from pathlib import Path

#: The default file: plugin/hosts.json in the current folder (a plugin repository's root).
HOSTS = Path("plugin") / "hosts.json"
MAX_HOSTS = 3
VERSION = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
FEATURE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")


def load(path: Path = HOSTS) -> list[dict]:
    return json.loads(path.read_text())["hosts"]


def minor(version: str) -> str:
    """0.64.0 -> 0.64"""
    return ".".join(version.split(".")[:2])


def week(day: str | dt.date) -> dt.date:
    """The Monday of the week (Monday to Sunday) that holds day."""
    if isinstance(day, str):
        day = dt.date.fromisoformat(day)
    return day - dt.timedelta(days=day.weekday())


def problems(hosts: list[dict]) -> list[str]:
    out = []
    if not 1 <= len(hosts) <= MAX_HOSTS:
        out.append(f"there must be 1 to {MAX_HOSTS} hosts, there are {len(hosts)}")
    versions = []
    for i, h in enumerate(hosts):
        v = h.get("solidcraft", "")
        m = VERSION.match(v)
        if not m:
            out.append(f"host {i}: solidcraft {v!r} is not a major.minor.patch version")
            continue
        versions.append(tuple(int(x) for x in m.groups()))
        try:
            dt.date.fromisoformat(h.get("released", ""))
        except ValueError:
            out.append(f"host {i} ({v}): released {h.get('released')!r} is not a YYYY-MM-DD date")
        feats = h.get("features", [])
        if not isinstance(feats, list) or not all(isinstance(f, str) and FEATURE.match(f) for f in feats):
            out.append(f"host {i} ({v}): features must be a list of Cargo feature names")
        extra = set(h) - {"solidcraft", "released", "features", "notes"}
        if extra:
            out.append(f"host {i} ({v}): unknown fields {sorted(extra)}")
    if versions != sorted(versions) or len(set(versions)) != len(versions):
        out.append("the versions must be different and oldest first")
    if len({minor(h.get("solidcraft", "")) for h in hosts}) != len(hosts):
        out.append("two hosts have the same minor version (the package names use major.minor)")
    if not out:
        days = [h["released"] for h in hosts]
        if days != sorted(days):
            out.append("the released dates must be oldest first")
        weeks = [week(d) for d in days]
        if len(set(weeks)) != len(weeks):
            out.append("two hosts are from the same week: keep one version for each week")
    return out


def weeks(hosts: list[dict], today: dt.date) -> tuple[list[dt.date], list[dt.date]]:
    """(covered, missing) for the last MAX_HOSTS weeks up to today."""
    last = [week(today) - dt.timedelta(weeks=n) for n in range(MAX_HOSTS - 1, -1, -1)]
    have = {week(h["released"]) for h in hosts}
    return [w for w in last if w in have], [w for w in last if w not in have]


def main(argv: list[str], path: Path = HOSTS, doc: str | None = None) -> int:
    """The command line. ``path``: the plugin's hosts.json; ``doc``: the usage text to print."""
    doc = doc or __doc__
    if argv[:1] == ["--file"] and len(argv) >= 2:
        path, argv = Path(argv[1]), argv[2:]
    if not argv:
        print(doc)
        return 2
    hosts = load(path)
    cmd = argv[0]
    if cmd == "check":
        found = problems(hosts)
        for p in found:
            print(f"hosts.json: {p}", file=sys.stderr)
        if not found:
            print("hosts.json: " + ", ".join(h["solidcraft"] for h in hosts))
        return 1 if found else 0
    if cmd == "list":
        print("\n".join(h["solidcraft"] for h in hosts))
        return 0
    if cmd == "matrix":
        rows = [
            {
                "solidcraft": h["solidcraft"],
                "minor": minor(h["solidcraft"]),
                "pip": minor(h["solidcraft"]) + ".*",
                "features": ",".join(h.get("features", [])),
            }
            for h in hosts
        ]
        print(json.dumps(rows))
        return 0
    if cmd == "features" and len(argv) == 2:
        for h in hosts:
            if h["solidcraft"] == argv[1] or minor(h["solidcraft"]) == argv[1]:
                print(",".join(h.get("features", [])))
                return 0
        print(f"hosts.json has no SolidCraft {argv[1]}", file=sys.stderr)
        return 1
    if cmd == "nearest" and len(argv) == 2:
        key = lambda v: tuple((list(map(int, re.findall(r"\d+", v))) + [0, 0, 0])[:3])  # noqa: E731
        older = [h["solidcraft"] for h in hosts if key(h["solidcraft"]) <= key(argv[1])]
        print(older[-1] if older else hosts[0]["solidcraft"])
        return 0
    if cmd == "newest":
        print(hosts[-1]["solidcraft"])
        return 0
    if cmd == "weeks":
        today = dt.date.fromisoformat(argv[1]) if len(argv) > 1 else dt.datetime.now(dt.timezone.utc).date()
        have, missing = weeks(hosts, today)
        for w in have:
            v = [h["solidcraft"] for h in hosts if week(h["released"]) == w]
            print(f"week of {w}: {', '.join(v)}")
        for w in missing:
            print(f"week of {w}: no host")
        return 0
    print(doc)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
