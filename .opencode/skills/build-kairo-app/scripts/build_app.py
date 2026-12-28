#!/usr/bin/env python3
"""Bump the unified Kairo version and build/install the Android app."""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

DEFAULT_ABIS = "arm64-v8a,armeabi-v7a,x86_64"
VALID_ABIS = {"arm64-v8a", "armeabi-v7a", "x86_64"}


def workspace_version_section(cargo_toml: Path) -> tuple[str, re.Match[str]]:
    text = cargo_toml.read_text(encoding="utf-8")
    match = re.search(
        r"(?ms)^\[workspace\.package\]\s*\n(.*?)(?=^\[|\Z)",
        text,
    )
    if not match:
        raise RuntimeError(f"missing [workspace.package] in {cargo_toml}")
    return text, match


def read_kairo_version(cargo_toml: Path) -> str:
    _, match = workspace_version_section(cargo_toml)
    version = re.search(
        r'(?m)^version\s*=\s*"([^"]+)"\s*$',
        match.group(0),
    )
    if not version:
        raise RuntimeError(f"missing [workspace.package] version in {cargo_toml}")
    return version.group(1)


def bump_workspace_version(cargo_toml: Path) -> tuple[str, str]:
    old_version = read_kairo_version(cargo_toml)
    parts = old_version.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        raise RuntimeError(f"unexpected Kairo semver: {old_version!r}")
    new_version = f"{parts[0]}.{parts[1]}.{int(parts[2]) + 1}"

    text, match = workspace_version_section(cargo_toml)
    updated, count = re.subn(
        r'(?m)^version\s*=\s*"[^"]+"\s*$',
        f'version = "{new_version}"',
        match.group(0),
        count=1,
    )
    if count != 1:
        raise RuntimeError(f"failed to bump workspace version in {cargo_toml}")
    cargo_toml.write_text(
        text[: match.start()] + updated + text[match.end() :],
        encoding="utf-8",
    )
    return old_version, new_version


def android_version_code(version: str) -> int:
    parts = version.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        raise RuntimeError(f"Kairo version must use major.minor.patch: {version!r}")
    major, minor, patch = map(int, parts)
    if major > 2100 or minor > 999 or patch > 999:
        raise RuntimeError(f"Kairo version component out of range: {version!r}")
    return major * 1_000_000 + minor * 1_000 + patch


def sync_nsh_manifest(manifest: Path, version: str, bump_build: bool) -> None:
    data = json.loads(manifest.read_text(encoding="utf-8"))
    data["version"] = version
    if bump_build:
        data["build"] = int(data.get("build", 0)) + 1
    manifest.write_text(
        json.dumps(data, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )


def run_checked(command: list[str], cwd: Path, env: dict[str, str] | None = None) -> None:
    print(f"+ ({cwd}) {' '.join(command)}", flush=True)
    subprocess.run(command, cwd=cwd, env=env, check=True)


def parse_abis(raw: str) -> str:
    abis = [item.strip() for item in raw.split(",") if item.strip()]
    if not abis:
        raise RuntimeError("at least one Android ABI is required")
    invalid = [abi for abi in abis if abi not in VALID_ABIS]
    if invalid:
        raise RuntimeError("unsupported Android ABI: " + ", ".join(invalid))
    return ",".join(dict.fromkeys(abis))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=None, help="repository root (auto-detected by default)")
    parser.add_argument("--no-bump", action="store_true", help="build the current version without bumping it")
    parser.add_argument("--abis", default=DEFAULT_ABIS, help=f"comma-separated Android ABIs (default: {DEFAULT_ABIS})")
    parser.add_argument("--install", action="store_true", help="install the built APK with adb after building")
    parser.add_argument("--serial", default="", help="adb device serial used with --install")
    args = parser.parse_args()

    script_path = Path(__file__).resolve()
    repo = (args.repo or script_path.parents[4]).resolve()
    cargo_toml = repo / "Cargo.toml"
    nsh_manifest = repo / "apps/kairo-node/nsh/nsh.json"
    app_dir = repo / "apps/kairo-node"
    if not cargo_toml.is_file() or not nsh_manifest.is_file():
        parser.error(f"cannot find the Kairo repository at {repo}")

    abis = parse_abis(args.abis)
    version = read_kairo_version(cargo_toml)
    if not args.no_bump:
        old_version, version = bump_workspace_version(cargo_toml)
        print(f"Kairo version bumped: {old_version} -> {version}", flush=True)
        sync_nsh_manifest(nsh_manifest, version, bump_build=True)
        metadata_env = os.environ.copy()
        metadata_env["RUSTUP_TOOLCHAIN"] = "stable"
        subprocess.run(
            ["cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"],
            cwd=repo,
            env=metadata_env,
            stdout=subprocess.DEVNULL,
            check=True,
        )
    else:
        sync_nsh_manifest(nsh_manifest, version, bump_build=False)

    build_env = os.environ.copy()
    build_env["RUSTUP_TOOLCHAIN"] = "stable"
    build_env["KAIRO_ANDROID_ABIS"] = abis
    run_checked(
        [str(app_dir / "gradlew"), "--no-daemon", ":app:assembleDebug", "--console=plain"],
        app_dir,
        build_env,
    )

    apk = app_dir / "app/build/outputs/apk/debug/app-debug.apk"
    if not apk.is_file():
        raise RuntimeError(f"APK not found after build: {apk}")

    if args.install:
        install_command = ["adb"]
        if args.serial:
            install_command.extend(["-s", args.serial])
        install_command.extend(["install", "-r", str(apk)])
        run_checked(install_command, repo)

    print("\nSUMMARY")
    print(f"KAIRO_VERSION={version}")
    print(f"ANDROID_VERSION_CODE={android_version_code(version)}")
    print(f"ABIS={abis}")
    print(f"APK={apk}")
    print(f"INSTALLED={'yes' if args.install else 'no'}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.CalledProcessError as exc:
        print(f"error: command failed with exit code {exc.returncode}", file=sys.stderr)
        raise SystemExit(exc.returncode)
