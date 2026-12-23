"""Exercise the release layout with small fixtures instead of cross-compiling."""
import contextlib
import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from scripts import package


TARGETS = {
    "x86_64-apple-darwin": "darwin_amd64.tar.gz",
    "aarch64-apple-darwin": "darwin_arm64.tar.gz",
    "x86_64-unknown-linux-gnu": "linux_amd64.tar.gz",
    "aarch64-unknown-linux-gnu": "linux_arm64.tar.gz",
    "x86_64-pc-windows-msvc": "windows_amd64.zip",
    "aarch64-pc-windows-msvc": "windows_arm64.zip",
}


class PackageTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.source = root / "packages"
        self.dist = root / "dist"
        self.manifest = ""
        meta = {"packages": [{"id": "root", "version": "1.2.3"}],
                "resolve": {"root": "root", "nodes": [{"id": "root", "deps": []}]}}
        notice = root / "notice"
        notice.write_text("fixture notice", encoding="utf-8")
        with patch.object(package, "command", return_value=json.dumps(meta)), \
                contextlib.redirect_stdout(io.StringIO()):
            for target, suffix in TARGETS.items():
                folder = self.source / f"pagacode-{target}"
                binary = root / ("pagacode.exe" if suffix.endswith(".zip") else "pagacode")
                binary.write_bytes(target.encode())
                package.package(target, binary, folder, [notice])
                archive = folder / f"pagacode_v1.2.3_{suffix}"
                digest = hashlib.sha256(archive.read_bytes()).hexdigest()
                self.manifest += f"{digest}  {archive.name}\n"

    def test_six_packages_and_one_manifest(self):
        package.collect(self.source, "v1.2.3", self.dist)
        self.assertEqual((self.dist / "checksums.txt").read_bytes(), self.manifest.encode())
        self.assertEqual(len(list(self.dist.iterdir())), 7)
        for target, suffix in TARGETS.items():
            archive = self.dist / f"pagacode_v1.2.3_{suffix}"
            base = archive.name.split(".tar.gz")[0].removesuffix(".zip")
            files = {"README.md", "CHANGELOG.md", "LICENSE", "THIRD-PARTY-NOTICES.txt",
                     "docs/protocol.md", "docs/validation.md"}
            if archive.suffix == ".zip":
                files.update({"pagacode.exe", "Enable-SSH.cmd"})
                with zipfile.ZipFile(archive) as z:
                    self.assertCountEqual(z.namelist(), [f"{base}/{n}" for n in files])
                    self.assertEqual(z.read(f"{base}/pagacode.exe"), target.encode())
                    self.assertIn(b"pagacode.exe", z.read(f"{base}/Enable-SSH.cmd"))
            else:
                files.add("pagacode")
                with tarfile.open(archive) as t:
                    self.assertCountEqual(t.getnames(), [f"{base}/{n}" for n in files])
                    self.assertEqual(t.extractfile(f"{base}/pagacode").read(), target.encode())
                    self.assertEqual(t.getmember(f"{base}/pagacode").mode, 0o755)

    def test_rejects_wrong_version_missing_target_extra_file_or_damaged_package(self):
        folder = self.source / "pagacode-aarch64-pc-windows-msvc"
        extra = folder / "old.sha256"
        with self.assertRaises(ValueError):
            package.collect(self.source, "v1.2.30", self.dist)
        extra.touch()
        with self.assertRaises(ValueError):
            package.collect(self.source, "v1.2.3", self.dist)
        extra.unlink()
        next(folder.glob("*.zip")).write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            package.collect(self.source, "v1.2.3", self.dist)
        folder.rename(self.source.parent / "missing")
        with self.assertRaises(ValueError):
            package.collect(self.source, "v1.2.3", self.dist)
        self.assertFalse(self.dist.exists())
