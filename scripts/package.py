#!/usr/bin/env python3
"""Package native release binaries and documentation. Requires Python 3.11+."""

from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import stat
import sys
import tarfile
import tempfile
import tomllib
import zipfile


REPO = Path(__file__).resolve().parents[1]


def copy_file(source: Path, destination: Path, *, executable: bool = False) -> None:
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, destination)
    destination.chmod(0o755 if executable else 0o644)


def mac_bundle_version(version: str) -> str:
    return re.split(r"[-+]", version, maxsplit=1)[0]


def verify_license_inventory(license_inventory: Path, system: str, architecture: str) -> None:
    if not license_inventory.is_file():
        raise FileNotFoundError(
            f"Missing {license_inventory}; run scripts/collect_licenses.py first"
        )
    text = license_inventory.read_text(encoding="utf-8")
    if "[MISSING LICENSE TEXT:" in text:
        raise ValueError(
            "Dependency license collection is incomplete; resolve the reported packages before packaging"
        )
    header = text.split(f"\n{'=' * 78}\n", 1)[0]
    match = re.search(r"^Target platform:[ \t]*(.*)$", header, re.MULTILINE)
    target = match.group(1).strip() if match else ""
    expected_os = {"windows": "windows", "macos": "darwin", "linux": "linux"}[system]
    parts = target.split("-") if target else []
    if (
        not target
        or target.lower() == "unspecified"
        or parts[0] != architecture
        or expected_os not in parts[1:]
    ):
        raise ValueError(
            f"License inventory target {target or 'missing'!r} does not match package target "
            f"{system}/{architecture}; rerun scripts/collect_licenses.py --target <triple>"
        )


def write_tar_gz(archive: Path, root: Path, package_name: str, executable_arcnames: set[str]) -> None:
    def normalize(tarinfo: tarfile.TarInfo) -> tarfile.TarInfo:
        arcname = tarinfo.name.lstrip("./")
        if tarinfo.isdir():
            tarinfo.mode = 0o755
        elif arcname in executable_arcnames:
            tarinfo.mode = 0o755
        else:
            tarinfo.mode = 0o644
        return tarinfo

    with tarfile.open(archive, "w:gz") as target:
        target.add(root, arcname=package_name, recursive=False, filter=normalize)
        for path in sorted(root.rglob("*")):
            arcname = path.relative_to(root.parent).as_posix()
            target.add(path, arcname=arcname, recursive=False, filter=normalize)


def write_zip(archive: Path, root: Path, executable_arcnames: set[str], *, unix_modes: bool) -> None:
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as target:
        for path in sorted(root.rglob("*")):
            arcname = path.relative_to(root.parent).as_posix()
            info = zipfile.ZipInfo.from_file(path, arcname=arcname)
            if unix_modes:
                info.create_system = 3
                if path.is_dir():
                    info.external_attr = ((stat.S_IFDIR | 0o755) << 16) | 0x10
                else:
                    mode = 0o755 if arcname in executable_arcnames else 0o644
                    info.external_attr = (stat.S_IFREG | mode) << 16
            if path.is_dir():
                info.compress_type = zipfile.ZIP_STORED
                target.writestr(info, b"", compress_type=zipfile.ZIP_STORED)
            else:
                info.compress_type = zipfile.ZIP_DEFLATED
                target.writestr(
                    info,
                    path.read_bytes(),
                    compress_type=zipfile.ZIP_DEFLATED,
                    compresslevel=target.compresslevel,
                )


