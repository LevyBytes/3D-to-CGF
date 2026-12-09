#!/usr/bin/env python3
"""The release steps .github/workflows/release.yml runs, kept here so they can be run and checked on
a developer's machine.

Usage:
    python scripts/release.py tag                 print the release's tag, v<the version in Cargo.toml>
    python scripts/release.py package EXE FOLDER  check the built program EXE (its version, and NOTICE,
                                                  LICENSE and THIRD_PARTY_NOTICES.txt built in whole),
                                                  then put 3dtocgf.exe, SHA256SUMS.txt and
                                                  RELEASE_NOTES.md in FOLDER

Standard library only; it reads no environment variables.
"""

from __future__ import annotations

import hashlib
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPOSITORY = "LevyBytes/3D-to-CGF"
NO_WINDOW = 0x08000000 if os.name == "nt" else 0


class Failed(Exception):
    pass


def version() -> str:
    """The program's version, from its package's manifest."""
    return tomllib.loads((ROOT / "app" / "src-tauri" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def package(exe: Path, out: Path) -> None:
    v = version()
    # With arguments the program runs that command and opens no window.
    said = subprocess.run([str(exe), "--version"], capture_output=True, text=True, timeout=60, creationflags=NO_WINDOW)
    if said.returncode != 0 or said.stdout.strip() != f"3dtocgf {v}":
        raise Failed(f"{exe} --version said {said.stdout.strip()!r} (exit {said.returncode}), not '3dtocgf {v}'")
    built = exe.read_bytes()
    for name in ("NOTICE", "LICENSE", "THIRD_PARTY_NOTICES.txt"):
        if (ROOT / name).read_bytes() not in built:
            raise Failed(f"{exe.name} does not carry {name} whole")
    print(f"{exe.name} reports version {v} and carries NOTICE, LICENSE and THIRD_PARTY_NOTICES.txt whole")
    out.mkdir(parents=True, exist_ok=True)
    asset = out / "3dtocgf.exe"
    shutil.copyfile(exe, asset)
    sums = f"{sha256(asset)}  {asset.name}\n"
    (out / "SHA256SUMS.txt").write_text(sums, encoding="utf-8", newline="\n")
    (out / "RELEASE_NOTES.md").write_text(notes(v), encoding="utf-8", newline="\n")
    print(sums, end="")


def notes(v: str) -> str:
    return (
        f"3D to CGF {v} for Windows.\n\n"
        "- **Windows** (64 bit): download `3dtocgf.exe`, put it in a folder of its own and run it. Nothing is installed "
        "and it needs nothing beside it; its licences are built in (`3dtocgf notices`). The window draws with the "
        "WebView2 runtime that Windows 11 and up-to-date Windows 10 include. This release is not code signed, so "
        "Windows SmartScreen may warn the first time it runs: choose More info, then Run anyway.\n\n"
        "With no arguments it opens the window; `3dtocgf mcp` serves its commands to an AI assistant as Model Context "
        "Protocol tools; `3dtocgf help` lists every command.\n\n"
        f"To check the download, compare its SHA-256 with `SHA256SUMS.txt`. It was built by this repository's release "
        f"workflow from the commit the tag `v{v}` marks (https://github.com/{REPOSITORY}).\n"
    )


def main() -> int:
    args = sys.argv[1:]
    try:
        if args == ["tag"]:
            print(f"v{version()}")
        elif len(args) == 3 and args[0] == "package":
            package(Path(args[1]), Path(args[2]))
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except Failed as e:
        print(f"release: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
