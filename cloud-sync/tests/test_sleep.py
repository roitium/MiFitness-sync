from __future__ import annotations

import json

from kairo_sync.db import Database
from kairo_sync.normalize import make_raw_record, parse_sleep_item

from .helpers import full_sleep_payload, local_epoch, sleep_item


def test_sleep_row_keeps_all_hrv_and_recovery_fields() -> None:
    payload = full_sleep_payload()
    item = sleep_item(payload, item_time=payload["wake_up_time"])
    row = parse_sleep_item("u1", item)
    assert row is not None
    assert row.start_ts == payload["bedtime"]
    assert row.end_ts == payload["wake_up_time"]
    assert row.local_date == "2026-12-20"
    assert row.duration_min == 480
    assert row.asleep_min == 420
    assert row.awake_min == 60
    assert row.deep_min == 60
    assert row.light_min == 240
    assert row.rem_min == 120
    assert row.is_nap is False
    assert row.avg_hrv == 55.0
    assert row.hrv_median == 56.0
    assert row.min_hrv == 19.0
    assert row.max_hrv == 98.0
    assert row.hrv_std == 4.5
    assert row.hrv_lower_quantile == 34.0
    assert row.hrv_upper_quantile == 76.0
    assert row.hrv_base_min == 35.0
    assert row.hrv_base_max == 66.0
    assert row.hrv_analysis_ts == payload["hrv_analysis_timestamp"]
    assert row.avg_breath == 16.4
    assert (row.avg_hr, row.min_hr, row.max_hr) == (61, 52, 80)
    assert (row.avg_spo2, row.min_spo2, row.max_spo2) == (96, 92, 98)
    assert row.sleep_efficiency == 0.91
    assert row.awake_count == 2
    assert row.sleep_algorithm_version == "1.2"
    stages = json.loads(row.stages_json)
    assert [stage["stage"] for stage in stages] == ["deep", "light", "rem", "awake"]
    assert sum(stage["minutes"] for stage in stages) == 480


def test_sleep_nap_heuristic_and_explicit_override() -> None:
    start = local_epoch("2026-12-20T13:00:00")
    end = local_epoch("2026-12-20T14:20:00")
    nap_payload = {
        "bedtime": start,
        "wake_up_time": end,
        "sleep_deep_duration": 0,
        "sleep_light_duration": 0,
        "sleep_rem_duration": 0,
        "items": [],
    }
    row = parse_sleep_item("u1", sleep_item(nap_payload, item_time=end))
    assert row is not None and row.is_nap is True
    assert row.duration_min == 80

    nap_payload["is_nap"] = False
    row = parse_sleep_item("u1", sleep_item(nap_payload, item_time=end))
    assert row is not None and row.is_nap is False


def test_missing_hrv_fields_are_null() -> None:
    start = local_epoch("2026-12-20T01:00:00")
    end = local_epoch("2026-12-20T02:30:00")
    payload = {"bedtime": start, "wake_up_time": end}
    row = parse_sleep_item("u1", sleep_item(payload, item_time=end))
    assert row is not None
    assert row.avg_hrv is None
    assert row.hrv_median is None
    assert row.hrv_analysis_ts is None


def test_sleep_hrv_persists_and_rebuilds_from_raw(tmp_path) -> None:
    db = Database(tmp_path / "health.db")
    db.init()
    payload = full_sleep_payload()
    item = sleep_item(payload, item_time=payload["wake_up_time"])
    raw = make_raw_record("u1", "sleep", item)
    row = parse_sleep_item("u1", item)
    assert row is not None
    with db.transaction() as conn:
        db.upsert_raw_records(conn, [raw])
        db.upsert_sleep(conn, [row])
    stored = db.query_sleep("u1", "2026-12-20", "2026-12-20")
    assert len(stored) == 1
    assert stored[0]["avg_hrv"] == 55.0
    assert stored[0]["hrv_median"] == 56.0
    assert stored[0]["avg_breath"] == 16.4

    with db.transaction() as conn:
        conn.execute("DELETE FROM sleep_sessions")
    counts = db.rebuild_from_raw("u1")
    assert counts["sleep"] == 1
    restored = db.query_sleep("u1", "2026-12-20", "2026-12-20")
    assert restored[0]["avg_hrv"] == 55.0
    assert restored[0]["hrv_median"] == 56.0
