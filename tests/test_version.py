"""The package version agrees with Cargo.toml and with the release tags (docs/layout.md, "Release")."""

import re
import shutil
import subprocess
from pathlib import Path

import pytest

import marinekit

ROOT = Path(__file__).resolve().parents[1]


def _toml_version(path: Path, section: str) -> str:
    """The ``version = "..."`` line of one section of a TOML file (no tomllib on Python 3.10)."""
    text = path.read_text()
    body = text.split(f"[{section}]", 1)[1]
    body = re.split(r"^\[", body, maxsplit=1, flags=re.M)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"', body, re.M).group(1)


def _key(version: str) -> tuple[int, ...]:
    return tuple(int(p) for p in version.split("."))


def _tags() -> list[str]:
    """The release tags (vX.Y.Z) that the git checkout has, or [] if there is no git or no tags."""
    if not shutil.which("git") or not (ROOT / ".git").exists():
        return []
    out = subprocess.run(["git", "tag", "--list", "v*"], cwd=ROOT, capture_output=True, text=True)
    return [t for t in out.stdout.split() if re.fullmatch(r"v\d+\.\d+\.\d+", t)]


def test_versions_agree():
    py = _toml_version(ROOT / "pyproject.toml", "project")
    rust = _toml_version(ROOT / "Cargo.toml", "workspace.package")
    assert py == rust == marinekit.__version__, (
        f"pyproject.toml {py}, Cargo.toml {rust} and marinekit.__version__ {marinekit.__version__} must be the same"
    )


def test_version_not_older_than_tags():
    tags = _tags()
    if not tags:
        pytest.skip("no git tags in this checkout (CI fetches them: fetch-depth 0)")
    newest = max(tags, key=lambda t: _key(t[1:]))
    assert _key(marinekit.__version__) >= _key(newest[1:]), (
        f"the version {marinekit.__version__} is older than the tag {newest}: set the version of the next release"
    )


def test_tag_at_head_is_the_version():
    if not _tags():
        pytest.skip("no git tags in this checkout")
    out = subprocess.run(["git", "tag", "--points-at", "HEAD", "--list", "v*"], cwd=ROOT,
                         capture_output=True, text=True)
    for tag in out.stdout.split():
        assert tag == f"v{marinekit.__version__}", f"HEAD has the tag {tag}, but the version is {marinekit.__version__}"
