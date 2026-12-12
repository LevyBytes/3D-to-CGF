#!/usr/bin/env python3
"""The steps of a release. The maintainer runs them on their own machine to package a release they
built; .github/workflows/release.yml runs the same steps on GitHub.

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
    """The notes of a release, which holds the Windows program and the Linux AppImage."""
    appimage = f"3dtocgf_{v}_amd64.AppImage"
    return (
        f"3D to CGF {v} for Windows and Linux.\n\n"
        "3D to CGF converts Wavefront OBJ, binary glTF and `.blend` models into `#ivo` containers: `.cgf` and `.cgfm` "
        "static meshes or `.skin` and `.skinm` skinned meshes, with their material file, textures and animation. It "
        "reads and checks such files, exports them to glTF, and shows a source and its result side by side in a "
        "window. A `.blend` file is read directly, so Blender does not need to be installed.\n\n"
        "## Downloads\n\n"
        "- **Windows** (64 bit): `3dtocgf.exe`. Put it in a folder of its own and run it. Nothing is installed and it "
        "needs nothing beside it. The window draws with the WebView2 runtime that Windows 11 and up-to-date Windows 10 "
        "include. This release is not code signed, so Windows SmartScreen may warn the first time it runs: choose More "
        "info, then Run anyway.\n"
        f"- **Linux** (64 bit, x86): `{appimage}`. Make it executable (`chmod +x {appimage}`) and run it. It mounts "
        "itself with FUSE: if it says it cannot, install your system's FUSE package (`fuse3` on Ubuntu), or start it "
        "with `--appimage-extract-and-run`. It was built on Ubuntu 22.04 and carries the libraries it needs beyond the "
        "system's usual graphics, X, Wayland and C libraries.\n\n"
        "## Use\n\n"
        "With no arguments it opens the window. `3dtocgf mcp` serves its commands to an AI assistant as Model Context "
        "Protocol tools, and `3dtocgf mcp --window` also opens the window, for the assistant to work while you watch. "
        f"`3dtocgf help` lists every command, and the [README](https://github.com/{REPOSITORY}#readme) describes them. "
        "This is early work: whether a program that loads these formats accepts the converted files is not "
        "verified.\n\n"
        "## Checking a download\n\n"
        f"This is an immutable release: its files and its tag `v{v}` cannot be changed. The maintainer built both "
        "files from the commit the tag marks. GitHub shows each file's SHA-256 beside it and keeps a signed "
        f"attestation of them, which the GitHub CLI checks a downloaded file against: "
        f"`gh release verify-asset v{v} <file> -R {REPOSITORY}`.\n\n"
        "## Licence\n\n"
        "Apache-2.0. The licences are built into the program: `3dtocgf notices` prints NOTICE, LICENSE and the notices "
        "of the Rust and JavaScript packages it is built from. The AppImage also carries the copyright files of the "
        "libraries it bundles, under `usr/share/doc` (`--appimage-extract` unpacks them).\n"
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
