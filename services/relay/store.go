package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	_ "modernc.org/sqlite"
)

// maxSourceTSFutureSkewMS bounds how far a device-supplied measurement
// timestamp may be ahead of server receipt time. A wrong watch RTC can put
// timestamps hours in the future; letting those into latest would block all
// subsequent corrected updates until wall-clock catches up.
const maxSourceTSFutureSkewMS int64 = 5 * 60 * 1000

type Store struct {
	db   *sql.DB
	path string
}

func sourceTSInFuture(ts, now int64) bool {
	return ts > now+maxSourceTSFutureSkewMS
}

func correctFutureSourceTS(ts, clientObservedAt, now int64) int64 {
	if ts <= 0 || !sourceTSInFuture(ts, now) {
		return ts
	}
	if clientObservedAt > 0 && !sourceTSInFuture(clientObservedAt, now) {
		return clientObservedAt
	}
	return now
}

type DeviceInfo struct {
	DisplayName string `json:"display_name"`
	Model       string `json:"model,omitempty"`
	Firmware    string `json:"firmware,omitempty"`
	CreatedAt   int64  `json:"created_at"`
	LastSeenAt  int64  `json:"last_seen_at"`
}

type LatestRecord struct {
	Device       DeviceInfo
	Version      int64
	SessionID    string
	State        map[string]FieldValue
	Metrics      map[string]FieldValue
	LastSeenAt   int64
	LastSourceTS int64
	UpdatedAt    int64
	Timing       Timing
}

type PublicLatest struct {
	Type         string                `json:"type"`
	Online       bool                  `json:"online"`
	Device       DeviceInfo            `json:"device"`
	Version      int64                 `json:"version"`
	SessionID    string                `json:"session_id"`
	State        map[string]FieldValue `json:"state"`
	Metrics      map[string]FieldValue `json:"metrics"`
	LastSeenAt   int64                 `json:"last_seen_at"`
	LastSourceTS int64                 `json:"last_source_ts"`
	UpdatedAt    int64                 `json:"updated_at"`
	ServerTime   int64                 `json:"server_time"`
	Timing       Timing                `json:"timing"`
}

func (r *LatestRecord) Public(online bool, now int64) PublicLatest {
	state := r.State
	if state == nil {
		state = map[string]FieldValue{}
	}
	metrics := r.Metrics
	if metrics == nil {
		metrics = map[string]FieldValue{}
	}
	return PublicLatest{
		Type:         "snapshot",
		Online:       online,
		Device:       r.Device,
		Version:      r.Version,
		SessionID:    r.SessionID,
		State:        state,
		Metrics:      metrics,
		LastSeenAt:   r.LastSeenAt,
		LastSourceTS: r.LastSourceTS,
		UpdatedAt:    r.UpdatedAt,
		ServerTime:   now,
		Timing:       r.Timing,
	}
}

type Sample struct {
	ID               int64  `json:"id"`
	SessionID        string `json:"session_id"`
	Seq              int64  `json:"seq"`
	Kind             string `json:"kind"`
	Name             string `json:"name"`
	ValueType        string `json:"value_type"`
	Value            any    `json:"value"`
	Source           string `json:"source,omitempty"`
	SourceTS         int64  `json:"source_ts"`
	ClientObservedAt int64  `json:"client_observed_at,omitempty"`
	ReceivedAt       int64  `json:"received_at"`
	Stale            bool   `json:"stale"`
}

type DailySnapshot struct {
	LocalDate       string   `json:"local_date"`
	TZOffsetMin     int64    `json:"tz_offset_min"`
	Steps           *int64   `json:"steps"`
	DistanceM       *float64 `json:"distance_m"`
	CaloriesKcal    *float64 `json:"calories_kcal"`
	ExerciseMinutes *int64   `json:"exercise_minutes"`
	StandCount      *int64   `json:"stand_count"`
	HRMaxToday      *int64   `json:"hr_max_today"`
	HRMinToday      *int64   `json:"hr_min_today"`
	HRRestingToday  *int64   `json:"hr_resting_today"`
	SourceTS        int64    `json:"source_ts"`
	ReceivedAt      int64    `json:"received_at"`
}

type HistoryFilter struct {
	Kind      string
	Name      string
	From      int64
	To        int64
	Limit     int
	HasCursor bool
	CursorTS  int64
	CursorID  int64
}

type HistoryPage struct {
	Items      []Sample `json:"items"`
	NextCursor string   `json:"next_cursor,omitempty"`
}

type DailyFilter struct {
	LocalDate  string
	FromDate   string
	ToDate     string
	LatestOnly bool
	Limit      int
}

type ApplyOutcome struct {
	Latest        *LatestRecord
	Changed       bool
	VersionBumped bool
	Event         *Sample
	EventData     json.RawMessage
	Timing        Timing
}

const migrationV1 = `
CREATE TABLE IF NOT EXISTS schema_migrations (
  version INTEGER PRIMARY KEY,
  applied_at INTEGER NOT NULL,
  description TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS device_info (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  display_name TEXT,
  model TEXT,
  firmware TEXT,
  created_at INTEGER,
  last_seen_at INTEGER
);

CREATE TABLE IF NOT EXISTS device_latest (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  version INTEGER NOT NULL DEFAULT 0,
  session_id TEXT NOT NULL DEFAULT '',
  state_json TEXT NOT NULL DEFAULT '{}',
  metrics_json TEXT NOT NULL DEFAULT '{}',
  last_seen_at INTEGER NOT NULL DEFAULT 0,
  last_source_ts INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS samples (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('metric', 'state', 'event')),
  name TEXT NOT NULL,
  value_type TEXT NOT NULL CHECK (value_type IN ('num', 'bool', 'enum', 'text', 'json')),
  value_num REAL,
  value_text TEXT,
  source TEXT,
  source_ts INTEGER NOT NULL,
  received_at INTEGER NOT NULL,
  stale INTEGER NOT NULL DEFAULT 0 CHECK (stale IN (0, 1)),
  CHECK (
    (value_type IN ('num', 'bool') AND value_num IS NOT NULL AND value_text IS NULL) OR
    (value_type IN ('enum', 'text', 'json') AND value_text IS NOT NULL AND value_num IS NULL)
  ),
  UNIQUE (session_id, seq, name)
);

CREATE INDEX IF NOT EXISTS idx_samples_lookup ON samples (kind, name, source_ts);
CREATE INDEX IF NOT EXISTS idx_samples_recent ON samples (source_ts);

CREATE TABLE IF NOT EXISTS daily_summary_snapshots (
  local_date TEXT NOT NULL,
  tz_offset_min INTEGER NOT NULL DEFAULT 0,
  steps INTEGER,
  distance_m REAL,
  calories_kcal REAL,
  exercise_minutes INTEGER,
  stand_hours INTEGER,
  hr_max_today INTEGER,
  hr_min_today INTEGER,
  hr_resting_today INTEGER,
  source_ts INTEGER NOT NULL,
  received_at INTEGER NOT NULL,
  PRIMARY KEY (local_date, source_ts)
);

CREATE INDEX IF NOT EXISTS idx_daily_summary_date_ts
  ON daily_summary_snapshots (local_date, source_ts DESC);

INSERT OR IGNORE INTO device_info (id, display_name, created_at, last_seen_at)
  VALUES (1, '', 0, 0);
INSERT OR IGNORE INTO device_latest (id, version, session_id, state_json, metrics_json, last_seen_at, last_source_ts, updated_at)
  VALUES (1, 0, '', '{}', '{}', 0, 0, 0);
`

