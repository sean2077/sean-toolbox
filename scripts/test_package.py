"""Packaging and translation helper tests without mutating the repository."""

from __future__ import annotations

import hashlib
from pathlib import Path
import plistlib
import stat
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import package
import translations


def make_fixture_repo(root: Path, version: str = "0.4.0") -> None:
    (root / "Cargo.toml").write_text(
        f'[workspace.package]\nversion = "{version}"\n',
        encoding="utf-8",
    )
    for name in ("README.md", "LICENSE", "THIRD_PARTY_NOTICES.md"):
        (root / name).write_text(f"{name} fixture content\n" * 20, encoding="utf-8")
    (root / "crates/toolbox-projects").mkdir(parents=True)
    (root / "crates/toolbox-projects/LICENSE.recentry").write_text("MIT Recentry\n", encoding="utf-8")
    (root / "docs/images").mkdir(parents=True)
    (root / "docs/USAGE.md").write_text("# Usage\n", encoding="utf-8")
    (root / "docs/VALIDATION.md").write_text("# Validation\n", encoding="utf-8")
    (root / "docs/images/example.png").write_bytes(b"\x89PNG\r\n\x1a\nfixture")
    (root / "licenses/dependencies").mkdir(parents=True)
    (root / "licenses/Slint-Royalty-free-2.0.md").write_text("Slint license\n", encoding="utf-8")
    (root / "packaging/icons").mkdir(parents=True)
    (root / "packaging/icons/sean-toolbox.icns").write_bytes(b"icnsfixture")
    (root / "packaging/icons/sean-toolbox.png").write_bytes(b"\x89PNG\r\n\x1a\nicon")
    (root / "packaging/sean-toolbox.svg").write_text("<svg/>", encoding="utf-8")
    (root / "packaging/macos").mkdir(parents=True)
    with (root / "packaging/macos/Info.plist").open("wb") as handle:
        plistlib.dump(
            {
                "CFBundleIdentifier": "com.sean2077.toolbox",
                "CFBundleExecutable": "sean-toolbox",
                "CFBundleShortVersionString": "0.1.0",
                "CFBundleVersion": "0.1.0",
            },
            handle,
            sort_keys=False,
        )
    (root / "packaging/macos/README.md").write_text("# macOS install\n", encoding="utf-8")
    (root / "packaging/linux").mkdir(parents=True)
    (root / "packaging/linux/sean-toolbox.desktop").write_text("[Desktop Entry]\n", encoding="utf-8")
    (root / "packaging/linux/README.md").write_text("# Linux install\n", encoding="utf-8")
    (root / "packaging/windows").mkdir(parents=True)
    (root / "packaging/windows/README.md").write_text("# Windows install\n", encoding="utf-8")


def write_binaries(binary_dir: Path, *, windows: bool = False) -> None:
    binary_dir.mkdir(parents=True, exist_ok=True)
    suffix = ".exe" if windows else ""
    for name in (f"sean-toolbox{suffix}", f"sean-toolbox-ui{suffix}"):
        path = binary_dir / name
        path.write_bytes(b"binary payload " * 16)
        path.chmod(0o644)


def write_licenses(path: Path, target: str, extra: str = "") -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        "Sean Toolbox — dependency license texts\n"
        "Collected from the local Cargo cache with --locked --offline.\n"
        f"Target platform: {target}\n"
        f"{extra}",
        encoding="utf-8",
    )


class PackageTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="sean-toolbox-package-test-")
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name)
        self.repo = self.base / "repo"
        self.repo.mkdir()
        self.binaries = self.base / "bin"
        self.output = self.base / "dist"

    def test_mac_bundle_version_strips_prerelease_and_build_metadata(self) -> None:
        cases = {
            "0.4.0": "0.4.0",
            "0.4.0-beta.1": "0.4.0",
            "0.4.0+build.42": "0.4.0",
            "1.2.3-rc.1+20261219": "1.2.3",
        }
        for raw, expected in cases.items():
            with self.subTest(version=raw):
                self.assertEqual(package.mac_bundle_version(raw), expected)

    def test_verify_license_inventory_target_and_completeness_checks(self) -> None:
        missing = self.base / "missing.txt"
        with self.assertRaisesRegex(FileNotFoundError, "collect_licenses.py"):
            package.verify_license_inventory(missing, "linux", "x86_64")

        incomplete = self.base / "incomplete.txt"
        write_licenses(incomplete, "x86_64-unknown-linux-gnu", "[MISSING LICENSE TEXT: foo]\n")
        with self.assertRaisesRegex(ValueError, "incomplete"):
            package.verify_license_inventory(incomplete, "linux", "x86_64")

        for target, system, arch in (
            ("x86_64-unknown-linux-gnu", "linux", "x86_64"),
            ("aarch64-unknown-linux-musl", "linux", "aarch64"),
            ("x86_64-pc-windows-msvc", "windows", "x86_64"),
            ("x86_64-pc-windows-gnu", "windows", "x86_64"),
            ("aarch64-apple-darwin", "macos", "aarch64"),
            ("x86_64-apple-darwin", "macos", "x86_64"),
        ):
            with self.subTest(valid=(target, system, arch)):
                inventory = self.base / f"valid-{target}.txt"
                write_licenses(inventory, target)
                package.verify_license_inventory(inventory, system, arch)

        for target, system, arch in (
            ("x86_64-unknown-linux-gnu", "windows", "x86_64"),
            ("x86_64-unknown-linux-gnu", "macos", "x86_64"),
            ("x86_64-unknown-linux-gnu", "linux", "aarch64"),
            ("aarch64-apple-darwin", "macos", "x86_64"),
            ("unspecified", "linux", "x86_64"),
            ("", "linux", "x86_64"),
        ):
            with self.subTest(invalid=(target, system, arch)):
                inventory = self.base / f"invalid-{target or 'empty'}-{system}-{arch}.txt"
                write_licenses(inventory, target)
                with self.assertRaisesRegex(ValueError, "does not match package target"):
                    package.verify_license_inventory(inventory, system, arch)

        blank_then_triple = self.base / "blank-then-triple.txt"
        blank_then_triple.write_text(
            "Sean Toolbox — dependency license texts\n"
            "Target platform:   \n"
            "x86_64-unknown-linux-gnu\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "missing"):
            package.verify_license_inventory(blank_then_triple, "linux", "x86_64")

        body_spoof = self.base / "body-spoof.txt"
        body_spoof.write_text(
            "Sean Toolbox — dependency license texts\n"
            "No target header here.\n"
            f"\n{'=' * 78}\n"
            "some-crate 1.0.0\n"
            "Target platform: x86_64-unknown-linux-gnu\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "missing"):
            package.verify_license_inventory(body_spoof, "linux", "x86_64")

    def test_macos_package_strips_build_metadata_and_forces_unix_exec_bits(self) -> None:
        make_fixture_repo(self.repo, version="0.4.0+build.7")
        write_binaries(self.binaries)
        licenses = self.base / "custom-macos-licenses.txt"
        write_licenses(licenses, "aarch64-apple-darwin")

        # Simulate cross-packaging from a host (e.g., Windows) where chmod(0o755)
        # does not set Unix execute bits on staged files.
        original_copy_file = package.copy_file

        def copy_without_exec(source: Path, destination: Path, *, executable: bool = False) -> None:
            original_copy_file(source, destination, executable=False)

        with patch.object(package, "copy_file", side_effect=copy_without_exec):
            archive = package.package(
                "macos",
                "aarch64",
                self.binaries,
                self.output,
                licenses,
                repo=self.repo,
            )

        self.assertEqual(archive.name, "sean-toolbox-0.4.0+build.7-macos-aarch64.zip")
        sha_text = archive.with_name(archive.name + ".sha256").read_text(encoding="utf-8")
        expected_digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.assertEqual(sha_text, f"{expected_digest}  {archive.name}\n")

        prefix = "sean-toolbox-0.4.0+build.7-macos-aarch64"
        with zipfile.ZipFile(archive, "r") as zf:
            plist_data = plistlib.loads(zf.read(f"{prefix}/Sean Toolbox.app/Contents/Info.plist"))
            self.assertEqual(plist_data["CFBundleShortVersionString"], "0.4.0")
            self.assertEqual(plist_data["CFBundleVersion"], "0.4.0")
            self.assertEqual(plist_data["SeanToolboxVersion"], "0.4.0+build.7")

            for binary in ("sean-toolbox", "sean-toolbox-ui"):
                info = zf.getinfo(f"{prefix}/Sean Toolbox.app/Contents/MacOS/{binary}")
                self.assertEqual(info.create_system, 3)
                self.assertEqual(stat.S_IMODE(info.external_attr >> 16), 0o755)
                self.assertEqual(info.compress_type, zipfile.ZIP_DEFLATED)

            readme = zf.getinfo(f"{prefix}/README.md")
            self.assertEqual(readme.create_system, 3)
            self.assertEqual(stat.S_IMODE(readme.external_attr >> 16), 0o644)
            self.assertEqual(readme.compress_type, zipfile.ZIP_DEFLATED)

            app_dir = zf.getinfo(f"{prefix}/Sean Toolbox.app/")
            self.assertEqual(app_dir.create_system, 3)
            self.assertEqual(stat.S_IMODE(app_dir.external_attr >> 16), 0o755)
            self.assertEqual(app_dir.compress_type, zipfile.ZIP_STORED)

    def test_linux_tar_sets_explicit_modes_and_uses_custom_licenses(self) -> None:
        make_fixture_repo(self.repo, version="0.4.0")
        write_binaries(self.binaries)
        licenses = self.base / "custom-linux-licenses.txt"
        write_licenses(licenses, "x86_64-unknown-linux-gnu", "Linux custom inventory\n")

        original_copy_file = package.copy_file

        def copy_without_exec(source: Path, destination: Path, *, executable: bool = False) -> None:
            original_copy_file(source, destination, executable=False)

        with patch.object(package, "copy_file", side_effect=copy_without_exec):
            archive = package.package(
                "linux",
                "x86_64",
                self.binaries,
                self.output,
                licenses,
                repo=self.repo,
            )

        self.assertEqual(archive.name, "sean-toolbox-0.4.0-linux-x86_64.tar.gz")
        prefix = "sean-toolbox-0.4.0-linux-x86_64"
        with tarfile.open(archive, "r:gz") as tf:
            members = {m.name: m for m in tf.getmembers()}
            for binary in ("sean-toolbox", "sean-toolbox-ui"):
                self.assertEqual(members[f"{prefix}/bin/{binary}"].mode, 0o755)
            self.assertEqual(members[f"{prefix}/README.md"].mode, 0o644)
            self.assertEqual(members[f"{prefix}/THIRD_PARTY_LICENSES.txt"].mode, 0o644)
            self.assertEqual(members[prefix].mode, 0o755)
            self.assertEqual(members[f"{prefix}/bin"].mode, 0o755)
            extracted = tf.extractfile(f"{prefix}/THIRD_PARTY_LICENSES.txt")
            assert extracted is not None
            self.assertIn("Linux custom inventory", extracted.read().decode("utf-8"))

    def test_windows_zip_and_cli_licenses_flag(self) -> None:
        make_fixture_repo(self.repo, version="9.9.9-fixture")
        write_binaries(self.binaries, windows=True)
        licenses = self.base / "win-licenses.txt"
        write_licenses(licenses, "x86_64-pc-windows-msvc")

        argv = [
            "package.py",
            "--platform",
            "windows",
            "--arch",
            "x86_64",
            "--binary-dir",
            str(self.binaries),
            "--out-dir",
            str(self.output),
            "--licenses",
            str(licenses),
        ]
        with patch.object(package, "REPO", self.repo), patch.object(sys, "argv", argv):
            with patch("builtins.print"):
                self.assertEqual(package.main(), 0)

        archive = self.output / "sean-toolbox-9.9.9-fixture-windows-x86_64.zip"
        self.assertTrue(archive.is_file())
        with zipfile.ZipFile(archive, "r") as zf:
            names = set(zf.namelist())
            prefix = "sean-toolbox-9.9.9-fixture-windows-x86_64"
            self.assertIn(f"{prefix}/sean-toolbox.exe", names)
            self.assertIn(f"{prefix}/sean-toolbox-ui.exe", names)
            self.assertIn(f"{prefix}/INSTALL.md", names)
            self.assertIn(f"{prefix}/THIRD_PARTY_LICENSES.txt", names)
            self.assertIn(
                "README.md fixture content",
                zf.read(f"{prefix}/README.md").decode("utf-8"),
            )

    def test_write_zip_applies_compresslevel_9(self) -> None:
        staging = self.base / "compress-root" / "pkg"
        staging.mkdir(parents=True)
        payload = (
            Path(__file__).resolve().parents[1] / "crates/toolbox-ui/ui/main.slint"
        ).read_bytes()
        sample = staging / "main.slint"
        sample.write_bytes(payload)

        via_helper = self.base / "helper.zip"
        package.write_zip(via_helper, staging, set(), unix_modes=True)

        ref_level9 = self.base / "ref9.zip"
        with zipfile.ZipFile(ref_level9, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
            zf.write(sample, arcname="pkg/main.slint")

        ref_level6 = self.base / "ref6.zip"
        with zipfile.ZipFile(ref_level6, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
            zf.write(sample, arcname="pkg/main.slint")

        with zipfile.ZipFile(via_helper, "r") as actual, zipfile.ZipFile(ref_level9, "r") as expected9, zipfile.ZipFile(ref_level6, "r") as expected6:
            actual_size = actual.getinfo("pkg/main.slint").compress_size
            level9_size = expected9.getinfo("pkg/main.slint").compress_size
            level6_size = expected6.getinfo("pkg/main.slint").compress_size
        self.assertEqual(actual_size, level9_size)
        self.assertLess(actual_size, level6_size)

    def test_mismatched_license_target_prevents_archive_creation(self) -> None:
        make_fixture_repo(self.repo, version="0.4.0")
        write_binaries(self.binaries, windows=True)
        wrong_licenses = self.base / "linux-licenses.txt"
        write_licenses(wrong_licenses, "x86_64-unknown-linux-gnu")

        with self.assertRaisesRegex(ValueError, "does not match package target"):
            package.package(
                "windows",
                "x86_64",
                self.binaries,
                self.output,
                wrong_licenses,
                repo=self.repo,
            )
        self.assertFalse(self.output.exists())

    def test_statusline_binary_is_packaged_when_present(self) -> None:
        make_fixture_repo(self.repo, version="0.7.0")
        write_binaries(self.binaries, windows=False)
        (self.binaries / "sean-toolbox-statusline").write_bytes(b"statusline payload")
        licenses = self.base / "linux-licenses.txt"
        write_licenses(licenses, "x86_64-unknown-linux-gnu")

        archive = package.package(
            "linux",
            "x86_64",
            self.binaries,
            self.output,
            licenses,
            repo=self.repo,
        )
        prefix = "sean-toolbox-0.7.0-linux-x86_64"
        with tarfile.open(archive, "r:gz") as tf:
            members = {m.name: m for m in tf.getmembers()}
            self.assertEqual(members[f"{prefix}/bin/sean-toolbox-statusline"].mode, 0o755)

        win_bins = self.base / "win-bin"
        write_binaries(win_bins, windows=True)
        (win_bins / "sean-toolbox-statusline.exe").write_bytes(b"statusline win payload")
        win_licenses = self.base / "win-licenses.txt"
        write_licenses(win_licenses, "x86_64-pc-windows-msvc")
        win_archive = package.package(
            "windows",
            "x86_64",
            win_bins,
            self.output,
            win_licenses,
            repo=self.repo,
        )
        win_prefix = "sean-toolbox-0.7.0-windows-x86_64"
        with zipfile.ZipFile(win_archive, "r") as zf:
            self.assertIn(f"{win_prefix}/sean-toolbox-statusline.exe", set(zf.namelist()))


class TranslationsTempDirTests(unittest.TestCase):
    def test_check_uses_system_temp_dir_and_does_not_touch_locales(self) -> None:
        recorded_dirs: list[Path | None] = []
        real_tempdir = tempfile.TemporaryDirectory

        def spy_tempdir(*args, **kwargs):
            recorded_dirs.append(kwargs.get("dir"))
            return real_tempdir(*args, **kwargs)

        before = sorted(p.name for p in translations.LOCALES.iterdir())
        with (
            patch.object(sys, "argv", ["translations.py", "check"]),
            patch.object(translations.tempfile, "TemporaryDirectory", side_effect=spy_tempdir),
            patch.object(translations, "extract") as extract_mock,
            patch.object(translations, "check") as check_mock,
        ):
            self.assertEqual(translations.main(), 0)
        after = sorted(p.name for p in translations.LOCALES.iterdir())

        self.assertEqual(recorded_dirs, [None])
        self.assertEqual(before, after)
        extract_mock.assert_called_once()
        check_mock.assert_called_once()

    def test_update_stages_inside_locales_for_atomic_replace(self) -> None:
        recorded_dirs: list[Path | None] = []
        real_tempdir = tempfile.TemporaryDirectory

        def spy_tempdir(*args, **kwargs):
            recorded_dirs.append(kwargs.get("dir"))
            return real_tempdir(*args, **kwargs)

        with (
            patch.object(sys, "argv", ["translations.py", "update"]),
            patch.object(translations.tempfile, "TemporaryDirectory", side_effect=spy_tempdir),
            patch.object(translations, "extract") as extract_mock,
            patch.object(translations, "update") as update_mock,
        ):
            self.assertEqual(translations.main(), 0)

        self.assertEqual(recorded_dirs, [translations.LOCALES])
        extract_mock.assert_called_once()
        update_mock.assert_called_once()


if __name__ == "__main__":
    unittest.main()
