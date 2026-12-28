"""Decode Xiaomi cloud records into normalized rows.

The cloud protocol and field semantics follow HUAYUE1024/mi-fitness-mcp-cn (MIT),
with two additions:

- sleep rows keep all HRV fields returned by the cloud (`avg_hrv`, `hrv_median`,
  min/max/quantiles/std/base and analysis timestamp);
- activity is persisted as local half-hour buckets instead of being collapsed
  into daily totals.
"""

from __future__ import annotations

import json
import math
from collections import defaultdict
from dataclasses import dataclass
from datetime import UTC, datetime
from typing import Any

from .config import local_date_for_ts

BUCKET_SECONDS = 1800


class InvalidRecordError(ValueError):
    """A record cannot be decoded; messages contain schema labels only."""

    def __init__(self, category: str, *, field: str, expected: str, received: object):
        super().__init__(category)
        self.category = category
        self.diagnostic = f"field={field}, expected={expected}, got={type(received).__name__}"


@dataclass(slots=True)
class RawRecord:
    user_id: str
    data_key: str
    source_time: int
    measured_ts: int
    local_date: str
    sid: str
    category: str
    zone_offset: int
    zone_name: str | None
    raw_json: str
    payload_json: str


@dataclass(slots=True)
class SleepRow:
    user_id: str
    sleep_id: str
    source_time: int
    start_ts: int
    end_ts: int
    local_date: str
    zone_offset: int
    timezone: str | None
    duration_min: int
    asleep_min: int
    awake_min: int
    deep_min: int | None
    light_min: int | None
    rem_min: int | None
    sleep_score: int | None
    is_nap: bool
    stages_json: str
    avg_hrv: float | None
    hrv_median: float | None
    min_hrv: float | None
    max_hrv: float | None
    hrv_std: float | None
    hrv_lower_quantile: float | None
    hrv_upper_quantile: float | None
    hrv_base_min: float | None
    hrv_base_max: float | None
    hrv_analysis_ts: int | None
    avg_breath: float | None
    avg_hr: int | None
    min_hr: int | None
    max_hr: int | None
    avg_spo2: int | None
    min_spo2: int | None
    max_spo2: int | None
    sleep_efficiency: float | None
    awake_count: int | None
    sleep_algorithm_version: str | None


@dataclass(slots=True)
class ActivityBucket:
    user_id: str
    bucket_start_ts: int
    local_date: str
    zone_offset: int
    zone_name: str | None
    steps: int | None
    distance_m: float | None
    step_calories_kcal: float | None
    active_kcal: float
    active_kcal_source: str
    steps_sid: str | None
    calorie_sid: str | None
    step_record_count: int
    calorie_record_count: int


@dataclass(slots=True)
class HeartRateRow:
    user_id: str
    kind: str
    ts: int
    bpm: int
    collected_ts: int
    zone_offset: int
    timezone: str | None


@dataclass(slots=True)
class Spo2Row:
    user_id: str
    ts: int
    spo2_pct: int
    collected_ts: int
    zone_offset: int
    timezone: str | None


@dataclass(slots=True)
class StressRow:
    user_id: str
    ts: int
    stress_score: int
    level: str
    collected_ts: int
    zone_offset: int
    timezone: str | None


@dataclass(slots=True)
class BodyRow:
    user_id: str
    ts: int
    weight_kg: float
    bmi: float | None
    body_fat_rate: float | None
    muscle_rate: float | None
    moisture_rate: float | None
    bone_mass: float | None
    visceral_fat: float | None
    basal_metabolism: int | None
    body_age: int | None
    zone_offset: int
    timezone: str | None


@dataclass(slots=True)
class WorkoutRow:
    user_id: str
    workout_id: str
    activity_type: str
    start_ts: int
    end_ts: int
    duration_min: int
    distance_m: float | None
    calories_kcal: float | None
    avg_hr: int | None
    max_hr: int | None
    avg_pace: float | None
    max_pace: float | None
    total_steps: int | None
    zone_offset: int
    timezone: str | None


