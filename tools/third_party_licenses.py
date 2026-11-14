"""Write THIRD_PARTY_LICENSES.txt: the license texts of every Rust crate that
is compiled into Panes.exe (normal dependencies for Windows x64, no build or
dev dependencies), plus the bundled Preact/htm script.

Run from the repo root:  python tools/third_party_licenses.py
Identical license texts are printed once, followed by the crates using them.
"""

import json
import os
import re
import subprocess
import sys

TARGET = "x86_64-pc-windows-msvc"
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|notice|copyright)([-_.].*)?$", re.I)

HEADER = """Third-party licenses for Panes
==============================

Panes.exe is built from the Rust crates listed below and includes the
Preact + htm bundle used by its settings window. Their license texts follow.
The Parsec Virtual Display Driver is not part of Panes: it is downloaded
from Parsec and installed under Parsec's own terms.

"""

PREACT = (
    "web/vendor/preact-htm.js: htm 3.1.1 standalone bundle (htm/preact/standalone.module.js)",
    """Preact - The MIT License (MIT)

Copyright (c) 2015-present Jason Miller

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

htm - Copyright 2018 Google LLC. Licensed under the Apache License, Version
2.0 (the full text of that license appears below, with the Rust crates that
use it).""",
)


def main() -> int:
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--filter-platform", TARGET],
            text=True,
        )
    )
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]

    # Walk normal (runtime) dependencies only.
    seen, stack = set(), [root]
    while stack:
        nid = stack.pop()
        if nid in seen:
            continue
        seen.add(nid)
        for dep in nodes[nid]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    seen.discard(root)

    groups: dict[str, list[str]] = {}
    missing = []
    for pid in sorted(seen, key=lambda i: (pkgs[i]["name"], pkgs[i]["version"])):
        p = pkgs[pid]
        label = f'{p["name"]} {p["version"]} ({p.get("license") or "license not stated"})'
        folder = os.path.dirname(p["manifest_path"])
        files = sorted(f for f in os.listdir(folder) if LICENSE_FILE.match(f))
        if not files:
            missing.append(label)
            continue
        for f in files:
            with open(os.path.join(folder, f), encoding="utf-8", errors="replace") as fh:
                text = fh.read().strip().replace("\r\n", "\n")
            groups.setdefault(text, []).append(label)

    out = [HEADER]
    out.append("-" * 78 + "\n" + PREACT[0] + "\n" + "-" * 78 + "\n\n" + PREACT[1] + "\n\n")
    for text, users in sorted(groups.items(), key=lambda kv: kv[1][0]):
        out.append("-" * 78 + "\nUsed by:\n")
        out.extend(f"  {u}\n" for u in sorted(set(users)))
        out.append("-" * 78 + "\n\n" + text + "\n\n")
    if missing:
        out.append("-" * 78 + "\nCrates without a license file in their package\n")
        out.append("(their license is the one named in brackets):\n")
        out.extend(f"  {m}\n" for m in missing)
    with open("THIRD_PARTY_LICENSES.txt", "w", encoding="utf-8", newline="\n") as fh:
        fh.write("".join(out))
    print(f"{len(seen)} crates, {len(groups)} distinct texts, {len(missing)} without a file")
    return 0


if __name__ == "__main__":
    sys.exit(main())
