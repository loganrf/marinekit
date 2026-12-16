"""Writes and checks solidcraft-workshop.json, the listing of a plugin on the SolidCraft Workshop.

The Workshop (https://workshop.solidcraft.io) lists a plugin from its GitHub repository. It reads
solidcraft-workshop.json at the root of the default branch, and the files at the release tag.
The rules are in https://workshop.solidcraft.io/docs/publishing.md.

Moved from Shipshape (``plugin/workshop.py``) in Shipshape 0.8.0. A plugin repository keeps a small
``plugin/workshop.py`` that makes a :class:`Workshop` for itself and calls its ``main``.

Usage:
    workshop.py apply             Set the fields that come from other files: version (plugin.json),
                                  min_app_version (the newest host of hosts.json), the package asset
                                  and permissions (plugin.json). Run it after a version bump.
    workshop.py check             Check the Workshop's rules and that the fields agree with the other
                                  files. Exit 1 on a problem.
    workshop.py check-release DIR Also check that DIR (the release files) has the package asset and
                                  that the asset is the package of the newest host.
    workshop.py asset             The file name of the package asset (<id>-<version>.zip).
"""

from __future__ import annotations

import json
import re
import sys
import zipfile
from pathlib import Path

from marinekit.tools import hosts

FIELDS = {"schema", "id", "name", "kind", "version", "licence", "min_app_version", "summary", "description",
          "category", "tags", "permissions", "files"}
REQUIRED = FIELDS - {"description", "category", "tags"}
LICENCES = {"MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unlicense", "MPL-2.0", "GPL-2.0",
            "GPL-3.0", "CC0-1.0", "CC-BY-4.0", "CC-BY-SA-4.0", "CC-BY-NC-4.0", "CC-BY-NC-SA-4.0", "CC-BY-ND-4.0",
            "CC-BY-NC-ND-4.0", "SolidCraft-Personal-Use"}
CATEGORIES = {"brackets", "enclosures", "tools", "organizers", "mechanical", "home", "hobby", "electronics",
              "generators", "parts", "importers", "productivity", "other"}
SEMVER = re.compile(r"^\d+\.\d+\.\d+$")
SLUG = re.compile(r"^[a-z0-9-]{1,64}$")
TAG = re.compile(r"^[a-z0-9-]{1,30}$")
ROLES = {"package": {".zip"}, "design": {".sc"}, "preview": {".step", ".stp", ".3mf", ".stl"},
         "image": {".png", ".jpg", ".jpeg", ".gif", ".webp"}}
MAX_IMAGE = 10 * 1024 * 1024
MAX_FILE = 100 * 1024 * 1024
MAX_DESCRIPTION = 200 * 1024
MAX_FILES = 20
# The start of each picture format, to check that the content agrees with the extension.
MAGIC = {".png": [b"\x89PNG\r\n\x1a\n"], ".jpg": [b"\xff\xd8\xff"], ".jpeg": [b"\xff\xd8\xff"],
         ".gif": [b"GIF87a", b"GIF89a"], ".webp": [b"RIFF"]}



