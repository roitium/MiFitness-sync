from __future__ import annotations

import struct

VALUE = int | float | str

ALGO_HEARTRATE_TOPICS = frozenset(f"algo_heartrate{index}" for index in range(7))
MULTI_RECORD_TOPICS = frozenset({"algo_wrist_tilt0", "algo_sleep0"})
PROBE_FIELD_TOPICS = ALGO_HEARTRATE_TOPICS | {
    "algo_af0",
    "algo_actigraphy0",
    "algo_hrv1",
    "algo_off_body0",
    "algo_osahs0",
    "algo_pedometer0",
    "algo_stress1",
    "algo_vitality0",
    "board_temp0",
    "daily_report0",
    "topic_data_hr0",
    "topic_data_stress0",
    "topic_data_vigor0",
}

_DAILY_REPORT = struct.Struct("<IIHBBII6B4xH2xBBIIBBHH4BH5B3x")


def decode_probe_records(topic: str, payload: bytes) -> list[tuple[VALUE, ...]] | None:
    if topic in ALGO_HEARTRATE_TOPICS:
        return [_decode_algo_heartrate(payload)]
    if topic == "algo_af0":
        return [_decode_algo_af(payload)]
    if topic == "algo_actigraphy0":
        return [_decode_algo_actigraphy(payload)]
    if topic == "algo_hrv1":
        return [_decode_algo_hrv1(payload)]
    if topic == "algo_off_body0":
        return [_decode_algo_off_body(payload)]
    if topic == "algo_osahs0":
        return [_decode_algo_osahs(payload)]
    if topic == "algo_pedometer0":
        return [_decode_algo_pedometer(payload)]
    if topic == "algo_sleep0":
        return _decode_algo_sleep(payload)
    if topic == "algo_stress1":
        return [_decode_algo_stress1(payload)]
    if topic == "algo_vitality0":
        return [_decode_algo_vitality(payload)]
    if topic == "algo_wrist_tilt0":
        return _decode_algo_wrist_tilt(payload)
    if topic == "board_temp0":
        return [_decode_board_temp(payload)]
    if topic == "daily_report0":
        return [_decode_daily_report(payload)]
    if topic == "topic_data_hr0":
        return [_decode_topic_data_hr(payload)]
    if topic == "topic_data_stress0":
        return [_decode_topic_data_stress(payload)]
    if topic == "topic_data_vigor0":
        return [_decode_topic_data_vigor(payload)]
    return None


def _require_size(payload: bytes, size: int, topic: str) -> None:
    if len(payload) != size:
        raise ValueError(f"{topic}: expected {size} bytes, got {len(payload)}")


def _require_multiple(payload: bytes, record_size: int, topic: str) -> None:
    if len(payload) == 0 or len(payload) % record_size != 0:
        raise ValueError(
            f"{topic}: payload length {len(payload)} is not a non-zero multiple of {record_size}"
        )


def _decode_algo_heartrate(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 24, "algo_heartrate")
    return struct.unpack("<Q4I", payload)


def _decode_algo_off_body(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 16, "algo_off_body0")
    return struct.unpack("<QB7x", payload)


def _decode_algo_pedometer(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 32, "algo_pedometer0")
    return struct.unpack("<Q2I2HI8x", payload)


def _decode_algo_stress1(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 16, "algo_stress1")
    return struct.unpack("<QBB6x", payload)


def _decode_algo_hrv1(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 56, "algo_hrv1")
    return struct.unpack(
        "<BxH4xQBx5H4xQ2H4xBxHH2x",
        payload,
    )


def _decode_algo_af(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 32, "algo_af0")
    return struct.unpack("<QQQB7x", payload)


def _decode_algo_osahs(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 24, "algo_osahs0")
    return struct.unpack("<B3xI4xII4x", payload)


def _decode_algo_actigraphy(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 16, "algo_actigraphy0")
    return struct.unpack("<QHHB3x", payload)


def _decode_algo_vitality(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 56, "algo_vitality0")
    return struct.unpack("<Q5fHBx3fBB2xfBB2x", payload)


def _decode_algo_sleep(payload: bytes) -> list[tuple[VALUE, ...]]:
    _require_multiple(payload, 64, "algo_sleep0")
    records: list[tuple[VALUE, ...]] = []
    for offset in range(0, len(payload), 64):
        record = payload[offset : offset + 64]
        code = record[0]
        if code == 1:
            duration, start, end = struct.unpack_from("<III", record, 12)
            in_bed, latency, efficiency = struct.unpack_from("<HHB", record, 26)
            on_bed, off_bed = struct.unpack_from("<QQ", record, 32)
            light, rem, deep = struct.unpack_from("<HHH", record, 50)
            records.append((code, "-", record[8], duration, start, end, in_bed, latency,
                            efficiency, on_bed, off_bed, light, rem, deep))
        else:
            timestamp = struct.unpack_from("<I", record, 8)[0] if code in (0, 2, 3, 4, 5) else "-"
            records.append((code, timestamp, *("-",) * 12))
    return records


def _decode_algo_wrist_tilt(payload: bytes) -> list[tuple[VALUE, ...]]:
    _require_multiple(payload, 16, "algo_wrist_tilt0")
    return [
        struct.unpack_from("<QI4x", payload, offset)
        for offset in range(0, len(payload), 16)
    ]


