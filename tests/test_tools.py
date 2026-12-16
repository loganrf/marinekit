"""marinekit.tools: SolidCraft versions, the Workshop listing and the plugin package."""

from __future__ import annotations

import json
import zipfile
from pathlib import Path

from marinekit.tools import hosts, package
from marinekit.tools.workshop import Workshop


def h(version: str, released: str, **kw) -> dict:
    return {"solidcraft": version, "released": released, "features": [], **kw}


def test_hosts_rules():
    assert hosts.problems([h("0.62.0", "2026-12-12"), h("0.65.0", "2026-12-15", features=["host-0-65"])]) == []
    assert hosts.problems([h("0.64.0", "2026-12-14"), h("0.65.0", "2026-12-15")])  # the same week
    assert hosts.problems([h("0.65.0", "2026-12-15"), h("0.62.0", "2026-12-12")])  # not oldest first
    assert hosts.problems([h("0.6", "2026-12-15")])
    assert hosts.minor("0.65.0") == "0.65"


def plugin_repo(root: Path) -> Path:
    """A small plugin repository `demo`: hosts.json, a manifest, an icon and a built component."""
    pdir = root / "plugin"
    (pdir / "demo" / "icons").mkdir(parents=True)
    (pdir / "hosts.json").write_text(json.dumps({"hosts": [h("0.62.0", "2026-12-12"),
                                                            h("0.65.0", "2026-12-15", features=["host-0-65"])]}))
    manifest = {"id": "demo", "version": "0.1.0", "min_host_version": "0.62.0",
                "updates": {"github": "someone/demo"},
                "runtime": {"commands": ["solid.split_body", "note.add"],
                            "permissions": {"files": [{"grant": "exports", "write": True}]}}}
    (pdir / "demo" / "plugin.json").write_text(json.dumps(manifest, indent=1))
    (pdir / "demo" / "icons" / "a.svg").write_text("<svg/>")
    (pdir / "demo" / "demo.wasm").write_bytes(b"\0asm")
    (root / "LICENSE").write_text("MIT License\n")
    (root / "README.md").write_text("# demo\n")
    (root / "cover.png").write_bytes(b"\x89PNG\r\n\x1a\n" + b"\0" * 8)
    return pdir


def test_hosts_cli(tmp_path, capsys):
    pdir = plugin_repo(tmp_path)
    assert hosts.main(["features", "0.65.0"], pdir / "hosts.json") == 0
    assert capsys.readouterr().out.strip() == "host-0-65"
    assert hosts.main(["--file", str(pdir / "hosts.json"), "nearest", "0.66.1"]) == 0
    assert capsys.readouterr().out.strip() == "0.65.0"


def test_package_zip(tmp_path):
    pdir = plugin_repo(tmp_path)
    out = package.write_zip(pdir, "demo", "0.65.0")
    assert out.name == "demo-solidcraft-0.65.zip"
    with zipfile.ZipFile(out) as z:
        assert sorted(z.namelist()) == ["demo/demo.wasm", "demo/icons/a.svg", "demo/plugin.json"]
        assert json.loads(z.read("demo/plugin.json"))["min_host_version"] == "0.65.0"
    assert package.write_zip(pdir, "demo").name == "demo.zip"


def test_workshop_apply_and_check(tmp_path):
    plugin_repo(tmp_path)
    listing = {"schema": 1, "id": "demo", "name": "Demo", "kind": "plugin", "version": "0.0.1",
               "licence": "MIT", "min_app_version": "0.62.0", "summary": "A demo plugin.",
               "permissions": [], "files": [{"asset": "x.zip", "role": "package"},
                                            {"path": "cover.png", "role": "image"}]}
    (tmp_path / "solidcraft-workshop.json").write_text(json.dumps(listing))
    w = Workshop(tmp_path, "demo", "someone/demo")
    assert w.problems(w.load())  # the version, the host, the asset and the permissions are old
    out = w.apply()
    assert out["version"] == "0.1.0" and out["min_app_version"] == "0.65.0"
    assert out["permissions"] == ["files:write", "commands:note", "commands:solid"]
    assert w.asset() == "demo-0.1.0.zip"
    assert w.problems(w.load()) == []
    assert Workshop(tmp_path, "demo", "other/demo").problems(w.load()) == [
        "plugin.json must have updates.github = other/demo"]
    rel = tmp_path / "release"
    rel.mkdir()
    assert w.release_problems(w.load(), rel) == ["the release has no demo-0.1.0.zip"]
    zp = package.write_zip(tmp_path / "plugin", "demo", "0.65.0")
    zp.rename(rel / "demo-0.1.0.zip")
    assert w.release_problems(w.load(), rel) == []