const migrationV2 = `
CREATE TABLE IF NOT EXISTS commands (
  id TEXT PRIMARY KEY,
  action_json TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'api',
  status TEXT NOT NULL CHECK (status IN ('queued', 'sent', 'succeeded', 'failed', 'expired', 'canceled')),
  created_at INTEGER NOT NULL,
  sent_at INTEGER NOT NULL DEFAULT 0,
  expires_at INTEGER NOT NULL,
  completed_at INTEGER NOT NULL DEFAULT 0,
  ok INTEGER,
  error TEXT NOT NULL DEFAULT '',
  rtt_ms INTEGER,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_commands_status ON commands (status, created_at);
CREATE INDEX IF NOT EXISTS idx_commands_created ON commands (created_at DESC);
`

const migrationV3 = `
ALTER TABLE daily_summary_snapshots RENAME COLUMN stand_hours TO stand_count;
`

const migrationV4 = `
ALTER TABLE device_latest ADD COLUMN timing_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE samples ADD COLUMN client_observed_at INTEGER NOT NULL DEFAULT 0;
`

// Imported health records previously used the probe name in the source field.
// The capture identity and payload retain provenance; source identifies the uploader.
const migrationV5 = `
UPDATE samples SET source = 'android'
WHERE source = 'kairo_probe' AND session_id LIKE 'health:%';

UPDATE device_latest SET state_json = (
  SELECT json_group_object(key, json(CASE
    WHEN key IN ('sleep_state', 'sleep_stage') AND json_extract(value, '$.source') = 'kairo_probe'
    THEN json_set(value, '$.source', 'android') ELSE value END))
  FROM json_each(state_json)
), metrics_json = (
  SELECT json_group_object(key, json(CASE
    WHEN key IN ('hrv_ms', 'hrv_status', 'hrv_night', 'hrv_baseline', 'sleep_report', 'sleep_summary')
      AND json_extract(value, '$.source') = 'kairo_probe'
    THEN json_set(value, '$.source', 'android') ELSE value END))
  FROM json_each(metrics_json)
) WHERE id = 1;
`

const migrationV6 = `
CREATE TABLE IF NOT EXISTS silema_state (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  private INTEGER NOT NULL DEFAULT 0 CHECK (private IN (0, 1)),
  sleep_state TEXT NOT NULL DEFAULT 'unknown' CHECK (sleep_state IN ('unknown', 'awake', 'sleeping')),
  sleep_updated_at INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO silema_state (id, private, sleep_state, sleep_updated_at, updated_at)
VALUES (1, 0, 'unknown', 0, 0);
`

const migrationV7 = `
CREATE TABLE IF NOT EXISTS public_status_buckets (
  bucket_start INTEGER PRIMARY KEY,
  day TEXT NOT NULL,
  status TEXT NOT NULL,
  observed INTEGER NOT NULL DEFAULT 0,
  hr_bpm INTEGER,
  sleep_state TEXT NOT NULL DEFAULT 'unknown',
  generated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_public_status_buckets_day ON public_status_buckets(day);

CREATE TABLE IF NOT EXISTS public_daily (
  day TEXT PRIMARY KEY,
  status TEXT NOT NULL,
  uptime_pct REAL,
  sleep_grade TEXT NOT NULL DEFAULT 'unknown',
  observed_buckets INTEGER NOT NULL DEFAULT 0,
  expected_buckets INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS public_incidents (
  id TEXT PRIMARY KEY,
  component TEXT NOT NULL,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  summary TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  resolved_at INTEGER,
  source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('auto', 'manual')),
  status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved')),
  source_key TEXT UNIQUE,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_public_incidents_started ON public_incidents(started_at DESC);

CREATE TABLE IF NOT EXISTS public_status_meta (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  min_source_ts INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO public_status_meta (id, min_source_ts) VALUES (1, 0);
`

// public_observed_buckets is a small materialized index of the half-hour
// buckets that contain any non-stale sample. It keeps public status rebuilds
// from scanning raw samples over the full 30-day history window.
const migrationV12 = `
CREATE TABLE IF NOT EXISTS public_observed_buckets (
  bucket_start INTEGER PRIMARY KEY,
  first_ts INTEGER NOT NULL,
  last_ts INTEGER NOT NULL
);

INSERT OR REPLACE INTO public_observed_buckets (bucket_start, first_ts, last_ts)
SELECT (source_ts / 1800000) * 1800000, MIN(source_ts), MAX(source_ts)
FROM samples
WHERE stale = 0
GROUP BY 1;

CREATE TRIGGER IF NOT EXISTS trg_samples_observed_bucket_ai
AFTER INSERT ON samples
WHEN NEW.stale = 0
BEGIN
  INSERT INTO public_observed_buckets (bucket_start, first_ts, last_ts)
  VALUES ((NEW.source_ts / 1800000) * 1800000, NEW.source_ts, NEW.source_ts)
  ON CONFLICT(bucket_start) DO UPDATE SET
    first_ts = MIN(first_ts, excluded.first_ts),
    last_ts = MAX(last_ts, excluded.last_ts);
END;
`