@dataclass(slots=True)
class AbnormalHeartBeatRow:
    user_id: str
    start_ts: int
    end_ts: int
    duration_seconds: int
    zone_offset: int
    timezone: str | None


def parse_value(item: dict) -> dict[str, Any]:
    raw = item.get("value")
    if raw in (None, ""):
        return {}
    if isinstance(raw, str):
        try:
            raw = json.loads(raw)
        except (ValueError, RecursionError) as exc:
            raise InvalidRecordError(
                "invalid_json", field="value", expected="JSON object", received=raw
            ) from exc
    if raw is None:
        return {}
    if not isinstance(raw, dict):
        raise InvalidRecordError(
            "invalid_value_type", field="value", expected="object", received=raw
        )
    return raw


def _zone_offset(item: dict) -> int:
    try:
        return int(item.get("zone_offset") or 0)
    except (TypeError, ValueError):
        return 0


def _source_time(item: dict) -> int:
    try:
        return int(item.get("time"))
    except (TypeError, ValueError) as exc:
        raise InvalidRecordError(
            "invalid_timestamp", field="time", expected="Unix timestamp", received=item.get("time")
        ) from exc


def _optional_int(
    value: Any,
    *,
    field: str = "value",
    strict: bool = True,
    max_value: int | None = None,
) -> int | None:
    parsed = _optional_float(value, field=field, strict=strict)
    if parsed is None:
        return None
    result = int(parsed)
    if max_value is not None and result > max_value:
        return None
    return result


def _optional_float(
    value: Any,
    *,
    field: str = "value",
    strict: bool = True,
    max_value: float | None = None,
) -> float | None:
    if value is None or value == "":
        return None
    try:
        if isinstance(value, bool):
            raise TypeError
        parsed = float(value)
    except (TypeError, ValueError, OverflowError):
        if strict:
            raise InvalidRecordError(
                "invalid_field_type", field=field, expected="number", received=value
            ) from None
        return None
    if not math.isfinite(parsed) or parsed < 0:
        return None
    if max_value is not None and parsed > max_value:
        return None
    return parsed


def _optional_bool(value: Any) -> bool | None:
    if value is None or value == "":
        return None
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)) and value in (0, 1):
        return bool(value)
    if isinstance(value, str):
        norm = value.strip().lower()
        if norm in {"true", "1", "yes"}:
            return True
        if norm in {"false", "0", "no"}:
            return False
    raise InvalidRecordError(
        "invalid_field_type", field="is_nap", expected="bool|0/1|bool string", received=value
    )


def _first_positive_int(payload: dict, *keys: str) -> int | None:
    for key in keys:
        value = _optional_int(payload.get(key), field=key)
        if value:
            return value
    return None


def _raw_measured_ts(data_key: str, item: dict, payload: dict) -> int:
    source_time = _source_time(item)
    if data_key == "sleep":
        return (
            _first_positive_int(payload, "wake_up_time", "device_wake_up_time", "out_bed_timestamp")
            or source_time
        )
    if data_key == "resting_heart_rate":
        return _optional_int(payload.get("date_time"), field="date_time") or source_time
    if data_key in {"workouts", "sport_records", "abnormal_heart_beat"}:
        return _optional_int(payload.get("start_time"), field="start_time") or source_time
    return _optional_int(payload.get("time"), field="time") or source_time


def make_raw_record(
    user_id: str, data_key: str, item: dict, payload: dict | None = None
) -> RawRecord:
    payload = parse_value(item) if payload is None else payload
    source_time = _source_time(item)
    zone_offset = _zone_offset(item)
    measured_ts = _raw_measured_ts(data_key, item, payload)
    return RawRecord(
        user_id=user_id,
        data_key=data_key,
        source_time=source_time,
        measured_ts=measured_ts,
        local_date=local_date_for_ts(measured_ts, zone_offset),
        sid=str(item.get("sid") or ""),
        category=str(item.get("category") or ""),
        zone_offset=zone_offset,
        zone_name=item.get("zone_name"),
        raw_json=json.dumps(item, ensure_ascii=False),
        payload_json=json.dumps(payload, ensure_ascii=False),
    )