def package(
    system: str,
    architecture: str,
    binary_dir: Path,
    output: Path,
    license_inventory: Path | None = None,
    *,
    repo: Path | None = None,
) -> Path:
    repo = REPO if repo is None else repo
    with (repo / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["workspace"]["package"]["version"]
    if os.environ.get("GITHUB_REF_TYPE") == "tag":
        expected = f"v{version}"
        if os.environ.get("GITHUB_REF_NAME") != expected:
            raise ValueError(f"Tag must match Cargo.toml version: expected {expected}")

    suffix = ".exe" if system == "windows" else ""
    binaries = [f"sean-toolbox{suffix}", f"sean-toolbox-ui{suffix}"]
    for binary in binaries:
        if not (binary_dir / binary).is_file():
            raise FileNotFoundError(f"Missing {binary_dir / binary}; build both release binaries first")
    if system == "windows" and (binary_dir / "sean-toolbox-kvm-service.exe").is_file():
        binaries.append("sean-toolbox-kvm-service.exe")
    if (binary_dir / f"sean-toolbox-statusline{suffix}").is_file():
        binaries.append(f"sean-toolbox-statusline{suffix}")
    inventory = (repo / "target/THIRD_PARTY_LICENSES.txt") if license_inventory is None else license_inventory
    verify_license_inventory(inventory, system, architecture)

    package_name = f"sean-toolbox-{version}-{system}-{architecture}"
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".package-", dir=output) as temporary:
        root = Path(temporary) / package_name
        root.mkdir()
        for document in ("README.md", "LICENSE", "THIRD_PARTY_NOTICES.md"):
            copy_file(repo / document, root / document)
        copy_file(repo / "crates/toolbox-projects/LICENSE.recentry", root / "LICENSE.recentry")
        for document in ("USAGE.md", "VALIDATION.md"):
            copy_file(repo / "docs" / document, root / "docs" / document)
        shutil.copytree(repo / "docs/images", root / "docs/images")
        copy_file(inventory, root / "THIRD_PARTY_LICENSES.txt")
        if (repo / "licenses").is_dir():
            shutil.copytree(repo / "licenses", root / "licenses")

        if system == "macos":
            app = root / "Sean Toolbox.app"
            binary_target = app / "Contents/MacOS"
            with (repo / "packaging/macos/Info.plist").open("rb") as source:
                info = plistlib.load(source)
            bundle_version = mac_bundle_version(version)
            info["CFBundleShortVersionString"] = bundle_version
            info["CFBundleVersion"] = bundle_version
            info["SeanToolboxVersion"] = version
            (app / "Contents").mkdir(parents=True)
            with (app / "Contents/Info.plist").open("wb") as target:
                plistlib.dump(info, target, sort_keys=False)
            copy_file(repo / "packaging/icons/sean-toolbox.icns", app / "Contents/Resources/sean-toolbox.icns")
            copy_file(repo / "packaging/macos/README.md", root / "INSTALL.md")
        elif system == "linux":
            binary_target = root / "bin"
            copy_file(repo / "packaging/linux/sean-toolbox.desktop", root / "share/applications/sean-toolbox.desktop")
            copy_file(repo / "packaging/sean-toolbox.svg", root / "share/icons/hicolor/scalable/apps/sean-toolbox.svg")
            copy_file(repo / "packaging/icons/sean-toolbox.png", root / "share/icons/hicolor/256x256/apps/sean-toolbox.png")
            copy_file(repo / "packaging/linux/README.md", root / "INSTALL.md")
        else:
            binary_target = root
            copy_file(repo / "packaging/windows/README.md", root / "INSTALL.md")
        executable_arcnames: set[str] = set()
        for binary in binaries:
            destination = binary_target / binary
            copy_file(binary_dir / binary, destination, executable=True)
            executable_arcnames.add(destination.relative_to(root.parent).as_posix())

        if system == "linux":
            archive = output / f"{package_name}.tar.gz"
            write_tar_gz(archive, root, package_name, executable_arcnames)
        else:
            archive = output / f"{package_name}.zip"
            write_zip(archive, root, executable_arcnames, unix_modes=(system == "macos"))

    with archive.open("rb") as content:
        digest = hashlib.file_digest(content, "sha256").hexdigest()
    archive.with_name(archive.name + ".sha256").write_text(f"{digest}  {archive.name}\n", encoding="utf-8")
    return archive


def main() -> int:
    system = {"Windows": "windows", "Darwin": "macos", "Linux": "linux"}.get(platform.system())
    architecture = {"AMD64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}.get(platform.machine())
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=("windows", "macos", "linux"), default=system)
    parser.add_argument("--arch", choices=("x86_64", "aarch64"), default=architecture)
    parser.add_argument("--binary-dir", type=Path, default=REPO / "target/release")
    parser.add_argument("--out-dir", type=Path, default=REPO / "dist")
    parser.add_argument("--licenses", type=Path, default=REPO / "target/THIRD_PARTY_LICENSES.txt")
    arguments = parser.parse_args()
    if arguments.platform is None or arguments.arch is None:
        parser.error("Specify --platform and --arch for this build")
    try:
        archive = package(
            arguments.platform,
            arguments.arch,
            arguments.binary_dir.resolve(),
            arguments.out_dir.resolve(),
            arguments.licenses.resolve(),
        )
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"Packaging failed: {error}\n")
    print(archive)
    return 0


if __name__ == "__main__":
    sys.exit(main())
