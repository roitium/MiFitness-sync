from __future__ import annotations

from datetime import date, timedelta

import pytest

from kairo_sync.config import Settings, date_range_to_timestamps
from kairo_sync.db import Database
from kairo_sync.sync import DATA_TYPES, SyncEngine

from .helpers import activity_item, full_sleep_payload, sleep_item


class FakeCloud:
    def __init__(self, pools: dict[str, list[dict]] | None = None):
        # Keep the original list references so tests can mutate them as the
        # simulated cloud receives new uploads.
        self.pools = pools if pools is not None else {}
        self.calls: list[tuple[str, str, str]] = []

    def get_user_id(self) -> str:
        return "u1"

    async def fetch_key(self, key: str, start_date: str, end_date: str) -> list[dict]:
        self.calls.append((key, start_date, end_date))
        start_ts, end_ts = date_range_to_timestamps(start_date, end_date, "cn")
        return [item for item in self.pools.get(key, []) if start_ts <= item["time"] <= end_ts]

    async def fetch_sport_records(self, start_date: str, end_date: str) -> list[dict]:
        return await self.fetch_key("workouts", start_date, end_date)


def make_settings(tmp_path, *, chunk_days: int = 1) -> Settings:
    return Settings(
        data_dir=tmp_path,
        region="cn",
        default_lookback_days=7,
        chunk_days=chunk_days,
        incremental_overlap_days=2,
    )


@pytest.mark.asyncio
async def test_activity_late_uploads_rebuild_measured_day(tmp_path) -> None:
    first, second, third = "2026-12-19", "2026-12-20", "2026-12-21"
    steps = [
        activity_item(f"{first}T12:00:00", uploaded=f"{first}T12:05:00", steps=3000, distance=1800),
        activity_item(f"{first}T23:45:00", uploaded=f"{second}T00:05:00", steps=200, distance=120),
    ]
    calories = [
        activity_item(
            f"{first}T12:00:00",
            uploaded=f"{first}T12:05:00",
            key="calories",
            calories=100,
        ),
        activity_item(
            f"{first}T23:45:00",
            uploaded=f"{second}T00:05:00",
            key="calories",
            calories=8,
        ),
    ]
    cloud = FakeCloud({"steps": steps, "calories": calories})
    db = Database(tmp_path / "health.db")
    db.init()
    engine = SyncEngine(cloud, db, make_settings(tmp_path))

    results = await engine.sync(["activity"], start_date=first, end_date=first)
    assert results[0].status == "ok"
    # Fetch padded window includes the record measured on `first` but uploaded on `second`.
    assert db.query_daily_activity("u1", first, third) == [
        {
            "local_date": first,
            "steps": 3200,
            "steps_recorded": 1,
            "distance_m": 1920.0,
            "active_kcal": 108.0,
            "bucket_count": 2,
        }
    ]

    # Later uploads for the same measured day arrive; incremental sync revisits it.
    steps.extend(
        [
            activity_item(
                f"{first}T23:20:00",
                uploaded=f"{second}T18:00:00",
                steps=300,
                distance=180,
            ),
            activity_item(
                f"{second}T12:00:00",
                uploaded=f"{second}T12:05:00",
                steps=1500,
                distance=900,
            ),
        ]
    )
    calories.extend(
        [
            activity_item(
                f"{first}T23:20:00",
                uploaded=f"{second}T18:00:00",
                key="calories",
                calories=12,
            ),
            activity_item(
                f"{second}T12:00:00",
                uploaded=f"{second}T12:05:00",
                key="calories",
                calories=50,
            ),
        ]
    )
    result = await engine.sync(["activity"], end_date=second)
    assert result[0].status == "ok"
    daily = db.query_daily_activity("u1", first, second)
    assert daily[0]["steps"] == 3500
    assert daily[0]["active_kcal"] == 120.0
    assert daily[1]["steps"] == 1500
    assert daily[1]["active_kcal"] == 50.0

    # One more revision of the same day is picked up again by the overlap window.
    steps.append(
        activity_item(
            f"{first}T23:20:00",
            uploaded=f"{second}T19:00:00",
            steps=100,
            distance=60,
        )
    )
    await engine.sync(["activity"], end_date=second)
    daily = db.query_daily_activity("u1", first, first)
    assert daily[0]["steps"] == 3600