_SLEEP_STAGES = {2: "deep", 3: "light", 4: "rem", 5: "awake"}


def _sleep_stage_name(state: Any) -> str:
    try:
        code = int(state)
    except Exception:
        return "light"
    return _SLEEP_STAGES.get(code, "light")


def parse_sleep_item(user_id: str, item: dict) -> SleepRow | None:
    payload = parse_value(item)
    zone_offset = _zone_offset(item)
    sleep_start = _first_positive_int(payload, "bedtime", "device_bedtime", "bed_timestamp")
    sleep_end = _first_positive_int(
        payload, "wake_up_time", "device_wake_up_time", "out_bed_timestamp"
    ) or _optional_int(item.get("time"), field="time", strict=False)
    if not sleep_start or not sleep_end:
        return None

    span_minutes = max(0, (sleep_end - sleep_start) // 60)
    reported_awake = (
        _optional_int(payload.get("awake_duration"), field="awake_duration")
        or _optional_int(payload.get("sleep_awake_duration"), field="sleep_awake_duration")
        or 0
    )
    deep_reported = _optional_int(payload.get("sleep_deep_duration"), field="sleep_deep_duration")
    light_reported = _optional_int(
        payload.get("sleep_light_duration"), field="sleep_light_duration"
    )
    rem_reported = _optional_int(payload.get("sleep_rem_duration"), field="sleep_rem_duration")
    has_stage_totals = any(
        value is not None for value in (deep_reported, light_reported, rem_reported)
    )
    stage_asleep_sum = sum(
        value for value in (deep_reported, light_reported, rem_reported) if value is not None
    )

    segments = payload.get("items")
    if segments not in (None, "") and not isinstance(segments, list):
        raise InvalidRecordError(
            "invalid_field_type", field="items", expected="array", received=segments
        )
    stage_segments: list[dict[str, Any]] = []
    intervals: list[tuple[int, int, str]] = []
    complete = bool(segments)
    for segment in segments or []:
        if not isinstance(segment, dict):
            raise InvalidRecordError(
                "invalid_field_type", field="items[]", expected="object", received=segment
            )
        start = _optional_int(segment.get("start_time"), field="items[].start_time")
        end = _optional_int(segment.get("end_time"), field="items[].end_time")
        state = _optional_int(segment.get("state"), field="items[].state")
        if start is None or end is None or start >= end:
            complete = False
            continue
        if state not in _SLEEP_STAGES:
            complete = False
        stage = _sleep_stage_name(state)
        intervals.append((start, end, stage))
        stage_segments.append(
            {
                "start_ts": start,
                "end_ts": end,
                "state": state,
                "stage": stage,
                "minutes": (end - start) // 60,
            }
        )

    cursor = sleep_start
    for start, end, _ in sorted(intervals):
        if start != cursor:
            complete = False
            break
        cursor = end
    if complete and cursor == sleep_end:
        duration_minutes = sum(end - start for start, end, _ in intervals) // 60
        asleep_minutes = (
            sum(end - start for start, end, stage in intervals if stage != "awake") // 60
        )
        awake_minutes = duration_minutes - asleep_minutes
    else:
        duration_minutes = span_minutes
        awake_minutes = min(span_minutes, reported_awake)
        asleep_minutes = duration_minutes - awake_minutes

    if intervals:
        deep_min = sum(s["minutes"] for s in stage_segments if s["stage"] == "deep")
        light_min = sum(s["minutes"] for s in stage_segments if s["stage"] == "light")
        rem_min = sum(s["minutes"] for s in stage_segments if s["stage"] == "rem")
    else:
        deep_min, light_min, rem_min = deep_reported, light_reported, rem_reported

    explicit_nap = _optional_bool(payload.get("is_nap"))
    if explicit_nap is not None:
        is_nap = explicit_nap
    else:
        is_nap = (
            has_stage_totals
            and not stage_segments
            and asleep_minutes < 180
            and stage_asleep_sum == 0
        )

    sleep_id = f"{item.get('sid', user_id)}_{item.get('time', sleep_end)}"
    sleep_score = _optional_int(
        payload.get("score"), field="score", max_value=100
    ) or _optional_int(payload.get("sleep_score"), field="sleep_score", max_value=100)

    return SleepRow(
        user_id=user_id,
        sleep_id=sleep_id,
        source_time=_source_time(item),
        start_ts=sleep_start,
        end_ts=sleep_end,
        local_date=local_date_for_ts(sleep_end, zone_offset),
        zone_offset=zone_offset,
        timezone=item.get("zone_name") or payload.get("timezone"),
        duration_min=duration_minutes,
        asleep_min=asleep_minutes,
        awake_min=awake_minutes,
        deep_min=deep_min,
        light_min=light_min,
        rem_min=rem_min,
        sleep_score=sleep_score,
        is_nap=is_nap,
        stages_json=json.dumps(stage_segments, ensure_ascii=False),
        avg_hrv=_optional_float(payload.get("avg_hrv"), field="avg_hrv"),
        hrv_median=_optional_float(payload.get("hrv_median"), field="hrv_median"),
        min_hrv=_optional_float(payload.get("min_hrv"), field="min_hrv"),
        max_hrv=_optional_float(payload.get("max_hrv"), field="max_hrv"),
        hrv_std=_optional_float(payload.get("hrv_std"), field="hrv_std"),
        hrv_lower_quantile=_optional_float(
            payload.get("hrv_lower_quantile"), field="hrv_lower_quantile"
        ),
        hrv_upper_quantile=_optional_float(
            payload.get("hrv_upper_quantile"), field="hrv_upper_quantile"
        ),
        hrv_base_min=_optional_float(payload.get("hrv_base_min"), field="hrv_base_min"),
        hrv_base_max=_optional_float(payload.get("hrv_base_max"), field="hrv_base_max"),
        hrv_analysis_ts=_optional_int(
            payload.get("hrv_analysis_timestamp"), field="hrv_analysis_timestamp"
        ),
        avg_breath=_optional_float(payload.get("avg_breath"), field="avg_breath"),
        avg_hr=_optional_int(payload.get("avg_hr"), field="avg_hr"),
        min_hr=_optional_int(payload.get("min_hr"), field="min_hr"),
        max_hr=_optional_int(payload.get("max_hr"), field="max_hr"),
        avg_spo2=_optional_int(payload.get("avg_spo2"), field="avg_spo2"),
        min_spo2=_optional_int(payload.get("min_spo2"), field="min_spo2"),
        max_spo2=_optional_int(payload.get("max_spo2"), field="max_spo2"),
        sleep_efficiency=_optional_float(payload.get("sleep_efficiency"), field="sleep_efficiency"),
        awake_count=_optional_int(payload.get("awake_count"), field="awake_count"),
        sleep_algorithm_version=(
            str(payload["sleep_algorithm_version"])
            if payload.get("sleep_algorithm_version") is not None
            else None
        ),
    )


def parse_sleep_items(user_id: str, items: list[dict]) -> list[SleepRow]:
    rows: list[SleepRow] = []
    for item in items:
        row = parse_sleep_item(user_id, item)
        if row is not None:
            rows.append(row)
    return rows


def build_activity_buckets(
    user_id: str,
    step_items: list[dict],
    calorie_items: list[dict],
) -> list[ActivityBucket]:
    """Deduplicate multi-source activity records into local 30-minute buckets.

    Semantics match the Mi Fitness app aggregation:
    - aggregate per source id inside each bucket;
    - pick the source with the largest (steps, distance, calories) for steps;
    - for active calories prefer the `calories` stream when present, otherwise
      fall back to the winning steps record's calories.
    """
    step_buckets: dict[int, dict[str, dict[str, Any]]] = defaultdict(
        lambda: defaultdict(
            lambda: {
                "steps": 0,
                "has_steps": False,
                "distance": 0.0,
                "calories": 0.0,
                "count": 0,
                "zone_offset": 0,
                "zone_name": None,
            }
        )
    )
    for item in step_items:
        payload = parse_value(item)
        if not payload:
            continue
        source_time = _source_time(item)
        zone_offset = _zone_offset(item)
        raw_ts = _optional_int(payload.get("time"), field="time") or source_time
        steps = _optional_float(payload.get("steps"), field="steps")
        distance = _optional_float(payload.get("distance"), field="distance")
        calories = _optional_float(payload.get("calories"), field="calories")
        if steps is None and distance is None and calories is None:
            continue
        bucket_local = ((raw_ts + zone_offset) // BUCKET_SECONDS) * BUCKET_SECONDS
        sid = str(item.get("sid") or "")
        acc = step_buckets[bucket_local][sid]
        acc["count"] += 1
        acc["zone_offset"] = zone_offset
        acc["zone_name"] = item.get("zone_name") or acc["zone_name"]
        if steps is not None:
            if not steps.is_integer():
                raise InvalidRecordError(
                    "invalid_step_count",
                    field="steps",
                    expected="integer",
                    received=payload.get("steps"),
                )
            acc["has_steps"] = True
            acc["steps"] += int(steps)
        acc["distance"] += distance or 0.0
        acc["calories"] += calories or 0.0

    calorie_buckets: dict[int, dict[str, dict[str, Any]]] = defaultdict(
        lambda: defaultdict(
            lambda: {
                "calories": 0.0,
                "count": 0,
                "zone_offset": 0,
                "zone_name": None,
            }
        )
    )
    for item in calorie_items:
        payload = parse_value(item)
        if not payload:
            continue
        source_time = _source_time(item)
        zone_offset = _zone_offset(item)
        raw_ts = _optional_int(payload.get("time"), field="time") or source_time
        calories = _optional_float(payload.get("calories"), field="calories")
        if calories is None:
            continue
        bucket_local = ((raw_ts + zone_offset) // BUCKET_SECONDS) * BUCKET_SECONDS
        sid = str(item.get("sid") or "")
        acc = calorie_buckets[bucket_local][sid]
        acc["calories"] += calories
        acc["count"] += 1
        acc["zone_offset"] = zone_offset
        acc["zone_name"] = item.get("zone_name") or acc["zone_name"]

    buckets: list[ActivityBucket] = []
    for bucket_local in sorted(set(step_buckets) | set(calorie_buckets)):
        step_sources = step_buckets.get(bucket_local) or {}
        step_winner_sid: str | None = None
        step_winner: dict[str, Any] | None = None
        if step_sources:
            step_winner_sid, step_winner = max(
                step_sources.items(),
                key=lambda pair: (
                    pair[1]["steps"],
                    pair[1]["distance"],
                    pair[1]["calories"],
                ),
            )
        calorie_sources = calorie_buckets.get(bucket_local) or {}
        calorie_winner_sid: str | None = None
        calorie_winner: dict[str, Any] | None = None
        if calorie_sources:
            calorie_winner_sid, calorie_winner = max(
                calorie_sources.items(),
                key=lambda pair: pair[1]["calories"],
            )

        zone_offset = (
            step_winner["zone_offset"] if step_winner is not None else calorie_winner["zone_offset"]
        )
        zone_name = (
            step_winner["zone_name"]
            if step_winner is not None and step_winner["zone_name"]
            else calorie_winner["zone_name"]
        )
        bucket_start_ts = bucket_local - zone_offset
        local_date = datetime.fromtimestamp(bucket_local, UTC).date().isoformat()

        steps_value: int | None = None
        distance_m: float | None = None
        step_calories: float | None = None
        if step_winner is not None:
            steps_value = step_winner["steps"] if step_winner["has_steps"] else None
            distance_m = step_winner["distance"] if step_winner["count"] else None
            step_calories = step_winner["calories"] if step_winner["count"] else None
        if calorie_winner is not None:
            active_kcal = calorie_winner["calories"]
            active_source = "calories"
        else:
            active_kcal = step_calories or 0.0
            active_source = "steps"

        buckets.append(
            ActivityBucket(
                user_id=user_id,
                bucket_start_ts=bucket_start_ts,
                local_date=local_date,
                zone_offset=zone_offset,
                zone_name=zone_name,
                steps=steps_value,
                distance_m=distance_m,
                step_calories_kcal=step_calories,
                active_kcal=active_kcal,
                active_kcal_source=active_source,
                steps_sid=step_winner_sid,
                calorie_sid=calorie_winner_sid,
                step_record_count=step_winner["count"] if step_winner else 0,
                calorie_record_count=calorie_winner["count"] if calorie_winner else 0,
            )
        )
    return buckets


def parse_heart_rate_items(
    user_id: str, items: list[dict], *, resting: bool = False
) -> list[HeartRateRow]:
    rows: list[HeartRateRow] = []
    for item in items:
        payload = parse_value(item)
        bpm = _optional_int(payload.get("bpm"), field="bpm")
        if bpm is None:
            continue
        collected_ts = _source_time(item)
        zone_offset = _zone_offset(item)
        timezone_name = item.get("zone_name") or "UTC"
        if resting:
            ts = _optional_int(payload.get("date_time"), field="date_time") or collected_ts
            kind = "resting"
        else:
            ts = collected_ts
            kind = "active" if _optional_int(payload.get("type"), field="type") else "passive"
        rows.append(
            HeartRateRow(
                user_id=user_id,
                kind=kind,
                ts=ts,
                bpm=bpm,
                collected_ts=collected_ts,
                zone_offset=zone_offset,
                timezone=timezone_name,
            )
        )
    return rows


def parse_spo2_items(user_id: str, items: list[dict]) -> list[Spo2Row]:
    rows: list[Spo2Row] = []
    for item in items:
        payload = parse_value(item)
        collected_ts = _source_time(item)
        ts = _optional_int(payload.get("time"), field="time") or collected_ts
        zone_offset = _zone_offset(item)
        field = "spo2" if payload.get("spo2") is not None else "value"
        value = _optional_int(payload.get(field), field=field, max_value=100)
        if value is None or value <= 0:
            continue
        rows.append(
            Spo2Row(
                user_id=user_id,
                ts=ts,
                spo2_pct=value,
                collected_ts=collected_ts,
                zone_offset=zone_offset,
                timezone=item.get("zone_name") or "UTC",
            )
        )
    return rows


def _stress_level(score: int) -> str:
    if score < 30:
        return "low"
    if score < 60:
        return "medium"
    return "high"


def parse_stress_items(user_id: str, items: list[dict]) -> list[StressRow]:
    rows: list[StressRow] = []
    for item in items:
        payload = parse_value(item)
        collected_ts = _source_time(item)
        ts = _optional_int(payload.get("time"), field="time") or collected_ts
        zone_offset = _zone_offset(item)
        field = next(
            (key for key in ("stress", "score") if payload.get(key) is not None),
            "value",
        )
        score = _optional_int(payload.get(field), field=field, max_value=100)
        if score is None:
            continue
        rows.append(
            StressRow(
                user_id=user_id,
                ts=ts,
                stress_score=score,
                level=_stress_level(score),
                collected_ts=collected_ts,
                zone_offset=zone_offset,
                timezone=item.get("zone_name") or "UTC",
            )
        )
    return rows


def parse_body_items(user_id: str, items: list[dict]) -> list[BodyRow]:
    rows: list[BodyRow] = []
    for item in items:
        payload = parse_value(item)
        weight = _optional_float(payload.get("weight"), field="weight")
        if weight is None or weight <= 0:
            continue
        bmi = _optional_float(payload.get("bmi"), field="bmi")
        rows.append(
            BodyRow(
                user_id=user_id,
                ts=_source_time(item),
                weight_kg=weight,
                bmi=bmi if bmi is not None and bmi > 0 else None,
                body_fat_rate=_optional_float(
                    payload.get("body_fat_rate"), field="body_fat_rate", max_value=100.0
                ),
                muscle_rate=_optional_float(payload.get("muscle_rate"), field="muscle_rate"),
                moisture_rate=_optional_float(
                    payload.get("moisture_rate"), field="moisture_rate", max_value=100.0
                ),
                bone_mass=_optional_float(payload.get("bone_mass"), field="bone_mass"),
                visceral_fat=_optional_float(payload.get("visceral_fat"), field="visceral_fat"),
                basal_metabolism=_optional_int(
                    payload.get("basal_metabolism"), field="basal_metabolism"
                ),
                body_age=_optional_int(payload.get("body_age"), field="body_age"),
                zone_offset=_zone_offset(item),
                timezone=item.get("zone_name") or "UTC",
            )
        )
    return rows


def parse_workout_items(user_id: str, items: list[dict]) -> list[WorkoutRow]:
    rows: list[WorkoutRow] = []
    for item in items:
        payload = parse_value(item)
        if not payload:
            continue
        zone_offset = _zone_offset(item)
        source_time = _source_time(item)
        start_ts = _optional_int(payload.get("start_time"), field="start_time") or source_time
        duration_seconds = _optional_int(payload.get("duration"), field="duration") or 0
        end_ts = (
            _optional_int(payload.get("end_time"), field="end_time") or start_ts + duration_seconds
        )
        if not start_ts or not end_ts:
            continue
        duration_min = max(0, duration_seconds // 60)
        if duration_min == 0:
            duration_min = max(0, (end_ts - start_ts) // 60)
        workout_id = (
            f"{item.get('sid', user_id)}_{item.get('key', 'workout')}_{item.get('time', start_ts)}"
        )
        rows.append(
            WorkoutRow(
                user_id=user_id,
                workout_id=workout_id,
                activity_type=str(
                    item.get("category")
                    or item.get("key")
                    or payload.get("sport_type")
                    or "workout"
                ),
                start_ts=start_ts,
                end_ts=end_ts,
                duration_min=duration_min,
                distance_m=_optional_float(payload.get("distance"), field="distance"),
                calories_kcal=(
                    _optional_float(payload.get("calories"), field="calories")
                    or _optional_float(payload.get("total_cal"), field="total_cal")
                ),
                avg_hr=_optional_int(payload.get("avg_hrm"), field="avg_hrm"),
                max_hr=_optional_int(payload.get("max_hrm"), field="max_hrm"),
                avg_pace=_optional_float(payload.get("avg_pace"), field="avg_pace"),
                max_pace=_optional_float(payload.get("max_pace"), field="max_pace"),
                total_steps=(
                    _optional_int(payload.get("steps"), field="steps")
                    or _optional_int(payload.get("total_steps"), field="total_steps")
                ),
                zone_offset=zone_offset,
                timezone=item.get("zone_name") or "UTC",
            )
        )
    return rows


def parse_abnormal_heart_beat_items(user_id: str, items: list[dict]) -> list[AbnormalHeartBeatRow]:
    rows: list[AbnormalHeartBeatRow] = []
    for item in items:
        payload = parse_value(item)
        if not payload:
            continue
        zone_offset = _zone_offset(item)
        source_time = _source_time(item)
        start_ts = _optional_int(payload.get("start_time"), field="start_time") or source_time
        if not start_ts:
            continue
        end_ts = _optional_int(payload.get("end_time"), field="end_time") or start_ts
        rows.append(
            AbnormalHeartBeatRow(
                user_id=user_id,
                start_ts=start_ts,
                end_ts=end_ts,
                duration_seconds=max(0, end_ts - start_ts),
                zone_offset=zone_offset,
                timezone=item.get("zone_name") or "UTC",
            )
        )
    return rows
