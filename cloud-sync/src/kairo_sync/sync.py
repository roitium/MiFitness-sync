"""Incremental Xiaomi cloud sync into the local SQLite store."""

from __future__ import annotations

import asyncio
import logging
from dataclasses import asdict, dataclass
from datetime import date, timedelta
from typing import Any

from .cloud import KairoCloudClient
from .config import (
    Settings,
    date_range_to_timestamps,
    local_date_for_ts,
    request_tz_offset,
    validate_date,
)
from .db import Database
from .normalize import (
    make_raw_record,
    parse_abnormal_heart_beat_items,
    parse_body_items,
    parse_heart_rate_items,
    parse_sleep_items,
    parse_spo2_items,
    parse_stress_items,
    parse_workout_items,
)

logger = logging.getLogger(__name__)

DATA_TYPES: tuple[str, ...] = (
    "activity",
    "sleep",
    "heart_rate",
    "spo2",
    "stress",
    "body",
    "workouts",
    "abnormal_heart_beat",
)

TYPE_ALIASES = {
    "steps": "activity",
    "daily_activity": "activity",
    "weight": "body",
    "body_measurements": "body",
}


def normalize_type_name(name: str) -> str:
    cleaned = name.strip().lower()
    return TYPE_ALIASES.get(cleaned, cleaned)


@dataclass(slots=True)
class SyncResult:
    data_type: str
    status: str
    start_date: str
    end_date: str
    fetched: int = 0
    written: int = 0
    buckets: int = 0
    last_source_ts: int | None = None
    error: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


def _chunks(start: date, end: date, chunk_days: int):
    cursor = start
    while cursor <= end:
        last = cursor + timedelta(days=min(chunk_days - 1, (end - cursor).days))
        yield cursor, last
        cursor = last + timedelta(days=1)


