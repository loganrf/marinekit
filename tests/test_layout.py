"""Layer rules (docs/layout.md): layer 1 modules do not import solidcraft or layer 2."""

import ast
from pathlib import Path

import marinekit

PKG = Path(marinekit.__file__).parent

#: The layer 2 modules (the SolidCraft host layer). Every other module is layer 1.
LAYER2: set[str] = {"cad", "hydrostatics", "stability", "loading", "damage", "assembly", "compare"}


def test_version():
    assert marinekit.__version__.count(".") == 2


def test_layer1_has_no_host_imports():
    for f in PKG.glob("*.py"):
        if f.stem in LAYER2:
            continue
        tree = ast.parse(f.read_text())
        for node in ast.walk(tree):
            names = []
            if isinstance(node, ast.Import):
                names = [a.name for a in node.names]
            elif isinstance(node, ast.ImportFrom) and node.module:
                names = [node.module]
            for n in names:
                root = n.split(".")[0]
                assert root != "solidcraft", f"{f.name} (layer 1) imports solidcraft"
                assert n.split(".")[-1] not in LAYER2, f"{f.name} (layer 1) imports layer 2 module {n}"