class Workshop:
    """The Workshop listing of one plugin repository.

    ``root``: the repository root; ``plugin``: the plugin id (its folder is ``plugin/<id>``);
    ``github``: the repository (``owner/name``) that the manifest's update check names.
    """

    def __init__(self, root: Path, plugin: str, github: str):
        self.root = Path(root)
        self.listing = self.root / "solidcraft-workshop.json"
        self.manifest_path = self.root / "plugin" / plugin / "plugin.json"
        self.hosts_path = self.root / "plugin" / "hosts.json"
        self.github = github

    def hosts(self) -> list[dict]:
        return hosts.load(self.hosts_path)

    def load(self, path: Path | None = None) -> dict:
        return json.loads((path or self.listing).read_text())


    def manifest(self) -> dict:
        return json.loads(self.manifest_path.read_text())


    def asset(self, version: str | None = None) -> str:
        """The release asset that the Workshop and SolidCraft's update check take: <id>-<version>.zip."""
        m = self.manifest()
        return f"{m['id']}-{version or m['version']}.zip"


    def permissions(self, m: dict | None = None) -> list[str]:
        """The Workshop permissions that the manifest asks for: files:read and files:write for the
        folders of runtime.permissions.files, and commands:<family> for each command family."""
        m = m or self.manifest()
        runtime = m.get("runtime", {})
        perms = runtime.get("permissions", {})
        out = []
        folders = perms.get("files", [])
        if any(f.get("read") for f in folders):
            out.append("files:read")
        if any(f.get("write") for f in folders):
            out.append("files:write")
        if perms.get("input_folder"):
            out.append("input_folder")
        if perms.get("clock"):
            out.append("clock")
        families = {c.split(".", 1)[0] for c in runtime.get("commands", [])}
        families |= set(perms.get("command_groups", []))
        out += [f"commands:{f}" for f in sorted(families)]
        return out


    def licence_of_repo(self) -> str | None:
        """The SPDX id of LICENSE, for the licences that this repository can have."""
        text = (self.root / "LICENSE").read_text()
        if text.startswith("MIT License"):
            return "MIT"
        if "Apache License" in text and "Version 2.0" in text:
            return "Apache-2.0"
        return None


    def apply(self) -> dict:
        w = self.load()
        m = self.manifest()
        w["version"] = m["version"]
        w["min_app_version"] = self.hosts()[-1]["solidcraft"]
        w["permissions"] = self.permissions(m)
        for f in w["files"]:
            if f.get("role") == "package":
                f.clear()
                f.update({"asset": self.asset(m["version"]), "role": "package"})
        self.listing.write_text(json.dumps(w, indent=2, ensure_ascii=False) + "\n")
        return w


    def problems(self, w: dict) -> list[str]:
        """The Workshop's own rules (docs/publishing.md), then the agreement with this repository."""
        out = []
        unknown = set(w) - FIELDS
        if unknown:
            out.append(f"unknown fields (the Workshop refuses them): {sorted(unknown)}")
        missing = REQUIRED - set(w)
        if missing:
            out.append(f"missing fields: {sorted(missing)}")
            return out
        if w["schema"] != 1:
            out.append("schema must be 1")
        if not SLUG.match(w["id"]):
            out.append("id: lowercase letters, digits and dashes, 1 to 64 characters")
        if not 2 <= len(w["name"]) <= 80:
            out.append("name: 2 to 80 characters")
        if w["kind"] != "plugin":
            out.append("kind must be plugin")
        for k in ("version", "min_app_version"):
            if not SEMVER.match(w[k]):
                out.append(f"{k}: major.minor.patch")
        if w["licence"] not in LICENCES:
            out.append(f"licence {w['licence']} is not on the Workshop's list")
        if not 4 <= len(w["summary"]) <= 160 or "\n" in w["summary"]:
            out.append("summary: one line, 4 to 160 characters")
        desc = self.root / w.get("description", "README.md")
        if not desc.is_file():
            out.append(f"description: {desc.name} is not in the repository")
        elif desc.stat().st_size > MAX_DESCRIPTION:
            out.append(f"description: {desc.name} is over 200 KB")
        if w.get("category", "other") not in CATEGORIES:
            out.append(f"category {w.get('category')} is not a Workshop category")
        tags = w.get("tags", [])
        if len(tags) > 10 or any(not TAG.match(t) for t in tags):
            out.append("tags: at most 10, each lowercase letters, digits and dashes, up to 30 characters")
        for p in w["permissions"]:
            if not re.match(r"^(files:read|files:write|input_folder|clock|settings|commands:[a-z0-9_-]+)$", p):
                out.append(f"permission {p} is not a Workshop permission")
            if "net" in p:
                out.append(f"permission {p} names the network: the Workshop refuses it")
        files = w["files"]
        if not 1 <= len(files) <= MAX_FILES:
            out.append(f"files: 1 to {MAX_FILES} entries")
        packages = [f for f in files if f.get("role") == "package"]
        if len(packages) != 1:
            out.append("files: a plugin has exactly one package")
        images = []
        for i, f in enumerate(files):
            where = [k for k in ("path", "asset") if k in f]
            if len(where) != 1 or set(f) - {"path", "asset", "role"}:
                out.append(f"files.{i}: exactly one of path and asset, and a role")
                continue
            name = f[where[0]]
            ext = Path(name).suffix.lower()
            if f.get("role") not in ROLES or ext not in ROLES[f["role"]]:
                out.append(f"files.{i}: {name} has an extension that the role {f.get('role')} does not take")
                continue
            if "path" in f:
                if name.startswith("/") or ".." in Path(name).parts:
                    out.append(f"files.{i}: a path is relative to the root, with no '..'")
                    continue
                p = self.root / name
                if not p.is_file():
                    out.append(f"files.{i}: {name} is not in the repository (the path is case-sensitive)")
                    continue
                head = p.read_bytes()[:16]
                if ext in MAGIC and not any(head.startswith(mg) for mg in MAGIC[ext]):
                    out.append(f"files.{i}: the content of {name} is not {ext}")
                limit = MAX_IMAGE if f["role"] == "image" else MAX_FILE
                if p.stat().st_size > limit:
                    out.append(f"files.{i}: {name} is over the size limit")
            if f["role"] == "image":
                images.append(name)
        if not images:
            out.append("files: no image (a plugin without an image has no cover)")

        # The agreement with the other files of this repository.
        m = self.manifest()
        if w["id"] != m["id"]:
            out.append(f"id {w['id']} is not the plugin id {m['id']}")
        if w["version"] != m["version"]:
            out.append(f"version {w['version']} is not the plugin version {m['version']}: run plugin/workshop.py apply")
        newest = self.hosts()[-1]["solidcraft"]
        if w["min_app_version"] != newest:
            out.append(f"min_app_version {w['min_app_version']} is not the newest host {newest}: run plugin/workshop.py apply")
        if packages and packages[0].get("asset") != self.asset(m["version"]):
            out.append(f"the package must be the release asset {self.asset(m['version'])}: run plugin/workshop.py apply")
        if w["permissions"] != self.permissions(m):
            out.append("permissions do not agree with plugin.json: run plugin/workshop.py apply")
        if m.get("updates", {}).get("github") != self.github:
            out.append(f"plugin.json must have updates.github = {self.github}")
        if self.licence_of_repo() != w["licence"]:
            out.append(f"licence {w['licence']} is not the licence of LICENSE ({self.licence_of_repo()})")
        return out


    def release_problems(self, w: dict, folder: Path) -> list[str]:
        """The release files: the package asset, and that it is the package of the newest host."""
        name = self.asset(w["version"])
        p = folder / name
        if not p.is_file():
            return [f"the release has no {name}"]
        with zipfile.ZipFile(p) as z:
            pm = json.loads(z.read(f"{w['id']}/plugin.json"))
        out = []
        if pm["version"] != w["version"]:
            out.append(f"{name} holds version {pm['version']}")
        if pm.get("min_host_version") != w["min_app_version"]:
            out.append(f"{name} needs SolidCraft {pm.get('min_host_version')}, the listing says {w['min_app_version']}")
        return out


    def main(self, argv: list[str], doc: str | None = None) -> int:
        """The command line. ``doc``: the usage text to print."""
        doc = doc or __doc__
        if not argv:
            print(doc)
            return 2
        cmd = argv[0]
        if cmd == "apply":
            w = self.apply()
            print(f"wrote {self.listing.name}: version {w['version']}, SolidCraft {w['min_app_version']} or newer")
            return 0
        if cmd == "asset":
            print(self.asset())
            return 0
        if cmd in ("check", "check-release"):
            w = self.load()
            found = self.problems(w)
            if cmd == "check-release" and len(argv) == 2:
                found += self.release_problems(w, Path(argv[1]))
            for p in found:
                print(f"{self.listing.name}: {p}", file=sys.stderr)
            if not found:
                print(f"{self.listing.name}: {w['id']} {w['version']}, SolidCraft {w['min_app_version']} or newer, "
                      f"{len(w['files'])} files")
            return 1 if found else 0
        print(doc)
        return 2
