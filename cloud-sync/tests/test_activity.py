from __future__ import annotations

import pytest

from kairo_sync.db import Database
from kairo_sync.normalize import (
    InvalidRecordError,
    build_activity_buckets,
    make_raw_record,
)

from .helpers import activity_item, local_epoch


def bucket_start(local_value: str) -> int:
    return local_epoch(local_value)


def test_half_hour_boundaries_and_local_date() -> None:
    items = [
        activity_item("2026-12-20T08:01:00", steps=10, distance=8, calories=1),
        activity_item("2026-12-20T08:29:59", steps=20, distance=16, calories=2),
        activity_item("2026-12-20T08:30:00", steps=40, distance=30, calories=4),
    ]
    buckets = build_activity_buckets("u1", items, [])
    assert [b.bucket_start_ts for b in buckets] == [
        bucket_start("2026-12-20T08:00:00"),
        bucket_start("2026-12-20T08:30:00"),
    ]
    assert [b.steps for b in buckets] == [30, 40]
    assert [b.local_date for b in buckets] == ["2026-12-20", "2026-12-20"]


def test_cross_midnight_buckets_stay_on_their_local_day() -> None:
    items = [
        activity_item("2026-12-19T23:50:00", steps=100, distance=70, calories=5),
        activity_item("2026-12-20T00:10:00", steps=50, distance=35, calories=2),
    ]
    buckets = build_activity_buckets("u1", items, [])
    assert [(b.local_date, b.steps) for b in buckets] == [
        ("2026-12-19", 100),
        ("2026-12-20", 50),
    ]
    assert buckets[0].bucket_start_ts == local_epoch("2026-12-19T23:30:00")
    assert buckets[1].bucket_start_ts == local_epoch("2026-12-20T00:00:00")


def test_multi_source_dedup_picks_one_winner_per_bucket() -> None:
    items = [
        activity_item("2026-12-20T10:01:00", sid="band", steps=100, distance=80, calories=5),
        activity_item("2026-12-20T10:20:00", sid="band", steps=200, distance=160, calories=8),
        activity_item("2026-12-20T10:05:00", sid="phone", steps=250, distance=200, calories=10),
        activity_item("2026-12-20T10:31:00", sid="band", steps=50, distance=40, calories=2),
        activity_item("2026-12-20T10:35:00", sid="phone", steps=90, distance=72, calories=4),
    ]
    buckets = build_activity_buckets("u1", items, [])
    assert [b.steps for b in buckets] == [300, 90]
    assert [b.steps_sid for b in buckets] == ["band", "phone"]
    assert [b.distance_m for b in buckets] == [240.0, 72.0]
    # No calories stream: active calories fall back to winning steps source.
    assert [b.active_kcal for b in buckets] == [13.0, 4.0]
    assert [b.active_kcal_source for b in buckets] == ["steps", "steps"]


def test_calories_stream_overrides_and_uses_own_source_dedup() -> None:
    steps = [
        activity_item("2026-12-20T10:01:00", sid="band", steps=100, distance=80, calories=5),
    ]
    calories = [
        activity_item("2026-12-20T10:02:00", sid="band", key="calories", calories=20),
        activity_item("2026-12-20T10:03:00", sid="phone", key="calories", calories=35),
        activity_item("2026-12-20T10:04:00", sid="phone", key="calories", calories=5),
        activity_item("2026-12-20T10:40:00", sid="band", key="calories", calories=7),
    ]
    buckets = build_activity_buckets("u1", steps, calories)
    assert len(buckets) == 2
    first, second = buckets
    assert first.steps == 100
    assert first.active_kcal == 40.0
    assert first.active_kcal_source == "calories"
    assert first.calorie_sid == "phone"
    # A calories-only bucket has no step observation; NULL distinguishes it from 0.
    assert second.steps is None
    assert second.step_record_count == 0
    assert second.active_kcal == 7.0
    assert second.calorie_record_count == 1


def test_explicit_zero_steps_is_recorded() -> None:
    items = [activity_item("2026-12-20T10:01:00", steps=0, distance=0, calories=0)]
    buckets = build_activity_buckets("u1", items, [])
    assert buckets[0].steps == 0
    assert buckets[0].steps_sid == "band"
    assert buckets[0].step_record_count == 1


def test_non_integer_steps_raise() -> None:
    items = [activity_item("2026-12-20T10:01:00", steps=12.5)]
    with pytest.raises(InvalidRecordError) as exc_info:
        build_activity_buckets("u1", items, [])
    assert exc_info.value.category == "invalid_step_count"


def test_rebuild_day_is_idempotent_and_handles_revisions(tmp_path) -> None:
    db = Database(tmp_path / "health.db")
    db.init()
    user = "u1"
    day = "2026-12-20"
    first = [
        make_raw_record(user, "steps", activity_item("2026-12-20T10:01:00", steps=100)),
        make_raw_record(
            user,
            "calories",
            activity_item("2026-12-20T10:02:00", key="calories", calories=12),
        ),
    ]
    with db.transaction() as conn:
        db.upsert_raw_records(conn, first)
        assert db.rebuild_activity_day(conn, user, day) == 1
        assert db.rebuild_activity_day(conn, user, day) == 1
    rows = db.query_daily_activity(user, day, day)
    assert rows == [
        {
            "local_date": day,
            "steps": 100,
            "steps_recorded": 1,
            "distance_m": 0.0,
            "active_kcal": 12.0,
            "bucket_count": 1,
        }
    ]
    # Cloud revision for the same record updates the bucket in place.
    revised = make_raw_record(user, "steps", activity_item("2026-12-20T10:01:00", steps=150))
    with db.transaction() as conn:
        db.upsert_raw_records(conn, [revised])
        db.rebuild_activity_day(conn, user, day)
    rows = db.query_daily_activity(user, day, day)
    assert rows[0]["steps"] == 150
    assert rows[0]["bucket_count"] == 1

    # A newly added bucket on another day works independently.
    with db.transaction() as conn:
        db.upsert_raw_records(
            conn,
            [
                make_raw_record(
                    user,
                    "steps",
                    activity_item("2026-12-20T10:31:00", steps=25),
                )
            ],
        )
        db.rebuild_activity_day(conn, user, day)
    rows = db.query_daily_activity(user, day, day)
    assert rows[0]["steps"] == 175
    assert rows[0]["bucket_count"] == 2
