"""Package an already built helper, documentation and dependency notices."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "x86_64-apple-darwin": "darwin_amd64",
    "aarch64-apple-darwin": "darwin_arm64",
    "x86_64-unknown-linux-gnu": "linux_amd64",
    "aarch64-unknown-linux-gnu": "linux_arm64",
    "x86_64-pc-windows-msvc": "windows_amd64",
    "aarch64-pc-windows-msvc": "windows_arm64",
}


def archive_name(tag, target):
    # Keep locally cross-compiled MinGW packages under the same platform name.
    if target == "x86_64-pc-windows-gnu":
        target = "x86_64-pc-windows-msvc"
    if target not in TARGETS or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError(f"unsupported release tag or target: {tag} {target}")
    extension = "zip" if "-windows-" in target else "tar.gz"
    return f"pagacode_{tag}_{TARGETS[target]}.{extension}"


def checksum(path):
    return f"{sha256(path.read_bytes()).hexdigest()}  {path.name}\n"


def collect(source, tag, out):
    """Verify the six independent build artifacts before assembling a release."""
    if set(source.iterdir()) != {source / f"pagacode-{target}" for target in TARGETS}:
        raise ValueError("unexpected or missing release targets")
    archives = []
    for target in TARGETS:
        folder = source / f"pagacode-{target}"
        archive = folder / archive_name(tag, target)
        manifest = folder / "checksums.txt"
        if set(folder.iterdir()) != {archive, manifest}:
            raise ValueError(f"unexpected files for {target}")
        if manifest.read_text(encoding="utf-8") != checksum(archive):
            raise ValueError(f"invalid checksum for {archive.name}")
        archives.append(archive)
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        raise ValueError(f"release output directory is not empty: {out}")
    for archive in archives:
        shutil.copyfile(archive, out / archive.name)
    (out / "checksums.txt").write_bytes("".join(checksum(p) for p in archives).encode())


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
    if exe.name != name:
        raise ValueError("check the target triple and binary name")
    meta = json.loads(command("cargo", "metadata", "--locked", "--offline",
                              "--format-version", "1", "--filter-platform", target))
    version = next(p["version"] for p in meta["packages"]
                   if p["id"] == meta["resolve"]["root"])
    tag = f"v{version}"
    artifact = out / archive_name(tag, target)
    base = artifact.name.removesuffix(".tar.gz").removesuffix(".zip")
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
        with zipfile.ZipFile(artifact, "w", zipfile.ZIP_DEFLATED) as zip_file:
            for filename, data in members.items():
                zip_file.writestr(f"{base}/{filename}", data)
        with zipfile.ZipFile(artifact) as check:
            for filename, data in members.items():
                if check.read(f"{base}/{filename}") != data:
                    raise RuntimeError(filename)
    else:
        with tarfile.open(artifact, "w:gz") as archive:
            for filename, data in members.items():
                entry = tarfile.TarInfo(f"{base}/{filename}")
                entry.mode = 0o755 if filename == name else 0o644
                entry.size = len(data)
                archive.addfile(entry, io.BytesIO(data))
        with tarfile.open(artifact) as check:
            for filename, data in members.items():
                if check.extractfile(f"{base}/{filename}").read() != data:
                    raise RuntimeError(filename)
    packages = (out / archive_name(tag, t) for t in TARGETS)
    lines = "".join(checksum(p) for p in packages if p.is_file())
    (out / "checksums.txt").write_bytes(lines.encode())
    print(lines, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Rust target triple (defaults to this host)")
    parser.add_argument("--bin", type=Path, help="path to the matching release binary")
    parser.add_argument("--notice", type=Path, action="append", default=[],
                        help="append a UTF-8 runtime notice, repeat for multiple files")
    parser.add_argument("--out", type=Path, default=ROOT / "target" / "artifacts")
    parser.add_argument("--collect", type=Path, help="directory of downloaded build artifacts")
    parser.add_argument("--tag", help="release tag expected by --collect, e.g. v0.1.2")
    args = parser.parse_args()
    if args.collect is not None:
        if not args.tag or args.target or args.bin or args.notice:
            parser.error("--collect requires --tag and only accepts --out")
        collect(args.collect, args.tag, args.out)
        raise SystemExit(0)
    if args.tag:
        parser.error("--tag requires --collect")
    triple = args.target or next(line.split()[1] for line in command("rustc", "-vV").splitlines()
                                 if line.startswith("host: "))
    binary = "pagacode.exe" if "-windows-" in triple else "pagacode"
    package(triple, args.bin or ROOT / "target" / "release" / binary, args.out, args.notice)
