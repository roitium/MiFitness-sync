"""SQLite storage layer rewritten for this project.

Layout:
- raw_records: lossless archive of every cloud item fetched (source of truth)
- activity_buckets: local 30-minute buckets derived from raw steps/calories
- normalized tables: sleep (with full HRV), heart rate, SpO2, stress, body,
  workouts and abnormal heart beat events
- sync_state: per-type incremental cursor

All sync writes for one chunk happen in a single IMMEDIATE transaction.
"""

from __future__ import annotations

import contextlib
import json
import os
import sqlite3
from collections.abc import Iterator
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from .normalize import (
    AbnormalHeartBeatRow,
    ActivityBucket,
    BodyRow,
    HeartRateRow,
    RawRecord,
    SleepRow,
    Spo2Row,
    StressRow,
    WorkoutRow,
    build_activity_buckets,
    parse_abnormal_heart_beat_items,
    parse_body_items,
    parse_heart_rate_items,
    parse_sleep_items,
    parse_spo2_items,
    parse_stress_items,
    parse_workout_items,
)

SCHEMA_VERSION = 1

SCHEMA_SQL = """
CREATE TABLE IF NOT EXISTS raw_records (
    user_id TEXT NOT NULL,
    data_key TEXT NOT NULL,
    source_time INTEGER NOT NULL,
    measured_ts INTEGER NOT NULL,
    local_date TEXT NOT NULL,
    sid TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    zone_offset INTEGER NOT NULL DEFAULT 0,
    zone_name TEXT,
    raw_json TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    PRIMARY KEY (user_id, data_key, source_time, sid, category)
);
CREATE INDEX IF NOT EXISTS idx_raw_records_day
    ON raw_records(user_id, data_key, local_date);

CREATE TABLE IF NOT EXISTS activity_buckets (
    user_id TEXT NOT NULL,
    bucket_start_ts INTEGER NOT NULL,
    local_date TEXT NOT NULL,
    zone_offset INTEGER NOT NULL,
    zone_name TEXT,
    steps INTEGER,
    distance_m REAL,
    step_calories_kcal REAL,
    active_kcal REAL NOT NULL DEFAULT 0,
    active_kcal_source TEXT NOT NULL,
    steps_sid TEXT,
    calorie_sid TEXT,
    step_record_count INTEGER NOT NULL DEFAULT 0,
    calorie_record_count INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, bucket_start_ts)
);
CREATE INDEX IF NOT EXISTS idx_activity_buckets_date
    ON activity_buckets(user_id, local_date, bucket_start_ts);

CREATE TABLE IF NOT EXISTS sleep_sessions (
    user_id TEXT NOT NULL,
    sleep_id TEXT NOT NULL,
    source_time INTEGER NOT NULL,
    start_ts INTEGER NOT NULL,
    end_ts INTEGER NOT NULL,
    local_date TEXT NOT NULL,
    zone_offset INTEGER NOT NULL,
    timezone TEXT,
    duration_min INTEGER NOT NULL,
    asleep_min INTEGER NOT NULL,
    awake_min INTEGER NOT NULL,
    deep_min INTEGER,
    light_min INTEGER,
    rem_min INTEGER,
    sleep_score INTEGER,
    is_nap INTEGER NOT NULL DEFAULT 0,
    stages_json TEXT NOT NULL DEFAULT '[]',
    avg_hrv REAL,
    hrv_median REAL,
    min_hrv REAL,
    max_hrv REAL,
    hrv_std REAL,
    hrv_lower_quantile REAL,
    hrv_upper_quantile REAL,
    hrv_base_min REAL,
    hrv_base_max REAL,
    hrv_analysis_ts INTEGER,
    avg_breath REAL,
    avg_hr INTEGER,
    min_hr INTEGER,
    max_hr INTEGER,
    avg_spo2 INTEGER,
    min_spo2 INTEGER,
    max_spo2 INTEGER,
    sleep_efficiency REAL,
    awake_count INTEGER,
    sleep_algorithm_version TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, sleep_id)
);
CREATE INDEX IF NOT EXISTS idx_sleep_sessions_date
    ON sleep_sessions(user_id, local_date, start_ts);

CREATE TABLE IF NOT EXISTS heart_rate_samples (
    user_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    ts INTEGER NOT NULL,
    bpm INTEGER NOT NULL,
    collected_ts INTEGER NOT NULL,
    zone_offset INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, kind, ts)
);
CREATE INDEX IF NOT EXISTS idx_heart_rate_ts
    ON heart_rate_samples(user_id, ts);

CREATE TABLE IF NOT EXISTS spo2_samples (
    user_id TEXT NOT NULL,
    ts INTEGER NOT NULL,
    spo2_pct INTEGER NOT NULL,
    collected_ts INTEGER NOT NULL,
    zone_offset INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, ts)
);
CREATE INDEX IF NOT EXISTS idx_spo2_ts
    ON spo2_samples(user_id, ts);

CREATE TABLE IF NOT EXISTS stress_samples (
    user_id TEXT NOT NULL,
    ts INTEGER NOT NULL,
    stress_score INTEGER NOT NULL,
    level TEXT NOT NULL,
    collected_ts INTEGER NOT NULL,
    zone_offset INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, ts)
);
CREATE INDEX IF NOT EXISTS idx_stress_ts
    ON stress_samples(user_id, ts);

CREATE TABLE IF NOT EXISTS body_measurements (
    user_id TEXT NOT NULL,
    ts INTEGER NOT NULL,
    weight_kg REAL NOT NULL,
    bmi REAL,
    body_fat_rate REAL,
    muscle_rate REAL,
    moisture_rate REAL,
    bone_mass REAL,
    visceral_fat REAL,
    basal_metabolism INTEGER,
    body_age INTEGER,
    zone_offset INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, ts)
);
CREATE INDEX IF NOT EXISTS idx_body_measurements_ts
    ON body_measurements(user_id, ts);

CREATE TABLE IF NOT EXISTS workouts (
    user_id TEXT NOT NULL,
    workout_id TEXT NOT NULL,
    activity_type TEXT NOT NULL,
    start_ts INTEGER NOT NULL,
    end_ts INTEGER NOT NULL,
    duration_min INTEGER NOT NULL,
    distance_m REAL,
    calories_kcal REAL,
    avg_hr INTEGER,
    max_hr INTEGER,
    avg_pace REAL,
    max_pace REAL,
    total_steps INTEGER,
    zone_offset INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, workout_id)
);
CREATE INDEX IF NOT EXISTS idx_workouts_start
    ON workouts(user_id, start_ts);

CREATE TABLE IF NOT EXISTS abnormal_heart_beat_events (
    user_id TEXT NOT NULL,
    start_ts INTEGER NOT NULL,
    end_ts INTEGER NOT NULL,
    duration_seconds INTEGER NOT NULL,
    zone_offset INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, start_ts)
);
CREATE INDEX IF NOT EXISTS idx_abnormal_hr_start
    ON abnormal_heart_beat_events(user_id, start_ts);

CREATE TABLE IF NOT EXISTS sync_state (
    user_id TEXT NOT NULL,
    data_type TEXT NOT NULL,
    last_sync_at TEXT,
    last_source_ts INTEGER,
    last_error TEXT,
    PRIMARY KEY (user_id, data_type)
);
"""