func OpenStore(path string) (*Store, error) {
	if path == "" {
		path = "relay.db"
	}
	db, err := sql.Open("sqlite", path)
	if err != nil {
		return nil, fmt.Errorf("open sqlite: %w", err)
	}
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)
	db.SetConnMaxLifetime(0)

	for _, pragma := range []string{
		"PRAGMA journal_mode=WAL",
		"PRAGMA synchronous=NORMAL",
		"PRAGMA busy_timeout=5000",
		"PRAGMA foreign_keys=ON",
	} {
		if _, err := db.Exec(pragma); err != nil {
			db.Close()
			return nil, fmt.Errorf("configure sqlite (%s): %w", pragma, err)
		}
	}
	s := &Store{db: db, path: path}
	if err := s.migrate(context.Background()); err != nil {
		db.Close()
		return nil, err
	}
	if err := s.backfillSleepScore(context.Background()); err != nil {
		db.Close()
		return nil, fmt.Errorf("backfill sleep score: %w", err)
	}
	return s, nil
}

func (s *Store) Close() error {
	if s == nil || s.db == nil {
		return nil
	}
	return s.db.Close()
}

func (s *Store) migrate(ctx context.Context) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("begin migration: %w", err)
	}
	defer tx.Rollback()

	if _, err := tx.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS schema_migrations (
  version INTEGER PRIMARY KEY,
  applied_at INTEGER NOT NULL,
  description TEXT NOT NULL
)`); err != nil {
		return fmt.Errorf("create schema_migrations: %w", err)
	}
	var current int
	if err := tx.QueryRowContext(ctx, `SELECT COALESCE(MAX(version), 0) FROM schema_migrations`).Scan(&current); err != nil {
		return fmt.Errorf("read schema version: %w", err)
	}
	if current < 1 {
		if _, err := tx.ExecContext(ctx, migrationV1); err != nil {
			return fmt.Errorf("apply migration 1: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (1, ?, ?)`,
			nowMillis(), "initial single-device relay schema"); err != nil {
			return fmt.Errorf("record migration 1: %w", err)
		}
	}
	if current < 2 {
		if _, err := tx.ExecContext(ctx, migrationV2); err != nil {
			return fmt.Errorf("apply migration 2: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (2, ?, ?)`,
			nowMillis(), "server-to-device command queue"); err != nil {
			return fmt.Errorf("record migration 2: %w", err)
		}
	}
	if current < 3 {
		if _, err := tx.ExecContext(ctx, migrationV3); err != nil {
			return fmt.Errorf("apply migration 3: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (3, ?, ?)`,
			nowMillis(), "rename daily summary stand hours to stand count"); err != nil {
			return fmt.Errorf("record migration 3: %w", err)
		}
	}
	if current < 4 {
		if _, err := tx.ExecContext(ctx, migrationV4); err != nil {
			return fmt.Errorf("apply migration 4: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (4, ?, ?)`,
			nowMillis(), "uplink timing metadata and client observed timestamps"); err != nil {
			return fmt.Errorf("record migration 4: %w", err)
		}
	}
	if current < 5 {
		if _, err := tx.ExecContext(ctx, migrationV5); err != nil {
			return fmt.Errorf("apply migration 5: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (5, ?, ?)`,
			nowMillis(), "normalize capture health uploader source"); err != nil {
			return fmt.Errorf("record migration 5: %w", err)
		}
	}
	if current < 6 {
		if _, err := tx.ExecContext(ctx, migrationV6); err != nil {
			return fmt.Errorf("apply migration 6: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (6, ?, ?)`,
			nowMillis(), "public silema state and privacy"); err != nil {
			return fmt.Errorf("record migration 6: %w", err)
		}
	}
	if current < 7 {
		if _, err := tx.ExecContext(ctx, migrationV7); err != nil {
			return fmt.Errorf("apply migration 7: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (7, ?, ?)`,
			nowMillis(), "public status history, daily rollups, and incidents"); err != nil {
			return fmt.Errorf("record migration 7: %w", err)
		}
	}
	if current < 8 {
		if _, err := tx.ExecContext(ctx, migrationV8); err != nil {
			return fmt.Errorf("apply migration 8: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (8, ?, ?)`,
			nowMillis(), "public silema interactions and delivery policy"); err != nil {
			return fmt.Errorf("record migration 8: %w", err)
		}
	}
	if current < 9 {
		if _, err := tx.ExecContext(ctx, `ALTER TABLE public_incidents ADD COLUMN deleted_at INTEGER NOT NULL DEFAULT 0`); err != nil {
			return fmt.Errorf("apply migration 9: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (9, ?, ?)`,
			nowMillis(), "public incident deletion"); err != nil {
			return fmt.Errorf("record migration 9: %w", err)
		}
	}
	if current < 10 {
		if _, err := tx.ExecContext(ctx, `ALTER TABLE public_incidents ADD COLUMN timeline_json TEXT NOT NULL DEFAULT '[]'`); err != nil {
			return fmt.Errorf("apply migration 10: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (10, ?, ?)`,
			nowMillis(), "timestamped incident updates"); err != nil {
			return fmt.Errorf("record migration 10: %w", err)
		}
	}
	if current < 11 {
		if err := cleanupSleepIncidentAwakenings(ctx, tx); err != nil {
			return fmt.Errorf("apply migration 11: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (11, ?, ?)`,
			nowMillis(), "remove mid-sleep awakening updates from auto sleep incidents"); err != nil {
			return fmt.Errorf("record migration 11: %w", err)
		}
	}
	if current < 12 {
		if _, err := tx.ExecContext(ctx, migrationV12); err != nil {
			return fmt.Errorf("apply migration 12: %w", err)
		}
		if _, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations (version, applied_at, description) VALUES (12, ?, ?)`,
			nowMillis(), "materialize observed public status buckets"); err != nil {
			return fmt.Errorf("record migration 12: %w", err)
		}
	}
	return tx.Commit()
}

type sqlQuerier interface {
	QueryRowContext(ctx context.Context, query string, args ...any) *sql.Row
}

func loadDeviceInfo(ctx context.Context, q sqlQuerier) (DeviceInfo, error) {
	var d DeviceInfo
	err := q.QueryRowContext(ctx, `SELECT
  COALESCE(display_name, ''), COALESCE(model, ''), COALESCE(firmware, ''),
  COALESCE(created_at, 0), COALESCE(last_seen_at, 0)
  FROM device_info WHERE id = 1`).Scan(&d.DisplayName, &d.Model, &d.Firmware, &d.CreatedAt, &d.LastSeenAt)
	if errors.Is(err, sql.ErrNoRows) {
		return d, nil
	}
	return d, err
}

func loadLatestRecord(ctx context.Context, q sqlQuerier) (*LatestRecord, error) {
	rec := &LatestRecord{}
	var stateJSON, metricsJSON, timingJSON string
	err := q.QueryRowContext(ctx, `SELECT version, COALESCE(session_id, ''), state_json, metrics_json,
  last_seen_at, last_source_ts, updated_at, COALESCE(timing_json, '') FROM device_latest WHERE id = 1`).Scan(
		&rec.Version, &rec.SessionID, &stateJSON, &metricsJSON,
		&rec.LastSeenAt, &rec.LastSourceTS, &rec.UpdatedAt, &timingJSON,
	)
	if errors.Is(err, sql.ErrNoRows) {
		rec.State = map[string]FieldValue{}
		rec.Metrics = map[string]FieldValue{}
	} else if err != nil {
		return nil, err
	} else {
		rec.State = map[string]FieldValue{}
		rec.Metrics = map[string]FieldValue{}
		if strings.TrimSpace(stateJSON) != "" && strings.TrimSpace(stateJSON) != "null" {
			if err := json.Unmarshal([]byte(stateJSON), &rec.State); err != nil {
				return nil, fmt.Errorf("decode state_json: %w", err)
			}
		}
		if strings.TrimSpace(metricsJSON) != "" && strings.TrimSpace(metricsJSON) != "null" {
			if err := json.Unmarshal([]byte(metricsJSON), &rec.Metrics); err != nil {
				return nil, fmt.Errorf("decode metrics_json: %w", err)
			}
		}
		if rec.State == nil {
			rec.State = map[string]FieldValue{}
		}
		if rec.Metrics == nil {
			rec.Metrics = map[string]FieldValue{}
		}
		if strings.TrimSpace(timingJSON) != "" && strings.TrimSpace(timingJSON) != "null" {
			if err := json.Unmarshal([]byte(timingJSON), &rec.Timing); err != nil {
				return nil, fmt.Errorf("decode timing_json: %w", err)
			}
		}
	}
	dev, err := loadDeviceInfo(ctx, q)
	if err != nil {
		return nil, err
	}
	rec.Device = dev
	return rec, nil
}

func (s *Store) GetLatest(ctx context.Context) (*LatestRecord, error) {
	return loadLatestRecord(ctx, s.db)
}

// SaveTiming persists timing fields that are only known after the store
// transaction commits (currently the WebSocket ACK and broadcast stamps).
func (s *Store) SaveTiming(ctx context.Context, timing Timing) error {
	raw, err := json.Marshal(timing)
	if err != nil {
		return err
	}
	_, err = s.db.ExecContext(ctx, `UPDATE device_latest SET timing_json = ? WHERE id = 1`, string(raw))
	return err
}

func applyDeviceInfoToRecord(rec *LatestRecord, meta *DeviceMeta, now int64) {
	if meta != nil {
		if meta.DisplayName != "" {
			rec.Device.DisplayName = meta.DisplayName
		}
		if meta.Model != "" {
			rec.Device.Model = meta.Model
		}
		if meta.Firmware != "" {
			rec.Device.Firmware = meta.Firmware
		}
	}
	if rec.Device.CreatedAt == 0 {
		rec.Device.CreatedAt = now
	}
	rec.Device.LastSeenAt = now
}

func updateDeviceInfoTx(ctx context.Context, tx *sql.Tx, meta *DeviceMeta, now int64) error {
	if meta != nil {
		_, err := tx.ExecContext(ctx, `UPDATE device_info SET
  display_name = CASE WHEN ? <> '' THEN ? ELSE display_name END,
  model = CASE WHEN ? <> '' THEN ? ELSE model END,
  firmware = CASE WHEN ? <> '' THEN ? ELSE firmware END,
  created_at = CASE WHEN created_at = 0 THEN ? ELSE created_at END,
  last_seen_at = ?
  WHERE id = 1`,
			meta.DisplayName, meta.DisplayName,
			meta.Model, meta.Model,
			meta.Firmware, meta.Firmware,
			now, now)
		return err
	}
	_, err := tx.ExecContext(ctx, `UPDATE device_info SET
  created_at = CASE WHEN created_at = 0 THEN ? ELSE created_at END,
  last_seen_at = ? WHERE id = 1`, now, now)
	return err
}

func sampleExistsTx(ctx context.Context, tx *sql.Tx, sessionID string, seq int64, name string) (bool, error) {
	var exists int
	err := tx.QueryRowContext(ctx, `SELECT EXISTS(
  SELECT 1 FROM samples WHERE session_id = ? AND seq = ? AND name = ?
)`, sessionID, seq, name).Scan(&exists)
	return exists != 0, err
}

func hasSampleHistoryTx(ctx context.Context, tx *sql.Tx, kind, name string) (bool, error) {
	var exists int
	err := tx.QueryRowContext(ctx, `SELECT EXISTS(
  SELECT 1 FROM samples WHERE kind = ? AND name = ?
)`, kind, name).Scan(&exists)
	return exists != 0, err
}

func insertSampleTx(ctx context.Context, tx *sql.Tx, sessionID string, seq int64, kind, name string, valueType FieldType, value any, source string, sourceTS, clientObservedAt, receivedAt int64, stale bool) (int64, bool, error) {
	var valueNum any
	var valueText any
	switch valueType {
	case FieldNum:
		f, ok := toFloat(value)
		if !ok {
			return 0, false, fmt.Errorf("field %s: not a number", name)
		}
		valueNum = f
	case FieldBool:
		b, ok := value.(bool)
		if !ok {
			return 0, false, fmt.Errorf("field %s: not a bool", name)
		}
		if b {
			valueNum = 1.0
		} else {
			valueNum = 0.0
		}
	case FieldEnum, FieldText:
		str, ok := value.(string)
		if !ok {
			return 0, false, fmt.Errorf("field %s: not a string", name)
		}
		valueText = str
	case FieldJSON:
		b, err := json.Marshal(value)
		if err != nil {
			return 0, false, err
		}
		valueText = string(b)
	default:
		return 0, false, fmt.Errorf("field %s: unsupported type", name)
	}
	staleInt := 0
	if stale {
		staleInt = 1
	}
	res, err := tx.ExecContext(ctx, `INSERT OR IGNORE INTO samples
  (session_id, seq, kind, name, value_type, value_num, value_text, source, source_ts, client_observed_at, received_at, stale)
  VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
		sessionID, seq, kind, name, string(valueType), valueNum, valueText, source, sourceTS, clientObservedAt, receivedAt, staleInt)
	if err != nil {
		return 0, false, err
	}
	n, err := res.RowsAffected()
	if err != nil {
		return 0, false, err
	}
	if n == 0 {
		return 0, false, nil
	}
	id, err := res.LastInsertId()
	if err != nil {
		return 0, false, err
	}
	return id, true, nil
}

func insertDailySnapshotTx(ctx context.Context, tx *sql.Tx, d *DailySummaryData, sourceTS, receivedAt int64) error {
	tz := int64(0)
	if d.TZOffsetMin != nil {
		tz = *d.TZOffsetMin
	}
	nullInt := func(p *int64) any {
		if p == nil {
			return nil
		}
		return *p
	}
	nullFloat := func(p *float64) any {
		if p == nil {
			return nil
		}
		return *p
	}
	_, err := tx.ExecContext(ctx, `INSERT OR IGNORE INTO daily_summary_snapshots
  (local_date, tz_offset_min, steps, distance_m, calories_kcal, exercise_minutes, stand_count,
   hr_max_today, hr_min_today, hr_resting_today, source_ts, received_at)
  VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
		d.LocalDate, tz,
		nullInt(d.Steps), nullFloat(d.DistanceM), nullFloat(d.CaloriesKcal),
		nullInt(d.ExerciseMinutes), nullInt(d.StandCount),
		nullInt(d.HRMaxToday), nullInt(d.HRMinToday), nullInt(d.HRRestingToday),
		sourceTS, receivedAt)
	return err
}

func effectiveFieldSourceTS(msg *UplinkMessage, name string, fv FieldValue, value any) (int64, error) {
	if name == "daily_summary" {
		d, err := ParseDailySummary(value)
		if err != nil {
			return 0, err
		}
		if d.SourceTS > 0 {
			return d.SourceTS, nil
		}
	}
	if fv.SourceTS > 0 {
		return fv.SourceTS, nil
	}
	if msg.SourceTS > 0 {
		return msg.SourceTS, nil
	}
	return 0, fmt.Errorf("%s: source_ts is required", name)
}

func applyFieldGroupTx(ctx context.Context, tx *sql.Tx, msg *UplinkMessage, kind string, incoming map[string]FieldValue, current map[string]FieldValue, specs map[string]FieldSpec, now int64) (changed bool, versionBumped bool, err error) {
	for name, fv := range incoming {
		spec, ok := specs[name]
		if !ok {
			return false, false, fmt.Errorf("unknown %s field %q", kind, name)
		}
		// A previously queued telemetry message may still contain the older
		// sleep/HRV fields. Acknowledge it and apply its other measurements.
		if spec.CaptureOnly && (msg.Type != "event" || msg.Name != "health.capture") {
			continue
		}
		norm, err := normalizeFieldValue(fv.Value, spec)
		if err != nil {
			return false, false, fmt.Errorf("%s.%s: %w", kind, name, err)
		}
		srcTS, err := effectiveFieldSourceTS(msg, name, fv, norm)
		if err != nil {
			return false, false, fmt.Errorf("%s.%s: %w", kind, name, err)
		}
		existing, exists := current[name]
		clientObservedAt := incomingClientObservedAt(fv)
		srcTS = correctFutureSourceTS(srcTS, clientObservedAt, now)

		if fv.Stale {
			if exists && !existing.Stale {
				continue
			}
			changedAt := srcTS
			if exists && valuesEqual(existing.Value, norm) && existing.SourceTS == srcTS && existing.ChangedAt > 0 && !sourceTSInFuture(existing.ChangedAt, now) {
				changedAt = existing.ChangedAt
			}
			next := FieldValue{
				Value: norm, Source: fv.Source, SourceTS: srcTS,
				ClientObservedAt: clientObservedAt, ObservedAt: now, ChangedAt: changedAt, Stale: true,
			}
			if !exists || !fieldsEqual(existing, next) {
				current[name] = next
				changed = true
				versionBumped = true
			}
			continue
		}

		// An already-seen (session_id, seq, name) must not overwrite latest or append history.
		seen, err := sampleExistsTx(ctx, tx, msg.SessionID, msg.Seq, name)
		if err != nil {
			return false, false, err
		}
		if seen {
			continue
		}

		// A legacy/corrupt future latest timestamp (e.g. from an unsynced watch
		// RTC) must not permanently reject the device's corrected timestamps.
		existingInvalidFuture := exists && sourceTSInFuture(existing.SourceTS, now)

		// Older source_ts never overwrites a newer field. Daily summaries still archive
		// their own day snapshot even when they arrive after a newer day's latest summary.
		if exists && !existingInvalidFuture && srcTS < existing.SourceTS {
			if name == "daily_summary" {
				daily, err := ParseDailySummary(norm)
				if err != nil {
					return false, false, err
				}
				dailyTS := daily.SourceTS
				if dailyTS <= 0 {
					dailyTS = srcTS
				}
				dailyTS = correctFutureSourceTS(dailyTS, clientObservedAt, now)
				if err := insertDailySnapshotTx(ctx, tx, daily, dailyTS, now); err != nil {
					return false, false, err
				}
			}
			continue
		}
		// Same timestamp and same value is an idempotent duplicate; keep latest unchanged.
		if exists && !existingInvalidFuture && srcTS == existing.SourceTS && !existing.Stale && valuesEqual(existing.Value, norm) {
			continue
		}

		valueChanged := !exists || existing.Stale || !valuesEqual(existing.Value, norm)
		changedAt := srcTS
		if exists && !valueChanged && !existing.Stale && existing.ChangedAt > 0 && !sourceTSInFuture(existing.ChangedAt, now) {
			changedAt = existing.ChangedAt
		}
		next := FieldValue{
			Value: norm, Source: fv.Source, SourceTS: srcTS,
			ClientObservedAt: clientObservedAt, ObservedAt: now, ChangedAt: changedAt, Stale: false,
		}
		if !exists || !fieldsEqual(existing, next) {
			current[name] = next
			changed = true
			versionBumped = true
		}

		if name == "daily_summary" {
			daily, err := ParseDailySummary(norm)
			if err != nil {
				return false, false, err
			}
			dailyTS := daily.SourceTS
			if dailyTS <= 0 {
				dailyTS = srcTS
			}
			dailyTS = correctFutureSourceTS(dailyTS, clientObservedAt, now)
			if err := insertDailySnapshotTx(ctx, tx, daily, dailyTS, now); err != nil {
				return false, false, err
			}
			continue
		}

		shouldAppend := false
		if msg.Type == "update" {
			shouldAppend = valueChanged
		} else {
			// snapshot: append a baseline only when the value differs from latest or no history exists yet.
			if valueChanged {
				shouldAppend = true
			} else {
				history, err := hasSampleHistoryTx(ctx, tx, kind, name)
				if err != nil {
					return false, false, err
				}
				shouldAppend = !history
			}
		}
		if shouldAppend {
			if _, _, err := insertSampleTx(ctx, tx, msg.SessionID, msg.Seq, kind, name, spec.Type, norm, fv.Source, srcTS, clientObservedAt, now, false); err != nil {
				return false, false, err
			}
		}
	}
	return changed, versionBumped, nil
}

func telemetryTimingInputs(msg *UplinkMessage, now int64) (sourceTS, clientObservedAt int64) {
	switch msg.Type {
	case "snapshot", "update":
		for _, group := range []map[string]FieldValue{msg.State, msg.Metrics} {
			for name, fv := range group {
				norm, err := normalizeFieldValue(fv.Value, fieldSpecFor(name))
				if err == nil {
					if ts, err := effectiveFieldSourceTS(msg, name, fv, norm); err == nil && ts > sourceTS {
						sourceTS = ts
					}
				}
				if ts := incomingClientObservedAt(fv); ts > clientObservedAt {
					clientObservedAt = ts
				}
			}
		}
		if sourceTS == 0 {
			sourceTS = msg.SourceTS
		}
		if clientObservedAt == 0 {
			clientObservedAt = msg.SourceTS
		}
	case "event":
		sourceTS = msg.SourceTS
		clientObservedAt = msg.SourceTS
	default:
		sourceTS = msg.SourceTS
	}
	sourceTS = correctFutureSourceTS(sourceTS, clientObservedAt, now)
	return sourceTS, clientObservedAt
}

func (s *Store) Apply(ctx context.Context, msg *UplinkMessage, now int64) (*ApplyOutcome, error) {
	if err := msg.Validate(); err != nil {
		return nil, err
	}
	started := time.Now()
	sourceTS, clientObservedAt := telemetryTimingInputs(msg, now)
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()

	rec, err := loadLatestRecord(ctx, tx)
	if err != nil {
		return nil, err
	}
	if sourceTSInFuture(rec.LastSourceTS, now) {
		rec.LastSourceTS = 0
	}
	if err := updateDeviceInfoTx(ctx, tx, msg.Device, now); err != nil {
		return nil, err
	}
	applyDeviceInfoToRecord(rec, msg.Device, now)

	out := &ApplyOutcome{}
	if msg.Type == "snapshot" || msg.Type == "update" {
		stateChanged, stateBumped, err := applyFieldGroupTx(ctx, tx, msg, "state", msg.State, rec.State, stateFieldSpecs, now)
		if err != nil {
			return nil, err
		}
		metricChanged, metricBumped, err := applyFieldGroupTx(ctx, tx, msg, "metric", msg.Metrics, rec.Metrics, metricFieldSpecs, now)
		if err != nil {
			return nil, err
		}
		if incoming, ok := msg.Metrics["daily_summary"]; ok && !incoming.Stale {
			// Any new daily snapshot can change the local timezone used to
			// classify main sleep versus naps, including older day snapshots.
			changed, err := refreshLatestSleepTx(ctx, tx, rec, now)
			if err != nil {
				return nil, err
			}
			metricChanged = metricChanged || changed
			metricBumped = metricBumped || changed
		}
		out.Changed = stateChanged || metricChanged
		out.VersionBumped = stateBumped || metricBumped
		if out.VersionBumped {
			rec.Version++
		}
		if msg.SessionID != "" {
			rec.SessionID = msg.SessionID
		}
		if msg.SourceTS > 0 {
			msgSourceTS := correctFutureSourceTS(msg.SourceTS, clientObservedAt, now)
			if msgSourceTS > rec.LastSourceTS {
				rec.LastSourceTS = msgSourceTS
			}
		} else {
			for _, group := range []map[string]FieldValue{msg.State, msg.Metrics} {
				for name, fv := range group {
					norm, _ := normalizeFieldValue(fv.Value, fieldSpecFor(name))
					ts, _ := effectiveFieldSourceTS(msg, name, fv, norm)
					ts = correctFutureSourceTS(ts, incomingClientObservedAt(fv), now)
					if ts > rec.LastSourceTS {
						rec.LastSourceTS = ts
					}
				}
			}
		}
		rec.LastSeenAt = now
		rec.UpdatedAt = now
		stateJSON, err := json.Marshal(rec.State)
		if err != nil {
			return nil, err
		}
		metricsJSON, err := json.Marshal(rec.Metrics)
		if err != nil {
			return nil, err
		}
		if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET
  version = ?, session_id = ?, state_json = ?, metrics_json = ?,
  last_seen_at = ?, last_source_ts = ?, updated_at = ? WHERE id = 1`,
			rec.Version, rec.SessionID, string(stateJSON), string(metricsJSON),
			rec.LastSeenAt, rec.LastSourceTS, rec.UpdatedAt); err != nil {
			return nil, err
		}
	} else if msg.Type == "keepalive" {
		if len(msg.State) == 0 && len(msg.Metrics) == 0 {
			// No field list means keep alive all currently valid cached fields.
			for name, fv := range rec.State {
				if fv.Stale || stateFieldSpecs[name].CaptureOnly {
					continue
				}
				fv.ObservedAt = now
				rec.State[name] = fv
				out.Changed = true
				out.VersionBumped = true
			}
			for name, fv := range rec.Metrics {
				if fv.Stale || metricFieldSpecs[name].CaptureOnly {
					continue
				}
				fv.ObservedAt = now
				rec.Metrics[name] = fv
				out.Changed = true
				out.VersionBumped = true
			}
		} else {
			for name, fv := range msg.State {
				if stateFieldSpecs[name].CaptureOnly {
					continue
				}
				if fv.Stale {
					return nil, fmt.Errorf("state.%s: keepalive field must not be stale", name)
				}
				existing, ok := rec.State[name]
				if !ok || existing.Stale {
					continue
				}
				if existing.ObservedAt != now {
					existing.ObservedAt = now
					rec.State[name] = existing
					out.Changed = true
					out.VersionBumped = true
				}
			}
			for name, fv := range msg.Metrics {
				if metricFieldSpecs[name].CaptureOnly {
					continue
				}
				if fv.Stale {
					return nil, fmt.Errorf("metrics.%s: keepalive field must not be stale", name)
				}
				existing, ok := rec.Metrics[name]
				if !ok || existing.Stale {
					continue
				}
				if existing.ObservedAt != now {
					existing.ObservedAt = now
					rec.Metrics[name] = existing
					out.Changed = true
					out.VersionBumped = true
				}
			}
		}
		if out.VersionBumped {
			rec.Version++
		}
		rec.SessionID = msg.SessionID
		if msg.SourceTS > rec.LastSourceTS {
			rec.LastSourceTS = msg.SourceTS
		}
		rec.LastSeenAt = now
		rec.UpdatedAt = now
		stateJSON, err := json.Marshal(rec.State)
		if err != nil {
			return nil, err
		}
		metricsJSON, err := json.Marshal(rec.Metrics)
		if err != nil {
			return nil, err
		}
		if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET
  version = ?, session_id = ?, state_json = ?, metrics_json = ?,
  last_seen_at = ?, last_source_ts = ?, updated_at = ? WHERE id = 1`,
			rec.Version, rec.SessionID, string(stateJSON), string(metricsJSON),
			rec.LastSeenAt, rec.LastSourceTS, rec.UpdatedAt); err != nil {
			return nil, err
		}
	} else if msg.Type == "event" {
		sample := Sample{
			SessionID: msg.SessionID, Seq: msg.Seq, Kind: "event", Name: msg.Name,
			ValueType: string(FieldJSON), Source: msg.Source, SourceTS: msg.SourceTS,
			ClientObservedAt: clientObservedAt, ReceivedAt: now,
		}
		var decoded any
		if err := json.Unmarshal(msg.Data, &decoded); err != nil {
			return nil, fmt.Errorf("invalid event data: %w", err)
		}
		sample.Value = decoded
		if msg.Name == "health.capture" {
			insertedRecords, changed, err := applyCaptureHealthTx(ctx, tx, msg, rec, now)
			if err != nil {
				return nil, err
			}
			if len(insertedRecords) > 0 {
				eventData, err := json.Marshal(map[string]any{"records": insertedRecords})
				if err != nil {
					return nil, err
				}
				var filtered any
				if err := json.Unmarshal(eventData, &filtered); err != nil {
					return nil, err
				}
				sample.Value = filtered
				out.Event = &sample
				out.EventData = eventData
			}
			out.Changed, out.VersionBumped = changed, changed
			if changed {
				rec.Version++
			}
			rec.SessionID = msg.SessionID
			stateJSON, err := json.Marshal(rec.State)
			if err != nil {
				return nil, err
			}
			metricsJSON, err := json.Marshal(rec.Metrics)
			if err != nil {
				return nil, err
			}
			if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET version = ?, session_id = ?, state_json = ?, metrics_json = ? WHERE id = 1`,
				rec.Version, rec.SessionID, string(stateJSON), string(metricsJSON)); err != nil {
				return nil, err
			}
		} else {
			id, inserted, err := insertSampleTx(ctx, tx, msg.SessionID, msg.Seq, "event", msg.Name, FieldJSON, msg.Data, msg.Source, msg.SourceTS, clientObservedAt, now, false)
			if err != nil {
				return nil, err
			}
			if inserted {
				sample.ID = id
				out.Event = &sample
			}
		}
		if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET
  last_seen_at = ?, last_source_ts = MAX(last_source_ts, ?), updated_at = ? WHERE id = 1`,
			now, msg.SourceTS, now); err != nil {
			return nil, err
		}
		if msg.SourceTS > rec.LastSourceTS {
			rec.LastSourceTS = msg.SourceTS
		}
		rec.LastSeenAt = now
		rec.UpdatedAt = now
	} else if msg.Type == "cmd_ack" {
		if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET last_seen_at = ?, updated_at = ? WHERE id = 1`, now, now); err != nil {
			return nil, err
		}
		rec.LastSeenAt = now
		rec.UpdatedAt = now
	} else if msg.Type == "ping" {
		if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET last_seen_at = ?, updated_at = ? WHERE id = 1`, now, now); err != nil {
			return nil, err
		}
		rec.LastSeenAt = now
		rec.UpdatedAt = now
	}

	elapsed := time.Since(started)
	timing := Timing{
		SourceTS:         sourceTS,
		ClientObservedAt: clientObservedAt,
		ReceivedAt:       now,
		StoredAt:         now + elapsed.Milliseconds(),
		ApplyMS:          float64(elapsed.Microseconds()) / 1000.0,
	}
	out.Timing = timing
	if msg.Type == "snapshot" || msg.Type == "update" {
		rec.Timing = timing
		rawTiming, err := json.Marshal(timing)
		if err != nil {
			return nil, err
		}
		if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET timing_json = ? WHERE id = 1`, string(rawTiming)); err != nil {
			return nil, err
		}
	}

	if err := tx.Commit(); err != nil {
		return nil, err
	}
	out.Latest = rec
	return out, nil
}

func fieldSpecFor(name string) FieldSpec {
	if spec, ok := stateFieldSpecs[name]; ok {
		return spec
	}
	return metricFieldSpecs[name]
}

func (s *Store) TouchSeen(ctx context.Context, now int64) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := updateDeviceInfoTx(ctx, tx, nil, now); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET last_seen_at = ?, updated_at = ? WHERE id = 1`, now, now); err != nil {
		return err
	}
	return tx.Commit()
}

func sampleValueFromColumns(valueType string, num sql.NullFloat64, text sql.NullString) any {
	switch valueType {
	case string(FieldNum):
		if num.Valid {
			return num.Float64
		}
		return nil
	case string(FieldBool):
		return num.Valid && num.Float64 != 0
	case string(FieldEnum), string(FieldText):
		return text.String
	case string(FieldJSON):
		var v any
		if err := json.Unmarshal([]byte(text.String), &v); err == nil {
			return v
		}
		return text.String
	default:
		return nil
	}
}

func (s *Store) QueryHistory(ctx context.Context, f HistoryFilter) (*HistoryPage, error) {
	if f.Limit <= 0 {
		f.Limit = 200
	}
	if f.Limit > 1000 {
		f.Limit = 1000
	}
	var b strings.Builder
	b.WriteString(`SELECT id, session_id, seq, kind, name, value_type, value_num, value_text, source, source_ts, client_observed_at, received_at, stale FROM samples WHERE 1=1`)
	args := []any{}
	if f.Kind != "" {
		b.WriteString(` AND kind = ?`)
		args = append(args, f.Kind)
	}
	if f.Name != "" {
		b.WriteString(` AND name = ?`)
		args = append(args, f.Name)
	}
	if f.From > 0 {
		b.WriteString(` AND source_ts >= ?`)
		args = append(args, f.From)
	}
	if f.To > 0 {
		b.WriteString(` AND source_ts <= ?`)
		args = append(args, f.To)
	}
	if f.HasCursor {
		b.WriteString(` AND (source_ts < ? OR (source_ts = ? AND id < ?))`)
		args = append(args, f.CursorTS, f.CursorTS, f.CursorID)
	}
	b.WriteString(` ORDER BY source_ts DESC, id DESC LIMIT ?`)
	args = append(args, f.Limit+1)

	rows, err := s.db.QueryContext(ctx, b.String(), args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	items := make([]Sample, 0, f.Limit)
	for rows.Next() {
		var item Sample
		var num sql.NullFloat64
		var text, source sql.NullString
		var stale int
		if err := rows.Scan(&item.ID, &item.SessionID, &item.Seq, &item.Kind, &item.Name,
			&item.ValueType, &num, &text, &source, &item.SourceTS, &item.ClientObservedAt, &item.ReceivedAt, &stale); err != nil {
			return nil, err
		}
		item.Source = source.String
		item.Stale = stale != 0
		item.Value = sampleValueFromColumns(item.ValueType, num, text)
		items = append(items, item)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	page := &HistoryPage{Items: items}
	if len(items) > f.Limit {
		page.Items = items[:f.Limit]
		last := page.Items[len(page.Items)-1]
		page.NextCursor = fmt.Sprintf("%d:%d", last.SourceTS, last.ID)
	}
	return page, nil
}

func ptrInt64(v sql.NullInt64) *int64 {
	if !v.Valid {
		return nil
	}
	n := v.Int64
	return &n
}

func ptrFloat64(v sql.NullFloat64) *float64 {
	if !v.Valid {
		return nil
	}
	f := v.Float64
	return &f
}

func (s *Store) QueryDaily(ctx context.Context, f DailyFilter) ([]DailySnapshot, error) {
	if f.Limit <= 0 {
		f.Limit = 200
	}
	if f.Limit > 1000 {
		f.Limit = 1000
	}
	var b strings.Builder
	b.WriteString(`SELECT d.local_date, d.tz_offset_min, d.steps, d.distance_m, d.calories_kcal,
  d.exercise_minutes, d.stand_count, d.hr_max_today, d.hr_min_today, d.hr_resting_today,
  d.source_ts, d.received_at FROM daily_summary_snapshots d WHERE 1=1`)
	args := []any{}
	if f.LocalDate != "" {
		b.WriteString(` AND d.local_date = ?`)
		args = append(args, f.LocalDate)
	}
	if f.FromDate != "" {
		b.WriteString(` AND d.local_date >= ?`)
		args = append(args, f.FromDate)
	}
	if f.ToDate != "" {
		b.WriteString(` AND d.local_date <= ?`)
		args = append(args, f.ToDate)
	}
	if f.LatestOnly {
		b.WriteString(` AND d.source_ts = (
  SELECT MAX(d2.source_ts) FROM daily_summary_snapshots d2 WHERE d2.local_date = d.local_date
)`)
	}
	b.WriteString(` ORDER BY d.local_date DESC, d.source_ts DESC LIMIT ?`)
	args = append(args, f.Limit)

	rows, err := s.db.QueryContext(ctx, b.String(), args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	items := make([]DailySnapshot, 0)
	for rows.Next() {
		var d DailySnapshot
		var steps, exercise, stand, hrMax, hrMin, hrRest sql.NullInt64
		var dist, cal sql.NullFloat64
		if err := rows.Scan(&d.LocalDate, &d.TZOffsetMin, &steps, &dist, &cal,
			&exercise, &stand, &hrMax, &hrMin, &hrRest, &d.SourceTS, &d.ReceivedAt); err != nil {
			return nil, err
		}
		d.Steps = ptrInt64(steps)
		d.DistanceM = ptrFloat64(dist)
		d.CaloriesKcal = ptrFloat64(cal)
		d.ExerciseMinutes = ptrInt64(exercise)
		d.StandCount = ptrInt64(stand)
		d.HRMaxToday = ptrInt64(hrMax)
		d.HRMinToday = ptrInt64(hrMin)
		d.HRRestingToday = ptrInt64(hrRest)
		items = append(items, d)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	return items, nil
}
