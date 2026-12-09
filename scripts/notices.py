#!/usr/bin/env python3
"""Make THIRD_PARTY_NOTICES.txt: what the program 3dtocgf is built from, with every licence and
notice text those parts carry. The program builds the file in whole (`3dtocgf notices` prints it),
so a copy of the executable needs nothing beside it.

Usage:
    python scripts/notices.py write    write THIRD_PARTY_NOTICES.txt
    python scripts/notices.py check    exit 1 when THIRD_PARTY_NOTICES.txt is not what write makes

The parts are:
- the Rust packages linked into the program for Windows (x86_64-pc-windows-msvc) and Linux
  (x86_64-unknown-linux-gnu), as `cargo metadata --locked` resolves them from Cargo.lock, each
  with the licence files in its package (the registry's own copy, which cargo downloads) and,
  for a package published without them, the texts in scripts/licences (PACKAGE_TEXTS);
- the Rust standard library, from the copyright notices of the toolchain that runs this script
  (rustc's share/doc/rust/COPYRIGHT-library.html), so run it with the toolchain releases are
  built with (the release workflow names it);
- the JavaScript packages built into the window's page: those app/package-lock.json lists as not
  for development only, read from app/node_modules (run `npm ci` in app first);
- code in this repository that came from other projects (app/THIRD_PARTY).

Standard library only; it reads no environment variables. Every text is written with LF endings.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import sys
from html.parser import HTMLParser
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD_PARTY_NOTICES.txt"
PROGRAM = "threedimensionstocgf-app"
TARGETS = {"x86_64-pc-windows-msvc": "Windows", "x86_64-unknown-linux-gnu": "Linux"}
# Code in this repository that came from other projects: (what, where, its licence file).
IN_REPOSITORY = [
    (
        "The compare view (app/source/compare-view.tsx) started from the asset viewer of StarBreaker by Diogo Trindade",
        "https://github.com/diogotr7/StarBreaker",
        "app/THIRD_PARTY/StarBreaker-LICENSE.txt",
    ),
]
# Texts in scripts/licences for packages whose published package lacks them, by name@version, so
# that a new version fails here until its texts are checked: each from the package's own
# repository, and the WebView2 SDK's from its NuGet package (Microsoft.Web.WebView2), whose
# WebView2LoaderStatic.lib webview2-com-sys links into the Windows program.
PACKAGE_TEXTS = {
    "alloc-stdlib@0.3.0": ["rust-alloc-no-stdlib-LICENSE"],
    "dlopen2@0.8.2": ["dlopen2-LICENSE"],
    "dlopen2_derive@0.4.3": ["dlopen2-LICENSE"],
    "libappindicator-sys@0.10.0": ["libappindicator-rs-LICENSE-MIT", "libappindicator-rs-LICENSE-APACHE"],
    "selectors@0.41.0": ["MPL-2.0.txt"],
    "webview2-com@0.39.1": ["webview2-rs-LICENSE"],
    "webview2-com-macros@0.8.1": ["webview2-rs-LICENSE"],
    "webview2-com-sys@0.39.1": ["webview2-rs-LICENSE", "WebView2-SDK-1.0.3650.58-LICENSE.txt", "WebView2-SDK-1.0.3650.58-NOTICE.txt"],
}
LICENCES = ROOT / "scripts" / "licences"
NO_WINDOW = 0x08000000 if os.name == "nt" else 0
LICENCE_NAME = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|patents)", re.IGNORECASE)


class Failed(Exception):
    pass


def run(cmd: list[str], cwd: Path = ROOT) -> str:
    done = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, encoding="utf-8", creationflags=NO_WINDOW)
    if done.returncode != 0:
        raise Failed(f"{' '.join(cmd)} failed:\n{done.stderr}")
    return done.stdout


def text_of(path: Path) -> str:
    raw = path.read_bytes()
    try:
        text = raw.decode("utf-8-sig")
    except UnicodeDecodeError:
        text = raw.decode("latin-1")
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").replace("\r", "\n").split("\n")]
    return "\n".join(lines).strip("\n") + "\n"


def licence_files(folder: Path, named: str | None = None) -> list[Path]:
    """The licence and notice files at the top of a package, and in a top folder of licences."""
    found: list[Path] = []
    if named:
        path = (folder / named).resolve()
        if path.is_file():
            found.append(path)
    for entry in sorted(folder.iterdir(), key=lambda p: p.name.lower()):
        if not LICENCE_NAME.match(entry.name):
            continue
        if entry.is_file():
            found.append(entry.resolve())
        elif entry.is_dir():
            found.extend(sorted((p.resolve() for p in entry.iterdir() if p.is_file()), key=lambda p: p.name.lower()))
    unique: list[Path] = []
    for path in found:
        if path not in unique:
            unique.append(path)
    return unique


class Package:
    def __init__(self, kind: str, name: str, version: str, licence: str, home: str, files: list[Path]):
        self.kind, self.name, self.version, self.licence, self.home, self.files = kind, name, version, licence, home, files
        self.systems: set[str] = set()

    @property
    def label(self) -> str:
        return f"{self.name} {self.version}"


def rust_packages() -> list[Package]:
    found: dict[str, Package] = {}
    for target, system in TARGETS.items():
        meta = json.loads(run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]))
        packages = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        members = set(meta["workspace_members"])
        start = next(i for i in members if packages[i]["name"] == PROGRAM)
        # Follow the dependencies the program links (not those used only to build or test).
        seen, todo = {start}, [start]
        while todo:
            for dep in nodes[todo.pop()]["deps"]:
                if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                    seen.add(dep["pkg"])
                    todo.append(dep["pkg"])
        for pid in seen - members:
            p = packages[pid]
            key = f"{p['name']}@{p['version']}"
            if key not in found:
                folder = Path(p["manifest_path"]).parent
                home = p.get("repository") or p.get("homepage") or f"https://crates.io/crates/{p['name']}"
                files = licence_files(folder, p.get("license_file"))
                if key in PACKAGE_TEXTS:
                    files += [LICENCES / name for name in PACKAGE_TEXTS[key]]
                found[key] = Package("rust", p["name"], p["version"], p.get("license") or "see its licence file", home, files)
            found[key].systems.add(system)
    bare = sorted(key for key, p in found.items() if not p.files)
    if bare:
        raise Failed(f"no licence text for {', '.join(bare)}: add it from the package's repository to scripts/licences and PACKAGE_TEXTS")
    stale = sorted(set(PACKAGE_TEXTS) - set(found))
    if stale:
        raise Failed(f"PACKAGE_TEXTS names {', '.join(stale)}, which the program no longer links: check the new version's texts")
    return sorted(found.values(), key=lambda p: (p.name.lower(), p.version))


def javascript_packages() -> list[Package]:
    lock = json.loads((ROOT / "app" / "package-lock.json").read_text(encoding="utf-8"))
    found = []
    for where, entry in lock["packages"].items():
        if not where.startswith("node_modules/") or entry.get("dev") or entry.get("devOptional"):
            continue
        folder = ROOT / "app" / where
        if not folder.is_dir():
            raise Failed(f"app/{where} is missing: run `npm ci` in app first")
        manifest = json.loads((folder / "package.json").read_text(encoding="utf-8"))
        name = where.rsplit("node_modules/", 1)[1]
        repository = manifest.get("repository")
        if isinstance(repository, dict):
            repository = repository.get("url")
        home = manifest.get("homepage") or repository or f"https://www.npmjs.com/package/{name}"
        found.append(Package("javascript", name, entry["version"], entry.get("license") or manifest.get("license") or "see its licence file", home, licence_files(folder)))
    return sorted(found, key=lambda p: p.name.lower())


class Text(HTMLParser):
    """HTML to plain text: blocks on lines of their own, list items as dashes."""

    BLOCKS = {"p", "div", "h1", "h2", "h3", "h4", "ul", "ol", "pre", "br", "tr", "table", "section"}

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self.skip = 0

    def handle_starttag(self, tag: str, attrs) -> None:
        if tag in ("head", "style", "script"):
            self.skip += 1
        elif tag == "li":
            self.parts.append("\n- ")
        elif tag in self.BLOCKS:
            self.parts.append("\n")

    def handle_endtag(self, tag: str) -> None:
        if tag in ("head", "style", "script"):
            self.skip -= 1
        elif tag in self.BLOCKS or tag == "li":
            self.parts.append("\n")

    def handle_data(self, data: str) -> None:
        if not self.skip:
            self.parts.append(data)


def standard_library() -> tuple[str, str]:
    version = run(["rustc", "--version"]).strip()
    sysroot = Path(run(["rustc", "--print", "sysroot"]).strip())
    page = sysroot / "share" / "doc" / "rust" / "COPYRIGHT-library.html"
    if not page.is_file():
        raise Failed(f"{page} is missing: the toolchain's documentation component holds it")
    parser = Text()
    parser.feed(page.read_text(encoding="utf-8"))
    lines = [line.rstrip() for line in "".join(parser.parts).split("\n")]
    text = re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip("\n") + "\n"
    return version, text


def notices() -> str:
    rust = rust_packages()
    script = javascript_packages()
    version, library = standard_library()
    both = set(TARGETS.values())

    out: list[str] = []
    out.append("Third party notices for 3D to CGF\n")
    out.append(
        "3D to CGF is licensed under the Apache License, Version 2.0 (LICENSE); its copyright line and\n"
        "attributions are in NOTICE. The program, 3dtocgf, is built from the code and packages below,\n"
        "each under its own licence, whose texts follow. The Rust packages are those linked into the\n"
        "program for Windows and Linux on x86-64, from Cargo.lock; one linked for one system only says\n"
        "which. The JavaScript packages are those built into the window's page, from\n"
        "app/package-lock.json. `3dtocgf notices` prints NOTICE, LICENSE and this file.\n"
        "This file is made by scripts/notices.py.\n"
    )

    texts: dict[str, tuple[str, list[str]]] = {}

    def add_text(path: Path, user: str, title: str) -> str:
        body = text_of(path)
        digest = hashlib.sha256(body.encode()).hexdigest()[:12]
        if digest not in texts:
            texts[digest] = (body, [title])
        if user not in texts[digest][1][1:]:
            texts[digest][1].append(user)
        return digest

    out.append("\n== Code in this repository from other projects ==\n")
    for what, home, licence in IN_REPOSITORY:
        digest = add_text(ROOT / licence, what, f"{licence}")
        out.append(f"\n{what} ({home}), MIT licence: text [{digest}].\n")

    out.append(f"\n== Rust packages ({len(rust)}) ==\n\n")
    for p in rust:
        refs = [add_text(f, p.label, f"{p.name}: {f.name}") for f in p.files]
        only = "" if p.systems == both else f" ({' and '.join(sorted(p.systems))} only)"
        out.append(f"{p.label}{only}: {p.licence}, {p.home}; texts [{', '.join(refs)}]\n")

    out.append(f"\n== JavaScript packages in the window's page ({len(script)}) ==\n\n")
    for p in script:
        if not p.files:
            raise Failed(f"no licence text in app/node_modules/{p.name}")
        refs = [add_text(f, p.label, f"{p.name}: {f.name}") for f in p.files]
        out.append(f"{p.label}: {p.licence}, {p.home}; texts [{', '.join(refs)}]\n")

    out.append(f"\n== Licence and notice texts ({len(texts)}) ==\n")
    for digest, (body, names) in texts.items():
        title, users = names[0], names[1:]
        out.append(f"\n---- [{digest}] {title}, for {', '.join(users)} ----\n\n{body}")

    out.append(f"\n== The Rust standard library ({version}) ==\n\n{library}")
    return "".join(out)


def main() -> int:
    if len(sys.argv) != 2 or sys.argv[1] not in ("write", "check"):
        print(__doc__, file=sys.stderr)
        return 2
    try:
        made = notices()
    except Failed as e:
        print(f"notices: {e}", file=sys.stderr)
        return 1
    if sys.argv[1] == "write":
        OUT.write_text(made, encoding="utf-8", newline="\n")
        print(f"wrote {OUT.name}: {len(made.encode()):,} bytes")
        return 0
    current = OUT.read_text(encoding="utf-8") if OUT.is_file() else ""
    if current != made:
        print(f"{OUT.name} is not current: run `python scripts/notices.py write` with the release toolchain", file=sys.stderr)
        return 1
    print(f"{OUT.name} is current")
    return 0


if __name__ == "__main__":
    sys.exit(main())
