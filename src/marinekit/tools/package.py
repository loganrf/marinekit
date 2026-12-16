"""Builds a plugin's component and packages the plugin for Install.

Moved from Shipshape (``plugin/build.sh``, ``plugin/package.sh``) in Shipshape 0.8.0. A plugin
repository keeps the two scripts; each calls this module with its plugin id. Run from the
repository root:

    python -m marinekit.tools.package build ID [VERSION]
        Build plugin/<id>-src into plugin/<id>/<id>.wasm. With VERSION (a SolidCraft version of
        plugin/hosts.json, for example 0.65.0): with the Cargo features that hosts.json gives it.
    python -m marinekit.tools.package package ID [VERSION | --all]
        No VERSION: plugin/dist/<id>.zip, with the manifest as it is in plugin/<id>.
        VERSION: plugin/dist/<id>-solidcraft-<major.minor>.zip, built with that version's
        features, with min_host_version in the package's plugin.json set to that version.
        --all: one package for each version in plugin/hosts.json.

Building needs Rust with the wasm32-unknown-unknown target, and wasm-tools. A zip holds one
top-level folder named after the plugin id, with plugin.json, the component and the icons. The
tests folder stays out: it is for ``solidcraft plugin test`` only.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import zipfile
from pathlib import Path

from marinekit.tools import hosts


def build(plugin_dir: Path, plugin: str, host: str = "") -> Path:
    """Builds the component; gives the path of the .wasm file."""
    features = ""
    if host:
        found = [h for h in hosts.load(plugin_dir / "hosts.json")
                 if h["solidcraft"] == host or hosts.minor(h["solidcraft"]) == host]
        if not found:
            raise SystemExit(f"hosts.json has no SolidCraft {host}")
        features = ",".join(found[0].get("features", []))
    src = plugin_dir / f"{plugin}-src"
    cmd = ["cargo", "build", "--release", "--target", "wasm32-unknown-unknown"]
    if features:
        cmd += ["--features", features]
    subprocess.run(cmd, cwd=src, check=True)
    crate = plugin.replace("-", "_") + "_src"
    out = (plugin_dir / plugin / f"{plugin}.wasm").resolve()
    subprocess.run(["wasm-tools", "component", "new", f"target/wasm32-unknown-unknown/release/{crate}.wasm",
                    "-o", str(out)], cwd=src, check=True)
    print(f"built plugin/{plugin}/{plugin}.wasm" + (f" for SolidCraft {host}" if host else ""))
    return out


def package(plugin_dir: Path, plugin: str, host: str = "") -> Path:
    """Builds the component and writes the package; gives the path of the zip."""
    build(plugin_dir, plugin, host)
    return write_zip(plugin_dir, plugin, host)


def write_zip(plugin_dir: Path, plugin: str, host: str = "") -> Path:
    """Writes the package of the component that is built; gives the path of the zip."""
    dist = plugin_dir / "dist"
    dist.mkdir(exist_ok=True)
    out = dist / (f"{plugin}-solidcraft-{hosts.minor(host)}.zip" if host else f"{plugin}.zip")
    out.unlink(missing_ok=True)
    pkg = plugin_dir / plugin
    manifest = (pkg / "plugin.json").read_text()
    if host:
        # Change only this line: the plugin's manifest is written small (SolidCraft takes 128 KiB at most).
        manifest, n = re.subn(r'"min_host_version": "[^"]*"', f'"min_host_version": "{host}"', manifest, count=1)
        assert n == 1 and json.loads(manifest)["min_host_version"] == host
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(f"{plugin}/plugin.json", manifest)
        names = [f"{plugin}.wasm"]
        names += sorted(str(p.relative_to(pkg)) for p in (pkg / "icons").glob("*.svg"))
        for name in names:
            z.write(pkg / name, f"{plugin}/{name}")
    print(f"packaged {out.relative_to(plugin_dir)}" + (f" (SolidCraft {host} or newer)" if host else ""))
    return out


def main(argv: list[str], plugin_dir: Path = Path("plugin")) -> int:
    if len(argv) < 2 or argv[0] not in ("build", "package"):
        print(__doc__)
        return 2
    cmd, plugin, rest = argv[0], argv[1], argv[2:]
    host = rest[0] if rest else ""
    if cmd == "build":
        build(plugin_dir, plugin, host)
        return 0
    if host == "--all":
        all_hosts = hosts.load(plugin_dir / "hosts.json")
        found = hosts.problems(all_hosts)
        if found:
            for p in found:
                print(f"hosts.json: {p}", file=sys.stderr)
            return 1
        for h in all_hosts:
            package(plugin_dir, plugin, h["solidcraft"])
        return 0
    package(plugin_dir, plugin, host)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