@pytest.mark.asyncio
async def test_sync_sleep_and_rebuild_preserves_hrv(tmp_path) -> None:
    payload = full_sleep_payload()
    item = sleep_item(payload, item_time=payload["wake_up_time"])
    cloud = FakeCloud({"sleep": [item]})
    db = Database(tmp_path / "health.db")
    db.init()
    engine = SyncEngine(cloud, db, make_settings(tmp_path))
    result = await engine.sync(["sleep"], start_date="2026-12-20", end_date="2026-12-20")
    assert result[0].status == "ok"
    assert result[0].written == 1
    rows = db.query_sleep("u1", "2026-12-20", "2026-12-20")
    assert rows[0]["avg_hrv"] == 55.0
    assert rows[0]["hrv_median"] == 56.0

    with db.transaction() as conn:
        conn.execute("DELETE FROM sleep_sessions")
    counts = db.rebuild_from_raw("u1")
    assert counts["sleep"] == 1
    assert db.query_sleep("u1")[0]["avg_hrv"] == 55.0


@pytest.mark.asyncio
async def test_heart_rate_combines_normal_and_resting(tmp_path) -> None:
    t1 = int(date_range_to_timestamps("2026-12-20", "2026-12-20", "cn")[0]) + 3600
    normal = [
        {
            "time": t1,
            "sid": "band",
            "zone_offset": 28800,
            "zone_name": "Asia/Shanghai",
            "value": {"bpm": 72, "type": 0},
        },
        {
            "time": t1 + 60,
            "sid": "band",
            "zone_offset": 28800,
            "zone_name": "Asia/Shanghai",
            "value": {"bpm": 110, "type": 1},
        },
    ]
    resting = [
        {
            "time": t1 + 7200,
            "sid": "band",
            "zone_offset": 28800,
            "zone_name": "Asia/Shanghai",
            "value": {"bpm": 58, "date_time": t1 + 100},
        }
    ]
    cloud = FakeCloud({"heart_rate": normal, "resting_heart_rate": resting})
    db = Database(tmp_path / "health.db")
    db.init()
    engine = SyncEngine(cloud, db, make_settings(tmp_path))
    result = await engine.sync(["heart_rate"], start_date="2026-12-20", end_date="2026-12-20")
    assert result[0].status == "ok"
    rows = db.query_table("u1", "heart_rate")
    assert [(r["kind"], r["bpm"], r["ts"]) for r in rows] == [
        ("passive", 72, t1),
        ("active", 110, t1 + 60),
        ("resting", 58, t1 + 100),
    ]


@pytest.mark.asyncio
async def test_invalid_record_rolls_back_chunk_and_records_error(tmp_path) -> None:
    bad = activity_item("2026-12-20T10:01:00", steps="not-a-number")
    cloud = FakeCloud({"steps": [bad]})
    db = Database(tmp_path / "health.db")
    db.init()
    engine = SyncEngine(cloud, db, make_settings(tmp_path))
    result = await engine.sync(["activity"], start_date="2026-12-20", end_date="2026-12-20")
    assert result[0].status == "error"
    assert "invalid_field_type" in result[0].error
    assert db.status()["tables"]["raw_records"] == 0
    assert db.status()["tables"]["activity_buckets"] == 0
    state = db.get_sync_state("u1", "activity")
    assert state is not None and state["last_source_ts"] is None
    assert state["last_error"] is not None

    # Fix the payload and retry; the error flag clears and data lands.
    cloud.pools["steps"] = [activity_item("2026-12-20T10:01:00", steps=10, distance=8, calories=1)]
    retry = await engine.sync(["activity"], start_date="2026-12-20", end_date="2026-12-20")
    assert retry[0].status == "ok"
    assert db.get_sync_state("u1", "activity")["last_error"] is None
    assert db.query_daily_activity("u1")[0]["steps"] == 10


@pytest.mark.asyncio
async def test_incremental_overlap_and_full_flag(tmp_path) -> None:
    cloud = FakeCloud({})
    db = Database(tmp_path / "health.db")
    db.init()
    settings = make_settings(tmp_path)
    engine = SyncEngine(cloud, db, settings)
    await engine.sync(["sleep"], start_date="2026-12-10", end_date="2026-12-10")
    cursor = db.get_sync_state("u1", "sleep")["last_source_ts"]

    resolve_start, resolve_end = engine.resolve_range("sleep", None, "2026-12-20", full=False)
    expected_start = date.fromisoformat("2026-12-10") - timedelta(days=2)
    assert resolve_start == expected_start
    assert resolve_end == date.fromisoformat("2026-12-20")
    assert cursor is not None

    full_start, _ = engine.resolve_range("sleep", None, "2026-12-20", full=True)
    assert full_start == date.fromisoformat("2026-12-14")


@pytest.mark.asyncio
async def test_all_declared_types_are_supported(tmp_path) -> None:
    cloud = FakeCloud({})
    db = Database(tmp_path / "health.db")
    db.init()
    engine = SyncEngine(cloud, db, make_settings(tmp_path, chunk_days=7))
    results = await engine.sync(list(DATA_TYPES), start_date="2026-12-20", end_date="2026-12-20")
    assert [r.data_type for r in results] == list(DATA_TYPES)
    assert all(r.status == "ok" for r in results)