def _now_iso() -> str:
    return datetime.now(UTC).isoformat()


class Database:
    def __init__(self, path: str | Path):
        self.path = Path(path)

    def _connect(self) -> sqlite3.Connection:
        self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        conn = sqlite3.connect(self.path, timeout=30.0)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA busy_timeout = 30000")
        conn.execute("PRAGMA foreign_keys = ON")
        return conn

    def init(self) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        with contextlib.suppress(OSError):
            self.path.parent.chmod(0o700)
        if not self.path.exists():
            with contextlib.suppress(FileExistsError, OSError):
                os.close(os.open(self.path, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600))
        with self._connect() as conn:
            conn.execute("PRAGMA journal_mode = WAL")
            version = conn.execute("PRAGMA user_version").fetchone()[0]
            if version > SCHEMA_VERSION:
                raise RuntimeError(
                    f"Database schema version {version} is newer than supported {SCHEMA_VERSION}"
                )
            if version < SCHEMA_VERSION:
                conn.execute("BEGIN IMMEDIATE")
                for statement in SCHEMA_SQL.split(";"):
                    if statement.strip():
                        conn.execute(statement)
                conn.execute(f"PRAGMA user_version = {SCHEMA_VERSION}")
                conn.commit()
        for candidate in (
            self.path,
            Path(f"{self.path}-wal"),
            Path(f"{self.path}-shm"),
        ):
            with contextlib.suppress(OSError):
                os.chmod(candidate, 0o600)

    @contextlib.contextmanager
    def transaction(self) -> Iterator[sqlite3.Connection]:
        conn = self._connect()
        try:
            conn.execute("BEGIN IMMEDIATE")
            yield conn
            conn.commit()
        except BaseException:
            conn.rollback()
            raise
        finally:
            conn.close()

    @contextlib.contextmanager
    def reader(self) -> Iterator[sqlite3.Connection]:
        conn = self._connect()
        try:
            yield conn
        finally:
            conn.close()

    # ------------------------------------------------------------- raw archive

    def upsert_raw_records(self, conn: sqlite3.Connection, records: list[RawRecord]) -> int:
        if not records:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO raw_records (
                user_id, data_key, source_time, measured_ts, local_date,
                sid, category, zone_offset, zone_name,
                raw_json, payload_json, fetched_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, data_key, source_time, sid, category) DO UPDATE SET
                measured_ts = excluded.measured_ts,
                local_date = excluded.local_date,
                zone_offset = excluded.zone_offset,
                zone_name = excluded.zone_name,
                raw_json = excluded.raw_json,
                payload_json = excluded.payload_json,
                fetched_at = excluded.fetched_at
            """,
            [
                (
                    r.user_id,
                    r.data_key,
                    r.source_time,
                    r.measured_ts,
                    r.local_date,
                    r.sid,
                    r.category,
                    r.zone_offset,
                    r.zone_name,
                    r.raw_json,
                    r.payload_json,
                    now,
                )
                for r in records
            ],
        )
        return len(records)

    def raw_activity_day(
        self, conn: sqlite3.Connection, user_id: str, local_date: str
    ) -> tuple[list[dict], list[dict]]:
        rows = conn.execute(
            """
            SELECT data_key, source_time, zone_offset, zone_name, sid, payload_json
            FROM raw_records
            WHERE user_id = ? AND local_date = ? AND data_key IN ('steps', 'calories')
            ORDER BY source_time
            """,
            (user_id, local_date),
        ).fetchall()
        steps: list[dict] = []
        calories: list[dict] = []
        for row in rows:
            item = {
                "time": row["source_time"],
                "zone_offset": row["zone_offset"],
                "zone_name": row["zone_name"],
                "sid": row["sid"],
                "value": json.loads(row["payload_json"]),
            }
            if row["data_key"] == "steps":
                steps.append(item)
            else:
                calories.append(item)
        return steps, calories

    def raw_activity_dates(self, user_id: str) -> list[str]:
        with self.reader() as conn:
            rows = conn.execute(
                """
                SELECT DISTINCT local_date FROM raw_records
                WHERE user_id = ? AND data_key IN ('steps', 'calories')
                ORDER BY local_date
                """,
                (user_id,),
            ).fetchall()
        return [row["local_date"] for row in rows]

    # --------------------------------------------------------------- normalized

    def upsert_activity_buckets(
        self, conn: sqlite3.Connection, buckets: list[ActivityBucket]
    ) -> int:
        if not buckets:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO activity_buckets (
                user_id, bucket_start_ts, local_date, zone_offset, zone_name,
                steps, distance_m, step_calories_kcal, active_kcal,
                active_kcal_source, steps_sid, calorie_sid,
                step_record_count, calorie_record_count, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, bucket_start_ts) DO UPDATE SET
                local_date = excluded.local_date,
                zone_offset = excluded.zone_offset,
                zone_name = excluded.zone_name,
                steps = excluded.steps,
                distance_m = excluded.distance_m,
                step_calories_kcal = excluded.step_calories_kcal,
                active_kcal = excluded.active_kcal,
                active_kcal_source = excluded.active_kcal_source,
                steps_sid = excluded.steps_sid,
                calorie_sid = excluded.calorie_sid,
                step_record_count = excluded.step_record_count,
                calorie_record_count = excluded.calorie_record_count,
                updated_at = excluded.updated_at
            """,
            [
                (
                    b.user_id,
                    b.bucket_start_ts,
                    b.local_date,
                    b.zone_offset,
                    b.zone_name,
                    b.steps,
                    b.distance_m,
                    b.step_calories_kcal,
                    b.active_kcal,
                    b.active_kcal_source,
                    b.steps_sid,
                    b.calorie_sid,
                    b.step_record_count,
                    b.calorie_record_count,
                    now,
                )
                for b in buckets
            ],
        )
        return len(buckets)

    def replace_activity_day(
        self,
        conn: sqlite3.Connection,
        user_id: str,
        local_date: str,
        buckets: list[ActivityBucket],
    ) -> int:
        conn.execute(
            "DELETE FROM activity_buckets WHERE user_id = ? AND local_date = ?",
            (user_id, local_date),
        )
        return self.upsert_activity_buckets(conn, buckets)

    def rebuild_activity_day(self, conn: sqlite3.Connection, user_id: str, local_date: str) -> int:
        steps, calories = self.raw_activity_day(conn, user_id, local_date)
        buckets = build_activity_buckets(user_id, steps, calories)
        return self.replace_activity_day(conn, user_id, local_date, buckets)

    def upsert_sleep(self, conn: sqlite3.Connection, rows: list[SleepRow]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO sleep_sessions (
                user_id, sleep_id, source_time, start_ts, end_ts, local_date,
                zone_offset, timezone, duration_min, asleep_min, awake_min,
                deep_min, light_min, rem_min, sleep_score, is_nap, stages_json,
                avg_hrv, hrv_median, min_hrv, max_hrv, hrv_std,
                hrv_lower_quantile, hrv_upper_quantile, hrv_base_min, hrv_base_max,
                hrv_analysis_ts, avg_breath, avg_hr, min_hr, max_hr,
                avg_spo2, min_spo2, max_spo2, sleep_efficiency, awake_count,
                sleep_algorithm_version, updated_at
            ) VALUES (
                ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?
            )
            ON CONFLICT(user_id, sleep_id) DO UPDATE SET
                source_time = excluded.source_time,
                start_ts = excluded.start_ts,
                end_ts = excluded.end_ts,
                local_date = excluded.local_date,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                duration_min = excluded.duration_min,
                asleep_min = excluded.asleep_min,
                awake_min = excluded.awake_min,
                deep_min = excluded.deep_min,
                light_min = excluded.light_min,
                rem_min = excluded.rem_min,
                sleep_score = excluded.sleep_score,
                is_nap = excluded.is_nap,
                stages_json = excluded.stages_json,
                avg_hrv = excluded.avg_hrv,
                hrv_median = excluded.hrv_median,
                min_hrv = excluded.min_hrv,
                max_hrv = excluded.max_hrv,
                hrv_std = excluded.hrv_std,
                hrv_lower_quantile = excluded.hrv_lower_quantile,
                hrv_upper_quantile = excluded.hrv_upper_quantile,
                hrv_base_min = excluded.hrv_base_min,
                hrv_base_max = excluded.hrv_base_max,
                hrv_analysis_ts = excluded.hrv_analysis_ts,
                avg_breath = excluded.avg_breath,
                avg_hr = excluded.avg_hr,
                min_hr = excluded.min_hr,
                max_hr = excluded.max_hr,
                avg_spo2 = excluded.avg_spo2,
                min_spo2 = excluded.min_spo2,
                max_spo2 = excluded.max_spo2,
                sleep_efficiency = excluded.sleep_efficiency,
                awake_count = excluded.awake_count,
                sleep_algorithm_version = excluded.sleep_algorithm_version,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.sleep_id,
                    r.source_time,
                    r.start_ts,
                    r.end_ts,
                    r.local_date,
                    r.zone_offset,
                    r.timezone,
                    r.duration_min,
                    r.asleep_min,
                    r.awake_min,
                    r.deep_min,
                    r.light_min,
                    r.rem_min,
                    r.sleep_score,
                    int(r.is_nap),
                    r.stages_json,
                    r.avg_hrv,
                    r.hrv_median,
                    r.min_hrv,
                    r.max_hrv,
                    r.hrv_std,
                    r.hrv_lower_quantile,
                    r.hrv_upper_quantile,
                    r.hrv_base_min,
                    r.hrv_base_max,
                    r.hrv_analysis_ts,
                    r.avg_breath,
                    r.avg_hr,
                    r.min_hr,
                    r.max_hr,
                    r.avg_spo2,
                    r.min_spo2,
                    r.max_spo2,
                    r.sleep_efficiency,
                    r.awake_count,
                    r.sleep_algorithm_version,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    def upsert_heart_rate(self, conn: sqlite3.Connection, rows: list[HeartRateRow]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO heart_rate_samples (
                user_id, kind, ts, bpm, collected_ts, zone_offset, timezone, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, kind, ts) DO UPDATE SET
                bpm = excluded.bpm,
                collected_ts = excluded.collected_ts,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.kind,
                    r.ts,
                    r.bpm,
                    r.collected_ts,
                    r.zone_offset,
                    r.timezone,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    def upsert_spo2(self, conn: sqlite3.Connection, rows: list[Spo2Row]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO spo2_samples (
                user_id, ts, spo2_pct, collected_ts, zone_offset, timezone, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, ts) DO UPDATE SET
                spo2_pct = excluded.spo2_pct,
                collected_ts = excluded.collected_ts,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.ts,
                    r.spo2_pct,
                    r.collected_ts,
                    r.zone_offset,
                    r.timezone,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    def upsert_stress(self, conn: sqlite3.Connection, rows: list[StressRow]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO stress_samples (
                user_id, ts, stress_score, level, collected_ts,
                zone_offset, timezone, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, ts) DO UPDATE SET
                stress_score = excluded.stress_score,
                level = excluded.level,
                collected_ts = excluded.collected_ts,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.ts,
                    r.stress_score,
                    r.level,
                    r.collected_ts,
                    r.zone_offset,
                    r.timezone,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    def upsert_body(self, conn: sqlite3.Connection, rows: list[BodyRow]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO body_measurements (
                user_id, ts, weight_kg, bmi, body_fat_rate, muscle_rate,
                moisture_rate, bone_mass, visceral_fat, basal_metabolism,
                body_age, zone_offset, timezone, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, ts) DO UPDATE SET
                weight_kg = excluded.weight_kg,
                bmi = excluded.bmi,
                body_fat_rate = excluded.body_fat_rate,
                muscle_rate = excluded.muscle_rate,
                moisture_rate = excluded.moisture_rate,
                bone_mass = excluded.bone_mass,
                visceral_fat = excluded.visceral_fat,
                basal_metabolism = excluded.basal_metabolism,
                body_age = excluded.body_age,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.ts,
                    r.weight_kg,
                    r.bmi,
                    r.body_fat_rate,
                    r.muscle_rate,
                    r.moisture_rate,
                    r.bone_mass,
                    r.visceral_fat,
                    r.basal_metabolism,
                    r.body_age,
                    r.zone_offset,
                    r.timezone,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    def upsert_workouts(self, conn: sqlite3.Connection, rows: list[WorkoutRow]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO workouts (
                user_id, workout_id, activity_type, start_ts, end_ts, duration_min,
                distance_m, calories_kcal, avg_hr, max_hr, avg_pace, max_pace,
                total_steps, zone_offset, timezone, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, workout_id) DO UPDATE SET
                activity_type = excluded.activity_type,
                start_ts = excluded.start_ts,
                end_ts = excluded.end_ts,
                duration_min = excluded.duration_min,
                distance_m = excluded.distance_m,
                calories_kcal = excluded.calories_kcal,
                avg_hr = excluded.avg_hr,
                max_hr = excluded.max_hr,
                avg_pace = excluded.avg_pace,
                max_pace = excluded.max_pace,
                total_steps = excluded.total_steps,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.workout_id,
                    r.activity_type,
                    r.start_ts,
                    r.end_ts,
                    r.duration_min,
                    r.distance_m,
                    r.calories_kcal,
                    r.avg_hr,
                    r.max_hr,
                    r.avg_pace,
                    r.max_pace,
                    r.total_steps,
                    r.zone_offset,
                    r.timezone,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    def upsert_abnormal_hr(self, conn: sqlite3.Connection, rows: list[AbnormalHeartBeatRow]) -> int:
        if not rows:
            return 0
        now = _now_iso()
        conn.executemany(
            """
            INSERT INTO abnormal_heart_beat_events (
                user_id, start_ts, end_ts, duration_seconds,
                zone_offset, timezone, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, start_ts) DO UPDATE SET
                end_ts = excluded.end_ts,
                duration_seconds = excluded.duration_seconds,
                zone_offset = excluded.zone_offset,
                timezone = excluded.timezone,
                updated_at = excluded.updated_at
            """,
            [
                (
                    r.user_id,
                    r.start_ts,
                    r.end_ts,
                    r.duration_seconds,
                    r.zone_offset,
                    r.timezone,
                    now,
                )
                for r in rows
            ],
        )
        return len(rows)

    # --------------------------------------------------------------- sync state

    def get_sync_state(self, user_id: str, data_type: str) -> dict[str, Any] | None:
        with self.reader() as conn:
            row = conn.execute(
                "SELECT * FROM sync_state WHERE user_id = ? AND data_type = ?",
                (user_id, data_type),
            ).fetchone()
        return dict(row) if row else None

    def list_sync_states(self, user_id: str | None = None) -> list[dict[str, Any]]:
        with self.reader() as conn:
            if user_id:
                rows = conn.execute(
                    "SELECT * FROM sync_state WHERE user_id = ? ORDER BY data_type",
                    (user_id,),
                ).fetchall()
            else:
                rows = conn.execute(
                    "SELECT * FROM sync_state ORDER BY user_id, data_type"
                ).fetchall()
        return [dict(row) for row in rows]

    def set_sync_state(
        self,
        conn: sqlite3.Connection,
        user_id: str,
        data_type: str,
        last_source_ts: int | None,
        *,
        last_error: str | None = None,
    ) -> None:
        conn.execute(
            """
            INSERT INTO sync_state (
                user_id, data_type, last_sync_at, last_source_ts, last_error
            ) VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(user_id, data_type) DO UPDATE SET
                last_sync_at = excluded.last_sync_at,
                last_source_ts = excluded.last_source_ts,
                last_error = excluded.last_error
            """,
            (user_id, data_type, _now_iso(), last_source_ts, last_error),
        )

    def record_sync_error(self, user_id: str, data_type: str, error: str) -> None:
        with self.transaction() as conn:
            conn.execute(
                """
                INSERT INTO sync_state (
                    user_id, data_type, last_sync_at, last_source_ts, last_error
                ) VALUES (?, ?, ?, NULL, ?)
                ON CONFLICT(user_id, data_type) DO UPDATE SET
                    last_error = excluded.last_error,
                    last_sync_at = COALESCE(sync_state.last_sync_at, excluded.last_sync_at)
                """,
                (user_id, data_type, _now_iso(), error),
            )

    # -------------------------------------------------------------- rebuild raw

    def rebuild_from_raw(self, user_id: str) -> dict[str, int]:
        """Recompute every normalized table from the lossless raw archive."""
        with self.transaction() as conn:
            for table in (
                "activity_buckets",
                "sleep_sessions",
                "heart_rate_samples",
                "spo2_samples",
                "stress_samples",
                "body_measurements",
                "workouts",
                "abnormal_heart_beat_events",
            ):
                conn.execute(f"DELETE FROM {table} WHERE user_id = ?", (user_id,))

            counts: dict[str, int] = {}
            activity_dates = [
                row["local_date"]
                for row in conn.execute(
                    """
                    SELECT DISTINCT local_date FROM raw_records
                    WHERE user_id = ? AND data_key IN ('steps', 'calories')
                    ORDER BY local_date
                    """,
                    (user_id,),
                ).fetchall()
            ]
            total_buckets = 0
            for local_date in activity_dates:
                total_buckets += self.rebuild_activity_day(conn, user_id, local_date)
            counts["activity_buckets"] = total_buckets

            grouped: dict[str, list[dict]] = {}
            for row in conn.execute(
                """
                SELECT data_key, raw_json FROM raw_records
                WHERE user_id = ? AND data_key NOT IN ('steps', 'calories')
                ORDER BY data_key, source_time
                """,
                (user_id,),
            ).fetchall():
                grouped.setdefault(row["data_key"], []).append(json.loads(row["raw_json"]))

            counts["sleep"] = self.upsert_sleep(
                conn, parse_sleep_items(user_id, grouped.get("sleep", []))
            )
            counts["heart_rate"] = self.upsert_heart_rate(
                conn,
                parse_heart_rate_items(user_id, grouped.get("heart_rate", []))
                + parse_heart_rate_items(
                    user_id, grouped.get("resting_heart_rate", []), resting=True
                ),
            )
            counts["spo2"] = self.upsert_spo2(
                conn, parse_spo2_items(user_id, grouped.get("spo2", []))
            )
            counts["stress"] = self.upsert_stress(
                conn, parse_stress_items(user_id, grouped.get("stress", []))
            )
            counts["body"] = self.upsert_body(
                conn, parse_body_items(user_id, grouped.get("weight", []))
            )
            counts["workouts"] = self.upsert_workouts(
                conn, parse_workout_items(user_id, grouped.get("workouts", []))
            )
            counts["abnormal_heart_beat"] = self.upsert_abnormal_hr(
                conn,
                parse_abnormal_heart_beat_items(user_id, grouped.get("abnormal_heart_beat", [])),
            )
        return counts

    # ----------------------------------------------------------------- queries

    def distinct_users(self) -> list[str]:
        with self.reader() as conn:
            rows = conn.execute(
                "SELECT DISTINCT user_id FROM sync_state ORDER BY user_id"
            ).fetchall()
            if not rows:
                rows = conn.execute(
                    "SELECT DISTINCT user_id FROM raw_records ORDER BY user_id"
                ).fetchall()
        return [row["user_id"] for row in rows]

    def status(self) -> dict[str, Any]:
        with self.reader() as conn:

            def count(table: str) -> int:
                return conn.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]

            tables = {
                name: count(name)
                for name in (
                    "raw_records",
                    "activity_buckets",
                    "sleep_sessions",
                    "heart_rate_samples",
                    "spo2_samples",
                    "stress_samples",
                    "body_measurements",
                    "workouts",
                    "abnormal_heart_beat_events",
                )
            }
            sleep_hrv = conn.execute(
                """
                SELECT COUNT(*) FROM sleep_sessions
                WHERE avg_hrv > 0 OR hrv_median > 0
                """
            ).fetchone()[0]
            activity_range = conn.execute(
                "SELECT MIN(local_date), MAX(local_date) FROM activity_buckets"
            ).fetchone()
            sleep_range = conn.execute(
                "SELECT MIN(local_date), MAX(local_date) FROM sleep_sessions"
            ).fetchone()
            raw_by_key = {
                row["data_key"]: row["n"]
                for row in conn.execute(
                    "SELECT data_key, COUNT(*) AS n FROM raw_records GROUP BY data_key"
                ).fetchall()
            }
        return {
            "database": str(self.path),
            "tables": tables,
            "sleep_sessions_with_hrv": sleep_hrv,
            "activity_range": list(activity_range) if activity_range else [None, None],
            "sleep_range": list(sleep_range) if sleep_range else [None, None],
            "raw_records_by_key": raw_by_key,
            "sync_state": self.list_sync_states(),
        }

    def query_daily_activity(
        self, user_id: str, start: str | None = None, end: str | None = None
    ) -> list[dict[str, Any]]:
        sql = """
            SELECT local_date,
                   COALESCE(SUM(steps), 0) AS steps,
                   CASE WHEN COUNT(steps) > 0 THEN 1 ELSE 0 END AS steps_recorded,
                   COALESCE(SUM(distance_m), 0) AS distance_m,
                   COALESCE(SUM(active_kcal), 0) AS active_kcal,
                   COUNT(*) AS bucket_count
            FROM activity_buckets
            WHERE user_id = ?
        """
        params: list[Any] = [user_id]
        if start:
            sql += " AND local_date >= ?"
            params.append(start)
        if end:
            sql += " AND local_date <= ?"
            params.append(end)
        sql += " GROUP BY local_date ORDER BY local_date"
        with self.reader() as conn:
            return [dict(row) for row in conn.execute(sql, params).fetchall()]

    def query_activity_buckets(
        self, user_id: str, start: str | None = None, end: str | None = None
    ) -> list[dict[str, Any]]:
        sql = "SELECT * FROM activity_buckets WHERE user_id = ?"
        params: list[Any] = [user_id]
        if start:
            sql += " AND local_date >= ?"
            params.append(start)
        if end:
            sql += " AND local_date <= ?"
            params.append(end)
        sql += " ORDER BY bucket_start_ts"
        with self.reader() as conn:
            return [dict(row) for row in conn.execute(sql, params).fetchall()]

    def query_sleep(
        self, user_id: str, start: str | None = None, end: str | None = None
    ) -> list[dict[str, Any]]:
        sql = "SELECT * FROM sleep_sessions WHERE user_id = ?"
        params: list[Any] = [user_id]
        if start:
            sql += " AND local_date >= ?"
            params.append(start)
        if end:
            sql += " AND local_date <= ?"
            params.append(end)
        sql += " ORDER BY start_ts"
        with self.reader() as conn:
            return [dict(row) for row in conn.execute(sql, params).fetchall()]

    QUERY_TABLES: dict[str, tuple[str, str]] = {
        "heart_rate": ("heart_rate_samples", "ts"),
        "spo2": ("spo2_samples", "ts"),
        "stress": ("stress_samples", "ts"),
        "body": ("body_measurements", "ts"),
        "workouts": ("workouts", "start_ts"),
        "abnormal_heart_beat": ("abnormal_heart_beat_events", "start_ts"),
        "raw": ("raw_records", "measured_ts"),
    }

    def query_table(
        self,
        user_id: str,
        kind: str,
        *,
        start: str | None = None,
        end: str | None = None,
        limit: int | None = None,
        data_key: str | None = None,
    ) -> list[dict[str, Any]]:
        if kind not in self.QUERY_TABLES:
            raise ValueError(f"Unknown query type: {kind}")
        table, ts_col = self.QUERY_TABLES[kind]
        sql = f"SELECT * FROM {table} WHERE user_id = ?"
        params: list[Any] = [user_id]
        if kind == "raw" and data_key:
            sql += " AND data_key = ?"
            params.append(data_key)
        # Date filtering uses local_date where available; raw_records has it,
        # other tables store UTC epochs so filter by request-local date strings.
        if start or end:
            if table in ("raw_records",):
                if start:
                    sql += " AND local_date >= ?"
                    params.append(start)
                if end:
                    sql += " AND local_date <= ?"
                    params.append(end)
            else:
                if start:
                    sql += f" AND date({ts_col} + zone_offset, 'unixepoch') >= ?"
                    params.append(start)
                if end:
                    sql += f" AND date({ts_col} + zone_offset, 'unixepoch') <= ?"
                    params.append(end)
        sql += f" ORDER BY {ts_col} DESC" if limit else f" ORDER BY {ts_col}"
        if limit:
            sql += " LIMIT ?"
            params.append(limit)
        with self.reader() as conn:
            rows = [dict(row) for row in conn.execute(sql, params).fetchall()]
        if limit:
            rows.reverse()
        return rows
