"""Command line interface for kairo-sync."""

from __future__ import annotations

import argparse
import asyncio
import contextlib
import csv
import json
import logging
import os
import shutil
import subprocess
import sys
from datetime import date, timedelta
from pathlib import Path
from typing import Any

from .cloud import KairoCloudClient
from .config import Settings, normalize_region, validate_date
from .credentials import (
    CredentialError,
    Credentials,
    delete_credentials,
    load_credentials,
    save_credentials,
)
from .db import Database
from .qr_login import qr_login
from .sync import DATA_TYPES, SyncEngine, normalize_type_name

logger = logging.getLogger(__name__)


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="kairo-sync",
        description="Minimal Xiaomi Mi Fitness cloud sync with a custom SQLite store.",
    )
    parser.add_argument(
        "--data-dir",
        help="Data directory (default: $KAIRO_DATA_DIR or ~/.local/share/kairo-sync)",
    )
    parser.add_argument(
        "--region",
        help="Xiaomi account region (default: cn)",
    )
    parser.add_argument("-v", "--verbose", action="store_true")

    sub = parser.add_subparsers(dest="command", required=True)

    login = sub.add_parser("login", help="Log in via QR code or exported passToken")
    login.add_argument("--user-id", help="Xiaomi user id (with --pass-token)")
    login.add_argument("--pass-token", help="Xiaomi passToken (sensitive)")
    login.add_argument(
        "--open",
        action="store_true",
        dest="open_qr",
        help="Open the saved QR image with the system viewer",
    )
    login.add_argument(
        "--timeout",
        type=float,
        default=300.0,
        help="QR login timeout in seconds (default: 300)",
    )

    sync = sub.add_parser("sync", help="Pull data from Xiaomi cloud into SQLite")
    sync.add_argument(
        "--types",
        help=f"Comma-separated data types (default: all: {', '.join(DATA_TYPES)})",
    )
    sync.add_argument("--start", help="Start date YYYY-MM-DD")
    sync.add_argument("--end", help="End date YYYY-MM-DD")
    sync.add_argument(
        "--days",
        type=int,
        help="Sync the last N days ending at --end/today (overrides incremental cursor)",
    )
    sync.add_argument(
        "--full",
        action="store_true",
        help="Ignore incremental cursor (use default lookback or --start)",
    )

    sub.add_parser("status", help="Show database and sync statistics")

    query = sub.add_parser("query", help="Query normalized data as JSON or CSV")
    query.add_argument(
        "--type",
        required=True,
        choices=[
            "daily_activity",
            "activity_buckets",
            "sleep",
            "heart_rate",
            "spo2",
            "stress",
            "body",
            "workouts",
            "abnormal_heart_beat",
            "raw",
        ],
    )
    query.add_argument("--start", help="Start local date YYYY-MM-DD")
    query.add_argument("--end", help="End local date YYYY-MM-DD")
    query.add_argument("--user-id", help="User id when the database has multiple users")
    query.add_argument("--limit", type=int, help="Limit returned rows")
    query.add_argument("--data-key", help="Filter raw records by cloud data key")
    query.add_argument("--format", choices=("json", "csv"), default="json")

    rebuild = sub.add_parser("rebuild", help="Recompute normalized tables from the raw archive")
    rebuild.add_argument("--user-id", help="User id when the database has multiple users")

    logout = sub.add_parser("logout", help="Delete stored encrypted credentials")
    logout.add_argument("--all", action="store_true", help="Also delete local key file")

    return parser