class SyncEngine:
    def __init__(
        self,
        client: KairoCloudClient,
        db: Database,
        settings: Settings,
    ):
        self.client = client
        self.db = db
        self.settings = settings
        self.user_id = client.get_user_id()

    def _previous_cursor(self, data_type: str) -> int | None:
        state = self.db.get_sync_state(self.user_id, data_type)
        if not state:
            return None
        value = state.get("last_source_ts")
        return int(value) if value is not None else None

    def resolve_range(
        self,
        data_type: str,
        start_date: str | None,
        end_date: str | None,
        *,
        full: bool = False,
    ) -> tuple[date, date]:
        if end_date is not None:
            validate_date(end_date, "end_date")
            end = date.fromisoformat(end_date)
        else:
            end = self.settings.today()

        if start_date is not None:
            validate_date(start_date, "start_date")
            start = date.fromisoformat(start_date)
        else:
            cursor = None if full else self._previous_cursor(data_type)
            if cursor is not None:
                cursor_date = date.fromisoformat(
                    local_date_for_ts(cursor, request_tz_offset(self.settings.region))
                )
                start = cursor_date - timedelta(days=self.settings.incremental_overlap_days)
            else:
                start = end - timedelta(days=self.settings.default_lookback_days - 1)
        if start > end:
            raise ValueError("start_date must not be after end_date")
        return start, end

    async def sync(
        self,
        data_types: list[str] | None = None,
        *,
        start_date: str | None = None,
        end_date: str | None = None,
        full: bool = False,
    ) -> list[SyncResult]:
        if data_types is None:
            requested = list(DATA_TYPES)
        else:
            requested = []
            for raw in data_types:
                name = normalize_type_name(raw)
                if name not in DATA_TYPES:
                    raise ValueError(
                        f"Unknown data type: {raw}. Valid types: {', '.join(DATA_TYPES)}"
                    )
                if name not in requested:
                    requested.append(name)
        results: list[SyncResult] = []
        for data_type in requested:
            results.append(
                await self._sync_one(
                    data_type,
                    start_date=start_date,
                    end_date=end_date,
                    full=full,
                )
            )
        return results

    async def _sync_one(
        self,
        data_type: str,
        *,
        start_date: str | None,
        end_date: str | None,
        full: bool,
    ) -> SyncResult:
        start, end = self.resolve_range(data_type, start_date, end_date, full=full)
        result = SyncResult(
            data_type=data_type,
            status="ok",
            start_date=start.isoformat(),
            end_date=end.isoformat(),
        )
        for chunk_start, chunk_end in _chunks(start, end, self.settings.chunk_days):
            try:
                fetched, written, buckets, cursor = await self._sync_chunk(
                    data_type, chunk_start, chunk_end
                )
            except Exception as exc:
                message = f"{type(exc).__name__}: {exc}"
                logger.warning(
                    "Sync failed for %s %s..%s: %s",
                    data_type,
                    chunk_start,
                    chunk_end,
                    message,
                )
                self.db.record_sync_error(self.user_id, data_type, message)
                result.status = "error"
                result.error = message
                return result
            result.fetched += fetched
            result.written += written
            result.buckets += buckets
            if cursor is not None:
                result.last_source_ts = (
                    max(result.last_source_ts, cursor)
                    if result.last_source_ts is not None
                    else cursor
                )
        return result

    async def _sync_chunk(
        self, data_type: str, chunk_start: date, chunk_end: date
    ) -> tuple[int, int, int, int]:
        cs, ce = chunk_start.isoformat(), chunk_end.isoformat()
        if data_type == "activity":
            return await self._sync_activity_chunk(cs, ce)
        if data_type == "sleep":
            items = await self.client.fetch_key("sleep", cs, ce)
            return self._persist_chunk(
                data_type,
                {"sleep": items},
                parse=lambda: parse_sleep_items(self.user_id, items),
                cs=cs,
                ce=ce,
            )
        if data_type == "heart_rate":
            normal, resting = await asyncio.gather(
                self.client.fetch_key("heart_rate", cs, ce),
                self.client.fetch_key("resting_heart_rate", cs, ce),
            )
            return self._persist_chunk(
                data_type,
                {"heart_rate": normal, "resting_heart_rate": resting},
                parse=lambda: (
                    parse_heart_rate_items(self.user_id, normal)
                    + parse_heart_rate_items(self.user_id, resting, resting=True)
                ),
                cs=cs,
                ce=ce,
            )
        if data_type == "spo2":
            items = await self.client.fetch_key("spo2", cs, ce)
            return self._persist_chunk(
                data_type,
                {"spo2": items},
                parse=lambda: parse_spo2_items(self.user_id, items),
                cs=cs,
                ce=ce,
            )
        if data_type == "stress":
            items = await self.client.fetch_key("stress", cs, ce)
            return self._persist_chunk(
                data_type,
                {"stress": items},
                parse=lambda: parse_stress_items(self.user_id, items),
                cs=cs,
                ce=ce,
            )
        if data_type == "body":
            items = await self.client.fetch_key("weight", cs, ce)
            return self._persist_chunk(
                data_type,
                {"weight": items},
                parse=lambda: parse_body_items(self.user_id, items),
                cs=cs,
                ce=ce,
            )
        if data_type == "workouts":
            items = await self.client.fetch_sport_records(cs, ce)
            return self._persist_chunk(
                data_type,
                {"workouts": items},
                parse=lambda: parse_workout_items(self.user_id, items),
                cs=cs,
                ce=ce,
            )
        if data_type == "abnormal_heart_beat":
            items = await self.client.fetch_key("abnormal_heart_beat", cs, ce)
            return self._persist_chunk(
                data_type,
                {"abnormal_heart_beat": items},
                parse=lambda: parse_abnormal_heart_beat_items(self.user_id, items),
                cs=cs,
                ce=ce,
            )
        raise ValueError(f"Unsupported data type: {data_type}")

    def _write_normalized(
        self,
        conn,
        data_type: str,
        rows: list[Any],
    ) -> int:
        if data_type == "sleep":
            return self.db.upsert_sleep(conn, rows)
        if data_type == "heart_rate":
            return self.db.upsert_heart_rate(conn, rows)
        if data_type == "spo2":
            return self.db.upsert_spo2(conn, rows)
        if data_type == "stress":
            return self.db.upsert_stress(conn, rows)
        if data_type == "body":
            return self.db.upsert_body(conn, rows)
        if data_type == "workouts":
            return self.db.upsert_workouts(conn, rows)
        if data_type == "abnormal_heart_beat":
            return self.db.upsert_abnormal_hr(conn, rows)
        raise ValueError(f"Unsupported data type: {data_type}")

    def _persist_chunk(
        self,
        data_type: str,
        items_by_key: dict[str, list[dict]],
        *,
        parse,
        cs: str,
        ce: str,
    ) -> tuple[int, int, int, int]:
        raw_records = []
        for key, items in items_by_key.items():
            for item in items:
                raw_records.append(make_raw_record(self.user_id, key, item))
        rows = parse()
        chunk_end_ts = date_range_to_timestamps(cs, ce, self.settings.region)[1]
        max_source_ts = max(
            (r.source_time for r in raw_records),
            default=chunk_end_ts,
        )
        previous = self._previous_cursor(data_type)
        cursor = max(previous or 0, max_source_ts, chunk_end_ts)
        with self.db.transaction() as conn:
            self.db.upsert_raw_records(conn, raw_records)
            written = self._write_normalized(conn, data_type, rows)
            self.db.set_sync_state(conn, self.user_id, data_type, cursor)
        return len(raw_records), written, 0, cursor

    async def _sync_activity_chunk(self, cs: str, ce: str) -> tuple[int, int, int, int]:
        # Match Mi Fitness app behavior: include the previous local day and
        # two following days so delayed uploads and cross-midnight records are
        # still attributable to their measured day.
        start_d = date.fromisoformat(cs)
        end_d = date.fromisoformat(ce)
        fetch_start = (start_d - timedelta(days=1)).isoformat()
        fetch_end = (end_d + timedelta(days=2)).isoformat()
        steps, calories = await asyncio.gather(
            self.client.fetch_key("steps", fetch_start, fetch_end),
            self.client.fetch_key("calories", fetch_start, fetch_end),
        )
        raw_records = [make_raw_record(self.user_id, "steps", item) for item in steps] + [
            make_raw_record(self.user_id, "calories", item) for item in calories
        ]
        # Rebuild every day of this chunk (clears stale buckets on empty days)
        # plus any earlier local day that received a late-arriving record.
        dates = {
            (start_d + timedelta(days=offset)).isoformat()
            for offset in range((end_d - start_d).days + 1)
        }
        dates.update(r.local_date for r in raw_records)

        chunk_end_ts = date_range_to_timestamps(cs, ce, self.settings.region)[1]
        max_source_ts = max((r.source_time for r in raw_records), default=chunk_end_ts)
        previous = self._previous_cursor("activity")
        cursor = max(previous or 0, max_source_ts, chunk_end_ts)
        bucket_count = 0
        with self.db.transaction() as conn:
            self.db.upsert_raw_records(conn, raw_records)
            for local_date in sorted(dates):
                bucket_count += self.db.rebuild_activity_day(conn, self.user_id, local_date)
            self.db.set_sync_state(conn, self.user_id, "activity", cursor)
        return len(raw_records), bucket_count, bucket_count, cursor
