#!/usr/bin/env python3
"""Build and package the Kairo Band 10 Pro installer watchface and kairo_probe module.

Every release build bumps all three versions so the watch shows a new install:
- Canopus visible version: workspace Cargo.toml version patch +1 (shown as vX.Y.Z)
- kairo_probe: Canopus.toml `version` patch +1, `version_code` +1
- installer watchface: 12-char package id `canopusmgr01`, header version +1

The watchface must be a single .bin package, never the raw supervisor ELF.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import shlex
import shutil
import struct
import subprocess
import sys
from pathlib import Path

DEFAULT_TARGET = "xiaomi-band-10-pro-3.101.043"
PACKAGE_ID = b"canopusmgr01"
WATCHFACE_MAGIC = bytes.fromhex("5aa53412")
HEADER_TO_END = 0x20
HEADER_TO_END_A8 = 0xA8
HEADER_COUNT = 0xD8
HEADER_TABLE_END = 0x108
HEADER_TERMINATOR_SIZE = 0x10C
TABLE_START = 0x110
ENTRY_TERMINATOR = struct.pack("<IIII", 0x05000000, 0, 0, 0)

STATUS_TYPES = {
    "status_err.bin": 0x0E,
    "status_idle.bin": 0x0F,
    "status_ok.bin": 0x0D,
    "status_warn.bin": 0x0F,
}


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    return sha256_bytes(path.read_bytes())


def module_versions(toml_path: Path) -> tuple[str, int]:
    text = toml_path.read_text(encoding="utf-8")
    match = re.search(r"(?ms)^\[module\]\n.*?(?=^\[|\Z)", text)
    if not match:
        raise RuntimeError(f"missing [module] section in {toml_path}")
    block = match.group(0)
    version_match = re.search(r'(?m)^version = "([^"]+)"$', block)
    code_match = re.search(r"(?m)^version_code = (\d+)$", block)
    if not version_match or not code_match:
        raise RuntimeError(f"missing version/version_code in {toml_path}")
    return version_match.group(1), int(code_match.group(1))


def bump_module_versions(toml_path: Path) -> tuple[str, int, str, int]:
    text = toml_path.read_text(encoding="utf-8")
    old_version, old_code = module_versions(toml_path)
    parts = old_version.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        raise RuntimeError(f"unexpected semver in {toml_path}: {old_version!r}")
    new_version = ".".join([parts[0], parts[1], str(int(parts[2]) + 1)])
    new_code = old_code + 1

    match = re.search(r"(?ms)^\[module\]\n.*?(?=^\[|\Z)", text)
    assert match is not None
    block = match.group(0)
    block, version_count = re.subn(
        r'(?m)^version = "[^"]+"$', f'version = "{new_version}"', block, count=1
    )
    block, code_count = re.subn(
        r"(?m)^version_code = \d+$", f"version_code = {new_code}", block, count=1
    )
    if version_count != 1 or code_count != 1:
        raise RuntimeError(f"failed to bump module version in {toml_path}")
    toml_path.write_text(text[: match.start()] + block + text[match.end() :], encoding="utf-8")
    return old_version, old_code, new_version, new_code


def canopus_version(cargo_toml: Path) -> str:
    text = cargo_toml.read_text(encoding="utf-8")
    match = re.search(r"(?ms)^\[workspace\.package\]\n.*?(?=^\[|\Z)", text)
    if not match:
        raise RuntimeError(f"missing [workspace.package] section in {cargo_toml}")
    version_match = re.search(r'(?m)^version = "([^"]+)"$', match.group(0))
    if not version_match:
        raise RuntimeError(f"missing workspace.package.version in {cargo_toml}")
    return version_match.group(1)


def bump_canopus_version(repo: Path) -> tuple[str, str]:
    canopus_repo = repo / "canopus"
    cargo_toml = canopus_repo / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    old_version = canopus_version(cargo_toml)
    parts = old_version.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        raise RuntimeError(f"unexpected Canopus semver in {cargo_toml}: {old_version!r}")
    new_version = ".".join([parts[0], parts[1], str(int(parts[2]) + 1)])

    pkg_match = re.search(r"(?ms)^\[workspace\.package\]\n.*?(?=^\[|\Z)", text)
    assert pkg_match is not None
    pkg_block, version_count = re.subn(
        r'(?m)^version = "[^"]+"$', f'version = "{new_version}"', pkg_match.group(0), count=1
    )
    if version_count != 1:
        raise RuntimeError(f"failed to bump workspace.package.version in {cargo_toml}")
    text = text[: pkg_match.start()] + pkg_block + text[pkg_match.end() :]

    deps_match = re.search(r"(?ms)^\[workspace\.dependencies\]\n.*?(?=^\[|\Z)", text)
    if deps_match:
        deps_block, pin_count = re.subn(
            r'(?m)^(canopus-(?:core|elf|package|re)\s*=\s*\{[^}]*version\s*=\s*")[^"]+(")',
            lambda m: f"{m.group(1)}{new_version}{m.group(2)}",
            deps_match.group(0),
        )
        if pin_count != 4:
            raise RuntimeError(f"expected 4 canopus workspace dependency pins in {cargo_toml}, found {pin_count}")
        text = text[: deps_match.start()] + deps_block + text[deps_match.end() :]
    cargo_toml.write_text(text, encoding="utf-8")

    # Keep Cargo.lock in sync with the workspace manifests without touching the network.
    subprocess.run(
        ["cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"],
        cwd=canopus_repo,
        stdout=subprocess.DEVNULL,
        check=True,
    )
    return old_version, new_version


def verify_visible_canopus_version(family_dir: Path, expected: str) -> None:
    main_lua = family_dir / "main.lua"
    match = re.search(r'(?m)^local CANOPUS_VERSION = "([^"]+)"$', main_lua.read_text(encoding="utf-8"))
    if not match or match.group(1) != expected:
        actual = match.group(1) if match else "missing"
        raise RuntimeError(
            f"{main_lua}: visible Canopus version {actual!r} != workspace version {expected!r}; "
            "regenerate the installer with scripts/build_band10_pro_installer.py"
        )


def watchface_version_from_bytes(data: bytes) -> int:
    if len(data) < 0x110 or data[:4] != WATCHFACE_MAGIC:
        raise ValueError("not a Xiaomi watchface package")
    return struct.unpack_from("<I", data, 4)[0]


def watchface_prefix(target: str) -> str:
    short = target.removeprefix("xiaomi-band-10-pro-")
    return f"Canopus-Installer-Band10Pro-{short}"


def discover_previous_watchface_version(
    directories: list[Path], target: str, base_version: int
) -> int:
    prefix = watchface_prefix(target)
    versions = [base_version]
    seen: set[Path] = set()
    for directory in directories:
        if not directory or not directory.is_dir():
            continue
        for path in sorted(directory.glob(f"{prefix}*.bin")):
            resolved = path.resolve()
            if resolved in seen:
                continue
            seen.add(resolved)
            try:
                versions.append(watchface_version_from_bytes(path.read_bytes()))
            except (OSError, ValueError):
                continue
    return max(versions)


def collect_watchface_sources(
    family_dir: Path, target: str, preview: bytes
) -> list[tuple[str, int, bytes]]:
    for required in ("main.lua", f"canopus_boot-{target}.bin", f"canopus_supervisor-{target}.bin"):
        if not (family_dir / required).is_file():
            raise RuntimeError(
                f"missing {required} in {family_dir}; build the supervisor first"
            )

    root_files = {
        path.name: path
        for path in family_dir.iterdir()
        if path.is_file() and (path.name == "main.lua" or path.suffix == ".bin")
    }
    expected: list[tuple[str, int]] = [("main.lua", 0x08)]
    expected.extend(
        (name, 0x2D)
        for name in sorted(n for n in root_files if n.startswith("canopus_boot-"))
    )
    expected.append(("canopus_i18n.bin", 0x10))
    expected.extend(
        (name, 0x33)
        for name in sorted(n for n in root_files if n.startswith("canopus_supervisor-"))
    )
    expected.append(("manager_icon.bin", 0x10))
    expected.append(("kairo_icon.bin", 0x10))
    expected.extend(
        (name, STATUS_TYPES[name]) for name in sorted(STATUS_TYPES)
    )

    allowed = {name for name, _ in expected}
    unexpected = sorted(set(root_files) - allowed)
    if unexpected:
        raise RuntimeError(
            f"unexpected root watchface resources in {family_dir}: {', '.join(unexpected)}"
        )
    missing = sorted(allowed - set(root_files))
    if missing:
        raise RuntimeError(
            f"missing watchface resources in {family_dir}: {', '.join(missing)}"
        )

    entries = [(name, typ, root_files[name].read_bytes()) for name, typ in expected]
    entries.insert(
        next(i for i, (name, _, _) in enumerate(entries) if name == "kairo_icon.bin") + 1,
        ("preview.png", 0x0B, preview),
    )
    return entries


def pack_watchface(
    family_dir: Path,
    assets_dir: Path,
    target: str,
    version: int,
    output_path: Path,
) -> tuple[bytes, list[tuple[str, int]]]:
    header = bytearray((assets_dir / "watchface-header.bin").read_bytes())
    if header[:4] != WATCHFACE_MAGIC or len(header) != 0x110:
        raise RuntimeError("invalid watchface header asset")
    preview = (assets_dir / "preview.png").read_bytes()
    trailer = (assets_dir / "watchface-trailer.bin").read_bytes()

    entries = collect_watchface_sources(family_dir, target, preview)
    count = len(entries)
    table_end = TABLE_START + count * 16
    payload_start = table_end + len(ENTRY_TERMINATOR)
    table = bytearray(count * 16)
    payloads = bytearray()
    pos = payload_start
    for index, (name, typ, data) in enumerate(entries):
        name_bytes = name.encode("ascii")
        payload = (
            bytes([len(data) & 0xFF, (len(data) >> 8) & 0xFF, (len(data) >> 16) & 0xFF, typ])
            + bytes(16)
            + name_bytes
            + data
        )
        struct.pack_into("<IIII", table, index * 16, 0x05000000 | index, 0, pos, len(payload))
        payloads += payload
        pos += len(payload)
    end = pos

    struct.pack_into("<I", header, 4, version)
    header[0x28:0x34] = PACKAGE_ID
    struct.pack_into("<I", header, HEADER_TO_END, end)
    struct.pack_into("<I", header, HEADER_TO_END_A8, end)
    struct.pack_into("<I", header, HEADER_COUNT, count)
    struct.pack_into("<I", header, HEADER_TABLE_END, table_end)
    struct.pack_into("<I", header, HEADER_TERMINATOR_SIZE, len(ENTRY_TERMINATOR))

    data = bytes(header) + bytes(table) + ENTRY_TERMINATOR + bytes(payloads) + trailer
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_bytes(data)
    verify_watchface_package(data, entries, trailer, version, output_path)
    return data, [(name, typ) for name, typ, _ in entries]


def verify_watchface_package(
    data: bytes,
    source_entries: list[tuple[str, int, bytes]],
    trailer: bytes,
    version: int,
    path: Path,
) -> None:
    if data[:4] != WATCHFACE_MAGIC:
        raise RuntimeError(f"{path}: bad watchface magic")
    if struct.unpack_from("<I", data, 4)[0] != version:
        raise RuntimeError(f"{path}: watchface version mismatch")
    if data[0x28:0x34] != PACKAGE_ID:
        raise RuntimeError(f"{path}: package id mismatch")
    count = struct.unpack_from("<I", data, HEADER_COUNT)[0]
    if count != len(source_entries):
        raise RuntimeError(f"{path}: entry count mismatch")
    table_end = TABLE_START + count * 16
    payload_start = table_end + len(ENTRY_TERMINATOR)
    end = struct.unpack_from("<I", data, HEADER_TO_END)[0]
    if struct.unpack_from("<I", data, HEADER_TO_END_A8)[0] != end:
        raise RuntimeError(f"{path}: end offset mismatch")
    if struct.unpack_from("<I", data, HEADER_TABLE_END)[0] != table_end:
        raise RuntimeError(f"{path}: table end mismatch")
    if data[table_end:payload_start] != ENTRY_TERMINATOR:
        raise RuntimeError(f"{path}: bad table terminator")
    if data[end:] != trailer:
        raise RuntimeError(f"{path}: trailer mismatch")
    for index, (name, typ, expected) in enumerate(source_entries):
        magic, reserved, offset, size = struct.unpack_from("<IIII", data, TABLE_START + index * 16)
        if magic != 0x05000000 | index or reserved != 0:
            raise RuntimeError(f"{path}: bad table entry header for {name}")
        payload = data[offset : offset + size]
        declared = payload[0] | payload[1] << 8 | payload[2] << 16
        if payload[3] != typ:
            raise RuntimeError(f"{path}: type mismatch for {name}")
        name_bytes = name.encode("ascii")
        if payload[20 : 20 + len(name_bytes)] != name_bytes:
            raise RuntimeError(f"{path}: name mismatch for {name}")
        if declared != len(expected) or payload[20 + len(name_bytes) :] != expected:
            raise RuntimeError(f"{path}: payload mismatch for {name}")


def run_checked(command: list[str], cwd: Path) -> None:
    display = " ".join(command)
    print(f"+ ({cwd}) {display}", flush=True)
    subprocess.run(command, cwd=cwd, check=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--repo", type=Path, default=None, help="repository root (auto-detected by default)")
    parser.add_argument("--target", default=DEFAULT_TARGET)
    parser.add_argument("--out-dir", type=Path, default=None, help="artifact directory (default: dist/canopus-build)")
    parser.add_argument("--publish-dir", type=Path, default=None, help="optional copy directory, e.g. ~/Downloads")
    parser.add_argument("--no-bump", action="store_true", help="do not bump visible Canopus/module/watchface versions (verification builds)")
    parser.add_argument("--skip-supervisor", action="store_true")
    parser.add_argument("--skip-module", action="store_true")
    args = parser.parse_args()

    script_path = Path(__file__).resolve()
    skill_dir = script_path.parents[1]
    assets_dir = skill_dir / "assets"
    repo = (args.repo or script_path.parents[4]).resolve()
    if not (repo / "firmware/canopus-kairo-probe/Canopus.toml").is_file():
        parser.error(f"cannot find Kairo repository at {repo}; pass --repo")
    if not args.target.startswith("xiaomi-band-10-pro-"):
        parser.error("this skill packages the Xiaomi Band 10 Pro installer watchface")

    out_dir = (args.out_dir or (repo / "dist/canopus-build")).resolve()
    publish_dir = args.publish_dir.expanduser().resolve() if args.publish_dir else None
    firmware_dir = repo / "firmware/canopus-kairo-probe"
    toml_path = firmware_dir / "Canopus.toml"

    canopus_cargo = repo / "canopus/Cargo.toml"
    canopus_version_current = canopus_version(canopus_cargo)
    if not args.no_bump:
        old_canopus_version, canopus_version_current = bump_canopus_version(repo)
        print(f"canopus version bumped: {old_canopus_version} -> {canopus_version_current}")

    module_version, module_code = module_versions(toml_path)
    old_module_version, old_module_code = module_version, module_code
    if not args.no_bump:
        old_module_version, old_module_code, module_version, module_code = bump_module_versions(toml_path)
        print(
            f"module version bumped: {old_module_version} ({old_module_code}) -> "
            f"{module_version} ({module_code})"
        )

    if not args.skip_supervisor:
        # env.sh puts the vendored ld.lld/llvm-ar/canopus on PATH before the build script runs.
        command = (
            f". {shlex.quote(str(repo / 'canopus/env.sh'))} && "
            f"CANOPUS_TARGET={shlex.quote(args.target)} sh scripts/build_canopus_supervisor.sh"
        )
        run_checked(["/bin/bash", "-c", command], repo / "canopus")

    if not args.skip_module:
        run_checked(["sh", "./build.sh"], firmware_dir)

    base_version = watchface_version_from_bytes((assets_dir / "watchface-header.bin").read_bytes())
    search_dirs = [out_dir, repo / "dist", Path.home() / "Downloads"]
    if publish_dir:
        search_dirs.append(publish_dir)
    previous_version = discover_previous_watchface_version(search_dirs, args.target, base_version)
    watchface_version = previous_version if args.no_bump else previous_version + 1

    family_dir = (
        repo
        / "canopus/watchfaces/canopus-installer-prod/xiaomi-band-10-pro"
    )
    # Regenerate main.lua even when the supervisor build was skipped so the
    # installer UI's v<VERSION> label always matches the workspace version.
    run_checked(
        [
            "python3",
            "scripts/build_band10_pro_installer.py",
            "--output-dir",
            "watchfaces/canopus-installer-prod/xiaomi-band-10-pro",
        ],
        repo / "canopus",
    )
    verify_visible_canopus_version(family_dir, canopus_version_current)
    watchface_name = f"{watchface_prefix(args.target)}-v{watchface_version}.bin"
    watchface_path = out_dir / watchface_name
    print(
        f"pack watchface: version {watchface_version} "
        f"(previous max {previous_version}, base {base_version})"
    )
    data, entries = pack_watchface(family_dir, assets_dir, args.target, watchface_version, watchface_path)
    print(f"wrote {watchface_path} ({len(data)} bytes, sha256 {sha256_bytes(data)})")
    for name, typ in entries:
        print(f"  - {name} (type 0x{typ:x})")

    module_path = firmware_dir / "dist" / f"kairo_probe-{module_version}.canopus"
    if not module_path.is_file():
        raise RuntimeError(f"expected module artifact missing: {module_path}")
    print(
        f"module artifact: {module_path} ({module_path.stat().st_size} bytes, "
        f"version {module_version}, versionCode {module_code}, sha256 {sha256_file(module_path)})"
    )

    state = {
        "target": args.target,
        "canopus_version": canopus_version_current,
        "watchface_version": watchface_version,
        "watchface_package_id": PACKAGE_ID.decode("ascii"),
        "watchface": str(watchface_path),
        "module_version": module_version,
        "module_version_code": module_code,
        "module": str(module_path),
    }
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "build-state.json").write_text(json.dumps(state, indent=2) + "\n", encoding="utf-8")

    published_watchface = None
    published_module = None
    if publish_dir:
        publish_dir.mkdir(parents=True, exist_ok=True)
        published_watchface = publish_dir / watchface_name
        published_module = publish_dir / module_path.name
        if watchface_path.resolve() != published_watchface.resolve():
            shutil.copy2(watchface_path, published_watchface)
        if module_path.resolve() != published_module.resolve():
            shutil.copy2(module_path, published_module)
        print(f"published watchface: {published_watchface}")
        print(f"published module:    {published_module}")

    print("\nSUMMARY")
    print(f"TARGET={args.target}")
    print(f"CANOPUS_VERSION={canopus_version_current}")
    print(f"WATCHFACE_VERSION={watchface_version}")
    print(f"WATCHFACE_PACKAGE_ID={PACKAGE_ID.decode('ascii')}")
    print(f"WATCHFACE={(published_watchface or watchface_path)}")
    print(f"MODULE_VERSION={module_version}")
    print(f"MODULE_VERSION_CODE={module_code}")
    print(f"MODULE={(published_module or module_path)}")
    print(f"WATCHFACE_SHA256={sha256_bytes(data)}")
    print(f"MODULE_SHA256={sha256_file(module_path)}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.CalledProcessError as exc:
        print(f"error: command failed with exit code {exc.returncode}", file=sys.stderr)
        raise SystemExit(exc.returncode)