def _open_file(path: Path) -> None:
    opener = "open" if sys.platform == "darwin" else "xdg-open"
    if shutil.which(opener):
        subprocess.Popen(
            [opener, str(path)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )


async def _verify_and_save(
    settings: Settings,
    user_id: str,
    pass_token: str,
    region: str,
) -> tuple[str, str]:
    client = KairoCloudClient(
        user_id=user_id,
        pass_token=pass_token,
        region=region,
        timeout=settings.http_timeout,
        max_retries=settings.max_retries,
        max_pages=settings.max_pages,
        max_concurrency=settings.max_concurrency,
    )
    try:
        await client.connect()
        canonical_user = client.get_user_id()
        canonical_token = client.pass_token
    finally:
        await client.close()
    save_credentials(
        settings,
        Credentials(
            user_id=canonical_user,
            pass_token=canonical_token,
            region=normalize_region(region),
        ),
    )
    return canonical_user, canonical_token


def _cmd_login(args: argparse.Namespace, settings: Settings) -> int:
    region = normalize_region(args.region or settings.region)
    user_id = args.user_id or os.environ.get("KAIRO_USER_ID", "").strip()
    pass_token = args.pass_token or os.environ.get("KAIRO_PASS_TOKEN", "").strip()
    if user_id or pass_token:
        if not user_id or not pass_token:
            print("Both --user-id and --pass-token are required", file=sys.stderr)
            return 2
        canonical_user, _ = asyncio.run(_verify_and_save(settings, user_id, pass_token, region))
        print(
            f"Logged in as {canonical_user} (region={region}); credentials saved to {settings.credentials_path}"
        )
        return 0

    settings.ensure_data_dir()

    def on_qr(session) -> None:
        qr_path = settings.data_dir / "qr-login.png"
        qr_path.write_bytes(session.qr_png)
        with contextlib.suppress(OSError):
            os.chmod(qr_path, 0o600)
        print(
            f"Scan this QR with Mi Fitness / Xiaomi account app (expires in {session.expires_in}s):"
        )
        print(f"  QR image: {qr_path}")
        if session.login_url:
            print(f"  Login URL: {session.login_url}")
        if args.open_qr:
            _open_file(qr_path)

    try:
        uid, token = asyncio.run(
            qr_login(
                timeout_seconds=args.timeout,
                on_qr=on_qr,
            )
        )
        canonical_user, _ = asyncio.run(_verify_and_save(settings, uid, token, region))
    except Exception as exc:
        print(f"Login failed: {exc}", file=sys.stderr)
        return 1
    print(
        f"Logged in as {canonical_user} (region={region}); credentials saved to {settings.credentials_path}"
    )
    return 0


def _load_client_credentials(
    settings: Settings,
) -> tuple[Credentials, KairoCloudClient]:
    credentials = load_credentials(settings)
    region = normalize_region(credentials.region or settings.region)
    using_env_file = (
        not (
            os.environ.get("KAIRO_USER_ID", "").strip()
            and os.environ.get("KAIRO_PASS_TOKEN", "").strip()
        )
        and settings.credentials_path.exists()
    )

    def on_refresh(new_user_id: str, new_token: str) -> None:
        if using_env_file:
            save_credentials(
                settings,
                Credentials(
                    user_id=new_user_id,
                    pass_token=new_token,
                    region=region,
                ),
            )

    client = KairoCloudClient(
        user_id=credentials.user_id,
        pass_token=credentials.pass_token,
        region=region,
        timeout=settings.http_timeout,
        max_retries=settings.max_retries,
        max_pages=settings.max_pages,
        max_concurrency=settings.max_concurrency,
        on_credentials_refreshed=on_refresh,
    )
    return credentials, client


async def _run_sync(
    settings: Settings,
    data_types: list[str] | None,
    *,
    start_date: str | None,
    end_date: str | None,
    full: bool,
):
    credentials, client = _load_client_credentials(settings)
    db = Database(settings.db_path)
    db.init()
    try:
        await client.connect()
        engine = SyncEngine(client, db, settings)
        return await engine.sync(
            data_types,
            start_date=start_date,
            end_date=end_date,
            full=full,
        )
    finally:
        await client.close()


def _cmd_sync(args: argparse.Namespace, settings: Settings) -> int:
    data_types = None
    if args.types:
        data_types = [normalize_type_name(name) for name in args.types.split(",") if name.strip()]
    start_date = args.start
    end_date = args.end
    full = args.full
    if args.days is not None:
        if args.days < 1:
            print("--days must be >= 1", file=sys.stderr)
            return 2
        if args.start:
            print("Use either --start or --days, not both", file=sys.stderr)
            return 2
        if end_date:
            validate_date(end_date, "end_date")
        end_day = settings.today() if not end_date else date.fromisoformat(end_date)
        start_date = (end_day - timedelta(days=args.days - 1)).isoformat()
        end_date = end_day.isoformat()
        full = True
    try:
        results = asyncio.run(
            _run_sync(
                settings,
                data_types,
                start_date=start_date,
                end_date=end_date,
                full=full,
            )
        )
    except Exception as exc:
        print(f"Sync failed: {exc}", file=sys.stderr)
        return 1

    failed = False
    for result in results:
        extra = f" buckets={result.buckets}" if result.data_type == "activity" else ""
        if result.status == "ok":
            print(
                f"{result.data_type}: ok {result.start_date}..{result.end_date} "
                f"fetched={result.fetched} written={result.written}{extra}"
            )
        else:
            failed = True
            print(
                f"{result.data_type}: ERROR {result.start_date}..{result.end_date} {result.error}",
                file=sys.stderr,
            )
    return 1 if failed else 0


def _cmd_status(args: argparse.Namespace, settings: Settings) -> int:
    if not settings.db_path.exists():
        print(f"Database not found: {settings.db_path}")
        return 1
    db = Database(settings.db_path)
    print(json.dumps(db.status(), ensure_ascii=False, indent=2, default=str))
    return 0


def _resolve_user_id(db: Database, explicit: str | None) -> str:
    users = db.distinct_users()
    if explicit:
        return explicit
    if len(users) == 1:
        return users[0]
    if not users:
        raise ValueError("Database has no synced records yet")
    raise ValueError(f"Database has multiple users ({', '.join(users)}); pass --user-id")


def _write_csv(rows: list[dict[str, Any]]) -> None:
    if not rows:
        return
    fieldnames: list[str] = []
    for row in rows:
        for key in row:
            if key not in fieldnames:
                fieldnames.append(key)
    writer = csv.DictWriter(sys.stdout, fieldnames=fieldnames)
    writer.writeheader()
    writer.writerows(rows)


def _cmd_query(args: argparse.Namespace, settings: Settings) -> int:
    if not settings.db_path.exists():
        print(f"Database not found: {settings.db_path}", file=sys.stderr)
        return 1
    db = Database(settings.db_path)
    try:
        user_id = _resolve_user_id(db, args.user_id)
        if args.type == "daily_activity":
            rows = db.query_daily_activity(user_id, args.start, args.end)
        elif args.type == "activity_buckets":
            rows = db.query_activity_buckets(user_id, args.start, args.end)
        elif args.type == "sleep":
            rows = db.query_sleep(user_id, args.start, args.end)
        else:
            rows = db.query_table(
                user_id,
                args.type,
                start=args.start,
                end=args.end,
                limit=args.limit,
                data_key=args.data_key,
            )
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 2
    if args.limit and args.type in {"daily_activity", "activity_buckets", "sleep"}:
        rows = rows[-args.limit :]
    if args.format == "csv":
        _write_csv(rows)
    else:
        print(json.dumps(rows, ensure_ascii=False, indent=2, default=str))
    return 0


def _cmd_rebuild(args: argparse.Namespace, settings: Settings) -> int:
    if not settings.db_path.exists():
        print(f"Database not found: {settings.db_path}", file=sys.stderr)
        return 1
    db = Database(settings.db_path)
    db.init()
    try:
        user_id = _resolve_user_id(db, args.user_id)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 2
    counts = db.rebuild_from_raw(user_id)
    print(json.dumps({"user_id": user_id, "rebuilt": counts}, ensure_ascii=False, indent=2))
    return 0


def _cmd_logout(args: argparse.Namespace, settings: Settings) -> int:
    removed = delete_credentials(settings)
    if args.all and settings.key_path.exists():
        settings.key_path.unlink()
    print("Credentials deleted" if removed else "No stored credentials found")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)
    logging.basicConfig(
        level=logging.INFO if args.verbose else logging.WARNING,
        format="%(levelname)s %(name)s: %(message)s",
    )
    # httpx logs full request URLs at INFO, and Xiaomi redirect URLs can carry
    # short-lived session tickets. Never emit those to terminal logs.
    logging.getLogger("httpx").setLevel(logging.WARNING)
    logging.getLogger("httpcore").setLevel(logging.WARNING)
    try:
        settings = Settings.from_env(
            data_dir=args.data_dir,
            region=args.region,
        )
        if args.command == "login":
            return _cmd_login(args, settings)
        if args.command == "sync":
            return _cmd_sync(args, settings)
        if args.command == "status":
            return _cmd_status(args, settings)
        if args.command == "query":
            return _cmd_query(args, settings)
        if args.command == "rebuild":
            return _cmd_rebuild(args, settings)
        if args.command == "logout":
            return _cmd_logout(args, settings)
    except CredentialError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 2
    parser.print_help()
    return 2
