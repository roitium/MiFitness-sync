"""Runtime configuration and timezone helpers."""

from __future__ import annotations

import contextlib
import os
from dataclasses import dataclass
from datetime import UTC, date, datetime, timedelta, timezone
from pathlib import Path

KNOWN_REGIONS = ("cn", "ru", "de", "i2", "sg", "us")


def normalize_region(region: str | None) -> str:
    name = (region or "cn").strip().lower()
    if not name:
        return "cn"
    if name == "cn":
        return "cn"
    if (
        len(name) > 63
        or name[0] == "-"
        or name[-1] == "-"
        or not name.replace("-", "").isascii()
        or not name.replace("-", "").isalnum()
    ):
        raise ValueError(f"Invalid Xiaomi region: {region!r}")
    return name


def base_url(region: str) -> str:
    normalized = normalize_region(region)
    if normalized == "cn":
        return "https://hlth.io.mi.com"
    return f"https://{normalized}.hlth.io.mi.com"


def request_tz_offset(region: str) -> int:
    return 8 * 3600 if normalize_region(region) == "cn" else 0


def request_timezone(region: str) -> timezone:
    return timezone(timedelta(seconds=request_tz_offset(region)))


def local_date_for_ts(ts: int, zone_offset: int) -> str:
    return datetime.fromtimestamp(ts + zone_offset, UTC).date().isoformat()


def local_datetime_iso(ts: int, zone_offset: int) -> str:
    return datetime.fromtimestamp(ts, timezone(timedelta(seconds=zone_offset))).isoformat()


def date_range_to_timestamps(start_date: str, end_date: str, region: str) -> tuple[int, int]:
    tz = request_timezone(region)
    start_dt = datetime.fromisoformat(start_date).replace(tzinfo=tz)
    end_dt = datetime.fromisoformat(end_date + "T23:59:59").replace(tzinfo=tz)
    return int(start_dt.timestamp()), int(end_dt.timestamp())


def _env_int(name: str, default: int, *, minimum: int = 1, maximum: int | None = None) -> int:
    raw = os.environ.get(name, "").strip()
    if not raw:
        return default
    try:
        value = int(raw)
    except ValueError:
        return default
    value = max(minimum, value)
    return min(maximum, value) if maximum is not None else value


def _env_float(name: str, default: float, *, minimum: float = 0.1) -> float:
    raw = os.environ.get(name, "").strip()
    if not raw:
        return default
    try:
        return max(minimum, float(raw))
    except ValueError:
        return default


def default_data_dir() -> Path:
    override = os.environ.get("KAIRO_DATA_DIR", "").strip()
    if override:
        return Path(override).expanduser()
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    root = Path(xdg).expanduser() if xdg else Path.home() / ".local" / "share"
    return root / "kairo-sync"


@dataclass(frozen=True, slots=True)
class Settings:
    data_dir: Path
    region: str = "cn"
    default_lookback_days: int = 7
    chunk_days: int = 7
    http_timeout: float = 20.0
    max_retries: int = 3
    max_pages: int = 200
    max_concurrency: int = 2
    incremental_overlap_days: int = 2

    @classmethod
    def from_env(
        cls,
        *,
        data_dir: str | Path | None = None,
        region: str | None = None,
    ) -> Settings:
        resolved_data_dir = Path(data_dir).expanduser() if data_dir else default_data_dir()
        resolved_region = region or os.environ.get("KAIRO_REGION", "").strip() or "cn"
        return cls(
            data_dir=resolved_data_dir,
            region=normalize_region(resolved_region),
            default_lookback_days=_env_int("KAIRO_LOOKBACK_DAYS", 7, maximum=3650),
            chunk_days=_env_int("KAIRO_CHUNK_DAYS", 7, maximum=90),
            http_timeout=_env_float("KAIRO_HTTP_TIMEOUT", 20.0),
            max_retries=_env_int("KAIRO_MAX_RETRIES", 3, maximum=10),
            max_pages=_env_int("KAIRO_MAX_PAGES", 200, maximum=5000),
            max_concurrency=_env_int("KAIRO_SYNC_CONCURRENCY", 2, maximum=8),
            incremental_overlap_days=_env_int("KAIRO_OVERLAP_DAYS", 2, minimum=0, maximum=30),
        )

    @property
    def db_path(self) -> Path:
        return self.data_dir / "health.db"

    @property
    def credentials_path(self) -> Path:
        return self.data_dir / "credentials.enc"

    @property
    def key_path(self) -> Path:
        return self.data_dir / "credentials.key"

    def ensure_data_dir(self) -> Path:
        self.data_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
        with contextlib.suppress(OSError):
            self.data_dir.chmod(0o700)
        return self.data_dir

    def today(self, region: str | None = None) -> date:
        return datetime.now(request_timezone(region or self.region)).date()


def validate_date(value: str, name: str = "date") -> str:
    try:
        parsed = date.fromisoformat(value)
    except ValueError as exc:
        raise ValueError(f"{name} must use YYYY-MM-DD format") from exc
    if parsed.isoformat() != value:
        raise ValueError(f"{name} must be canonical YYYY-MM-DD")
    return value
