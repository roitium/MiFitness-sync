from __future__ import annotations

import json
from datetime import datetime, timedelta, timezone


def local_epoch(value: str, offset_hours: int = 8) -> int:
    tz = timezone(timedelta(hours=offset_hours))
    return int(datetime.fromisoformat(value).replace(tzinfo=tz).timestamp())


def activity_item(
    measured: str,
    *,
    uploaded: str | None = None,
    offset_hours: int = 8,
    sid: str = "band",
    key: str = "steps",
    zone_name: str = "Asia/Shanghai",
    **payload,
) -> dict:
    return {
        "sid": sid,
        "key": key,
        "zone_offset": offset_hours * 3600,
        "zone_name": zone_name,
        "time": local_epoch(uploaded or measured, offset_hours),
        "value": {"time": local_epoch(measured, offset_hours), **payload},
    }


def sleep_item(payload: dict, *, item_time: int, sid: str = "2198385973") -> dict:
    return {
        "sid": sid,
        "key": "sleep",
        "zone_offset": 28800,
        "zone_name": "Asia/Shanghai",
        "time": item_time,
        "value": json.dumps(payload, ensure_ascii=False),
    }


def full_sleep_payload() -> dict:
    start = local_epoch("2026-12-19T23:30:00")
    end = local_epoch("2026-12-20T07:30:00")
    return {
        "bedtime": start,
        "wake_up_time": end,
        "sleep_deep_duration": 60,
        "sleep_light_duration": 240,
        "sleep_rem_duration": 120,
        "sleep_awake_duration": 60,
        "sleep_efficiency": 0.91,
        "sleep_algorithm_version": "1.2",
        "awake_count": 2,
        "avg_breath": 16.4,
        "avg_hr": 61,
        "min_hr": 52,
        "max_hr": 80,
        "avg_spo2": 96,
        "min_spo2": 92,
        "max_spo2": 98,
        "avg_hrv": 55,
        "hrv_median": 56,
        "min_hrv": 19,
        "max_hrv": 98,
        "hrv_std": 4.5,
        "hrv_lower_quantile": 34,
        "hrv_upper_quantile": 76,
        "hrv_base_min": 35,
        "hrv_base_max": 66,
        "hrv_analysis_timestamp": end + 120,
        "items": [
            {
                "start_time": start,
                "end_time": start + 3600,
                "state": 2,
            },
            {
                "start_time": start + 3600,
                "end_time": start + 3600 + 240 * 60,
                "state": 3,
            },
            {
                "start_time": start + 3600 + 240 * 60,
                "end_time": start + 3600 + 360 * 60,
                "state": 4,
            },
            {
                "start_time": start + 3600 + 360 * 60,
                "end_time": end,
                "state": 5,
            },
        ],
    }