def _decode_board_temp(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 32, "board_temp0")
    return (struct.unpack_from("<f", payload, 16)[0],)


def _decode_daily_report(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 64, "daily_report0")
    fields = _DAILY_REPORT.unpack(payload)
    stand_bitmap = int.from_bytes(payload[26:29], "little")
    return (*fields[:13], stand_bitmap, *fields[13:])


def _decode_topic_data_hr(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 28, "topic_data_hr0")
    return struct.unpack("<3I4B5H2x", payload)


def _decode_topic_data_stress(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 16, "topic_data_stress0")
    return struct.unpack("<IBB4H2x", payload)


def _decode_topic_data_vigor(payload: bytes) -> tuple[VALUE, ...]:
    _require_size(payload, 24, "topic_data_vigor0")
    return struct.unpack("<QIffHH", payload)


TOPIC_COLUMNS = {
    **{
        topic: (
            "timestamp_unix_us",
            "hr_bpm",
            "hr_zone",
            "zone_upper",
            "zone_lower",
        )
        for topic in ALGO_HEARTRATE_TOPICS
    },
    "algo_af0": (
        "published_unix_us",
        "event_start_unix_us",
        "event_end_unix_us",
        "event_type",
    ),
    "algo_actigraphy0": (
        "timestamp_unix_ns",
        "light_raw",
        "motion_raw",
        "valid_flag",
    ),
    "algo_hrv1": (
        "cycle_status",
        "rmssd_ms",
        "cycle_timestamp_unix_s",
        "night_status",
        "night_average_ms",
        "night_std_slot",
        "night_p50_ms",
        "night_p10_ms",
        "night_p90_ms",
        "night_timestamp_unix_s",
        "night_min_ms",
        "night_max_ms",
        "baseline_status",
        "baseline_upper_ms",
        "baseline_lower_ms",
    ),
    "algo_off_body0": ("timestamp_unix_ms", "worn_state"),
    "algo_osahs0": (
        "event_code",
        "field4_u32",
        "field12_unix_s",
        "field16_unix_s",
    ),
    "algo_pedometer0": (
        "driver_timestamp_us",
        "primary_count",
        "second_count",
        "primary_delta",
        "second_delta",
        "cadence_spm",
    ),
    "algo_sleep0": (
        "event_code", "event_timestamp_unix_s", "report_flag", "sleep_duration_sec",
        "sleep_start_unix_s", "sleep_end_unix_s", "in_bed_minutes", "sleep_latency_minutes",
        "efficiency_pct", "on_bed_unix_s", "off_bed_unix_s", "light_minutes", "rem_minutes", "deep_minutes",
    ),
    "algo_stress1": ("timestamp_unix_us", "stress_score", "status_code"),
    "algo_vitality0": (
        "day_start_unix_s",
        "low_score",
        "moderate_score",
        "high_score",
        "seven_day_score",
        "today_score",
        "advice_minutes",
        "target_stage",
        "low_minutes",
        "moderate_minutes",
        "high_minutes",
        "update_flag",
        "publish_param45",
        "internal_score",
        "publish_param52",
        "reset_flag",
    ),
    "algo_wrist_tilt0": ("timestamp_unix_us", "state_code"),
    "board_temp0": ("temperature_c",),
    "daily_report0": (
        "minute_timestamp_unix_s",
        "steps",
        "active_calories_kcal",
        "current_hr_bpm",
        "resting_hr_bpm",
        "max_hr_timestamp_unix_s",
        "min_hr_timestamp_unix_s",
        "max_hr_bpm",
        "min_hr_bpm",
        "avg_hr_bpm",
        "avg_stress",
        "max_stress",
        "min_stress",
        "stand_bitmap",
        "total_calories_kcal",
        "current_spo2_pct",
        "avg_spo2_pct",
        "max_spo2_timestamp_unix_s",
        "min_spo2_timestamp_unix_s",
        "max_spo2_pct",
        "min_spo2_pct",
        "training_day_raw",
        "training_week_raw",
        "training_advance_raw",
        "low_vitality_score",
        "moderate_vitality_score",
        "high_vitality_score",
        "seven_day_vitality_score",
        "vitality_advice_flag",
        "vitality_advice_minutes",
        "low_activity_minutes",
        "moderate_activity_minutes",
        "high_activity_minutes",
    ),
    "topic_data_hr0": (
        "ts0_unix_s",
        "ts1_unix_s",
        "ts2_unix_s",
        "latest_bpm",
        "max_bpm",
        "min_bpm",
        "ui_zone",
        "extreme_count",
        "anaerobic_count",
        "aerobic_count",
        "fat_burn_count",
        "warm_up_count",
    ),
    "topic_data_stress0": (
        "unix_s",
        "stress_score",
        "stress_level",
        "severe_count",
        "moderate_count",
        "mild_count",
        "relaxed_count",
    ),
    "topic_data_vigor0": (
        "timestamp_unix_us",
        "steps",
        "distance_m",
        "calories_kcal",
        "exercise_min",
        "stand_count",
    ),
}
