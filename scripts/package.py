"""Package an already built helper, documentation and dependency notices."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True)


def notices(meta, extra):
    for source in extra:
        yield f'\n{"="*78}\n{source.name}\n'
        yield source.read_text(encoding="utf-8") + "\n"
    packages = {p["id"]: p for p in meta["packages"]}
    graph = {n["id"]: n["deps"] for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    todo = [root]
    needed = set()
    while todo:
        for dep in graph[todo.pop()]:
            if dep["pkg"] in needed or not any(
                    item["kind"] != "dev" for item in dep["dep_kinds"]):
                continue
            needed.add(dep["pkg"])
            todo.append(dep["pkg"])
    for ident in sorted(needed):
        pkg = packages[ident]
        ref = f'{pkg["name"]} {pkg["version"]}'
        yield f'\n{"="*78}\n{ref}\n{pkg["license"] or ""}\n'
        yield f'https://crates.io/crates/{pkg["name"]}/{pkg["version"]}\n'
        directory = Path(pkg["manifest_path"]).parent
        for source in sorted(directory.iterdir()):
            if source.is_file() and source.name.upper().startswith(
                    ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")):
                yield f"\n{source.name}\n{source.read_text(encoding='utf-8', errors='replace')}\n"


def package(target, exe, out, extra_notices=()):
    windows = "-windows-" in target
    name = "pagacode.exe" if windows else "pagacode"
    if not re.fullmatch(r"[a-zA-Z0-9._-]+", target) or exe.name != name:
        raise ValueError("check the target triple and binary name")
    meta = json.loads(command("cargo", "metadata", "--locked", "--offline",
                              "--format-version", "1", "--filter-platform", target))
    version = next(p["version"] for p in meta["packages"]
                   if p["id"] == meta["resolve"]["root"])
    base = f"PagaCode-{version}-{target}"
    members = {
        name: exe.read_bytes(),
        "README.md": (ROOT / "README.md").read_bytes(),
        "CHANGELOG.md": (ROOT / "CHANGELOG.md").read_bytes(),
        "docs/protocol.md": (ROOT / "docs/protocol.md").read_bytes(),
        "docs/validation.md": (ROOT / "docs/validation.md").read_bytes(),
        "LICENSE": (ROOT / "LICENSE").read_bytes(),
        "THIRD-PARTY-NOTICES.txt": "".join(notices(meta, extra_notices)).encode(),
    }
    out.mkdir(parents=True, exist_ok=True)
    if windows:
        members["Enable-SSH.cmd"] = (ROOT / "scripts/Enable-SSH.cmd").read_text(
            encoding="ascii").replace("\n", "\r\n").encode("ascii")
        artifact = out / f"{base}.zip"
        with zipfile.ZipFile(artifact, "w", zipfile.ZIP_DEFLATED) as zip_file:
            for filename, data in members.items():
                zip_file.writestr(filename, data)
        with zipfile.ZipFile(artifact) as check:
            for filename, data in members.items():
                if check.read(filename) != data:
                    raise RuntimeError(filename)
    else:
        artifact = out / f"{base}.tar.gz"
        with tarfile.open(artifact, "w:gz") as archive:
            for filename, data in members.items():
                entry = tarfile.TarInfo(filename)
                entry.mode = 0o755 if filename == name else 0o644
                entry.size = len(data)
                archive.addfile(entry, io.BytesIO(data))
        with tarfile.open(artifact) as check:
            for filename, data in members.items():
                if check.extractfile(filename).read() != data:
                    raise RuntimeError(filename)
    line = f"{sha256(artifact.read_bytes()).hexdigest()}  {artifact.name}\n"
    artifact.with_name(artifact.name + ".sha256").write_bytes(line.encode())
    print(line, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Rust target triple (defaults to this host)")
    parser.add_argument("--bin", type=Path, help="path to the matching release binary")
    parser.add_argument("--notice", type=Path, action="append", default=[],
                        help="append a UTF-8 runtime notice, repeat for multiple files")
    parser.add_argument("--out", type=Path, default=ROOT / "target" / "artifacts")
    args = parser.parse_args()
    triple = args.target or next(line.split()[1] for line in command("rustc", "-vV").splitlines()
                                 if line.startswith("host: "))
    binary = "pagacode.exe" if "-windows-" in triple else "pagacode"
    package(triple, args.bin or ROOT / "target" / "release" / binary, args.out, args.notice)
