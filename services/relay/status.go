package main

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"slices"
	"sort"
	"strings"
	"time"
)

const (
	// Automatic incident generation is intentionally disabled. Only manually
	// created incidents are persisted and shown on the public status page.
	autoIncidentsEnabled = false

	statusBucketMS     = int64(30 * 60 * 1000)
	statusHourMS       = int64(60 * 60 * 1000)
	statusDayMS        = int64(24 * 60 * 60 * 1000)
	statusHistoryDay   = 30
	statusSlotCount    = 48
	statusSlotSettleMS = int64(5 * 60 * 1000)
	statusTimezone     = "Asia/Shanghai"
	publicSlotCurrent  = "current"
	publicSlotSettling = "settling"
	publicSlotFinal    = "final"
)

var statusLocation = time.FixedZone(statusTimezone, 8*60*60)

// PublicStatusPage is the public status-page projection. History is coarse:
// 30 daily bars for Core Vitality and 48 rolling half-hour bars for the last
// 24 hours of Cardiac & Sleep. No raw samples or device identifiers cross it.
type PublicStatusPage struct {
	Private      bool              `json:"private"`
	Overall      string            `json:"overall"`
	Meta         PublicStatusMeta  `json:"meta"`
	Components   []PublicComponent `json:"components"`
	CoreHistory  []PublicDay       `json:"core_history"`
	CardiacSleep []PublicSlot      `json:"cardiac_sleep"`
	Incidents    []PublicIncident  `json:"incidents"`
}

type PublicStatusMeta struct {
	GeneratedAt   int64    `json:"generated_at"`
	HRDelayMin    int      `json:"hr_delay_min"`
	HRDelayMax    int      `json:"hr_delay_max"`
	BucketMin     int      `json:"bucket_minutes"`
	SlotSettleMin int      `json:"slot_settle_minutes"`
	Timezone      string   `json:"timezone"`
	Today         string   `json:"today"`
	Yesterday     string   `json:"yesterday"`
	DaysObserved  int      `json:"days_observed"`
	UptimePct     *float64 `json:"uptime_pct"`
}

type PublicComponent struct {
	ID     string `json:"id"`
	Label  string `json:"label"`
	Status string `json:"status"`
	Detail string `json:"detail,omitempty"`
}

type PublicDay struct {
	Day        string   `json:"day"`
	Status     string   `json:"status"`
	UptimePct  *float64 `json:"uptime_pct"`
	SleepGrade string   `json:"sleep_grade"`
	SleepScore *float64 `json:"sleep_score,omitempty"`
}

type PublicSlot struct {
	Start      int64  `json:"start"`
	Status     string `json:"status"`
	Bpm        *int   `json:"bpm,omitempty"`
	SleepState string `json:"sleep_state"`
	Phase      string `json:"phase"`
}

type PublicIncident struct {
	ID           string           `json:"id"`
	Day          string           `json:"day"`
	Component    string           `json:"component"`
	Kind         string           `json:"kind"`
	Title        string           `json:"title"`
	Summary      string           `json:"summary"`
	StartedAt    int64            `json:"started_at"`
	ResolvedAt   *int64           `json:"resolved_at,omitempty"`
	StartedHour  string           `json:"started_hour"`
	ResolvedHour *string          `json:"resolved_hour,omitempty"`
	Ongoing      bool             `json:"ongoing"`
	Source       string           `json:"source"`
	Timeline     []incidentUpdate `json:"timeline,omitempty"`
}

type incidentUpdate struct {
	At    int64  `json:"at"`
	Title string `json:"title,omitempty"`
	Text  string `json:"text"`
}

type statusBucketRow struct {
	BucketStart int64
	Day         string
	Status      string
	Observed    bool
	Bpm         *int
	SleepState  string
	GeneratedAt int64
}

type statusDailyRow struct {
	Day             string
	Status          string
	UptimePct       *float64
	SleepGrade      string
	ObservedBuckets int
	ExpectedBuckets int
	UpdatedAt       int64
}

type autoIncidentInput struct {
	Component    string
	Kind         string
	Title        string
	StartedAt    int64
	ResolvedAt   *int64
	SourceKey    string
	Timeline     []incidentUpdate
	SleepThrough int64
}

type incidentRow struct {
	ID         string
	SourceKey  string
	Component  string
	Kind       string
	Title      string
	Summary    string
	StartedAt  int64
	ResolvedAt *int64
	Source     string
	Status     string
	CreatedAt  int64
	UpdatedAt  int64
	Timeline   []incidentUpdate
}

func statusBucketStart(ts int64) int64 {
	if ts < 0 {
		return ts - ts%statusBucketMS
	}
	return ts - ts%statusBucketMS
}

// publicSlotPhase marks the active half-hour slot and gives the just-ended slot
// a short settlement window before it becomes part of finalized history.
func publicSlotPhase(slotStart, bucket int64) string {
	slotEnd := slotStart + statusBucketMS
	switch {
	case bucket < slotEnd:
		return publicSlotCurrent
	case bucket < slotEnd+statusSlotSettleMS:
		return publicSlotSettling
	default:
		return publicSlotFinal
	}
}

func statusDayStart(ts int64) int64 {
	t := time.UnixMilli(ts).In(statusLocation)
	y, m, d := t.Date()
	return time.Date(y, m, d, 0, 0, 0, 0, statusLocation).UnixMilli()
}

func statusDayKey(ts int64) string {
	return time.UnixMilli(ts).In(statusLocation).Format("2006-01-02")
}

func formatStatusHour(ts int64) string {
	return time.UnixMilli(ts).In(statusLocation).Format("15:04")
}

func roundStatusPct(v float64) float64 {
	return math.Round(v*10) / 10
}

func newIncidentID() string {
	var buf [8]byte
	if _, err := rand.Read(buf[:]); err != nil {
		return fmt.Sprintf("inc_%x", time.Now().UnixNano())
	}
	return "inc_" + hex.EncodeToString(buf[:])
}

func (s *Store) queryObservedStatusBuckets(ctx context.Context, from, to int64) (map[int64]observedStatusBucket, error) {
	rows, err := s.db.QueryContext(ctx, `
		SELECT bucket_start, first_ts, last_ts
		FROM public_observed_buckets
		WHERE bucket_start >= ? AND bucket_start < ?
		ORDER BY bucket_start`, from, to)
	if err != nil {
		return nil, fmt.Errorf("query observed public buckets: %w", err)
	}
	defer rows.Close()
	out := make(map[int64]observedStatusBucket)
	for rows.Next() {
		var bucket int64
		var observed observedStatusBucket
		if err := rows.Scan(&bucket, &observed.First, &observed.Last); err != nil {
			return nil, err
		}
		out[bucket] = observed
	}
	return out, rows.Err()
}

// clampIncidentScanStart limits historical replay to the public incident
// window even when an old auto incident is still open.
func clampIncidentScanStart(anchor sql.NullInt64, fallback, floor int64) int64 {
	start := fallback
	if anchor.Valid && anchor.Int64 < start {
		start = anchor.Int64
	}
	return max(start, floor)
}

type publicHRSample struct {
	TS  int64
	BPM float64
}

// queryPublicHRSamples returns samples in [from, before), so the still-open
// 5-minute bucket is never included.
func (s *Store) queryPublicHRSamples(ctx context.Context, from, before int64) ([]publicHRSample, error) {
	rows, err := s.db.QueryContext(ctx, `
		SELECT source_ts, value_num
		FROM samples
		WHERE kind = 'metric' AND name = 'hr_bpm' AND stale = 0
		  AND value_num IS NOT NULL AND value_num > 0 AND value_num <= 300
		  AND source_ts >= ? AND source_ts < ?
		ORDER BY source_ts ASC, id ASC`, from, before)
	if err != nil {
		return nil, fmt.Errorf("query public hr samples: %w", err)
	}
	defer rows.Close()
	out := make([]publicHRSample, 0, 256)
	for rows.Next() {
		var ts int64
		var bpm sql.NullFloat64
		if err := rows.Scan(&ts, &bpm); err != nil {
			return nil, err
		}
		if bpm.Valid {
			out = append(out, publicHRSample{TS: ts, BPM: bpm.Float64})
		}
	}
	return out, rows.Err()
}

func publicWornState(latest *LatestRecord) (bool, int64) {
	if latest == nil {
		return false, 0
	}
	fv, ok := latest.State["worn"]
	if !ok || fv.Stale || fv.SourceTS <= 0 {
		return false, 0
	}
	worn, ok := fv.Value.(bool)
	if !ok || !worn {
		return false, 0
	}
	changedAt := fv.ChangedAt
	if changedAt <= 0 {
		changedAt = fv.SourceTS
	}
	return true, changedAt
}

func roundPublicHR(raw float64) int {
	rounded := int(math.Round(raw/publicHRRoundBPM) * publicHRRoundBPM)
	if rounded < 20 {
		return 20
	}
	if rounded > 240 {
		return 240
	}
	return rounded
}

const publicHRRoundBPM = 5.0

// publicHRBuckets aggregates raw, non-stale heart-rate samples into completed
// aligned 5-minute buckets. It is the single projection used by the live
// status endpoint and every status-page heart-rate slot.
func publicHRBuckets(samples []publicHRSample, before int64) map[int64]*int {
	type bucketAcc struct {
		sum   float64
		count int
	}
	acc := make(map[int64]*bucketAcc)
	for _, sample := range samples {
		if sample.TS <= 0 || sample.TS >= before {
			continue
		}
		start := sample.TS - sample.TS%silemaBucketMS
		item := acc[start]
		if item == nil {
			item = &bucketAcc{}
			acc[start] = item
		}
		item.sum += sample.BPM
		item.count++
	}
	out := make(map[int64]*int, len(acc))
	for start, item := range acc {
		if item.count == 0 {
			continue
		}
		rounded := roundPublicHR(item.sum / float64(item.count))
		out[start] = &rounded
	}
	return out
}

// latestPublicHRBucket picks the newest completed 5-minute bucket whose start
// is not earlier than minStart. For live HR, minStart enforces both the
// 15-minute freshness cutoff and the most recent re-wear boundary.
func latestPublicHRBucket(buckets map[int64]*int, nowBucket, minStart int64) *int {
	for start := nowBucket - silemaBucketMS; start >= minStart; start -= silemaBucketMS {
		if bpm, ok := buckets[start]; ok {
			return bpm
		}
	}
	return nil
}

// publicHRSlotBucket maps a completed 5-minute HR bucket into an aligned
// half-hour status slot. Current slots only use buckets that completed after
// the slot started; finalized history slots use the newest bucket in them.
func publicHRSlotBucket(buckets map[int64]*int, slotStart, slotEnd, nowBucket, minStart int64) *int {
	end := slotEnd
	if end > nowBucket {
		end = nowBucket
	}
	for start := end - silemaBucketMS; start >= slotStart; start -= silemaBucketMS {
		if start < minStart {
			break
		}
		if bpm, ok := buckets[start]; ok {
			return bpm
		}
	}
	return nil
}

type publicSleepStageSample struct {
	ID        int64
	SourceTS  int64
	ValueText string
}

func (s *Store) queryPublicSleepStageSamples(ctx context.Context, from, to int64) ([]publicSleepStageSample, error) {
	rows, err := s.db.QueryContext(ctx, `
		SELECT id, source_ts, value_text
		FROM samples
		WHERE kind = 'event' AND name = 'health.sleep_stage' AND stale = 0
		  AND source_ts >= ? AND source_ts < ?
		ORDER BY source_ts ASC, id ASC`, from, to)
	if err != nil {
		return nil, fmt.Errorf("query public sleep stage samples: %w", err)
	}
	defer rows.Close()
	out := make([]publicSleepStageSample, 0, 128)
	for rows.Next() {
		var id, sourceTS int64
		var text sql.NullString
		if err := rows.Scan(&id, &sourceTS, &text); err != nil {
			return nil, err
		}
		if text.Valid && text.String != "" {
			out = append(out, publicSleepStageSample{ID: id, SourceTS: sourceTS, ValueText: text.String})
		}
	}
	return out, rows.Err()
}

const (
	publicSleepOnsetDelayMS = int64(35 * 60 * 1000)
	publicWakeDelayMS       = int64(30 * 60 * 1000)
	publicTimestampBucketMS = int64(5 * 60 * 1000)
	publicStageSlotMS       = int64(30 * 1000)
	publicStageMaxGapMS     = int64(65 * 1000)
)

type publicSleepTransition struct {
	At    int64
	State string
}

func sessionSleepTransitions(slots []publicSleepSlot, sessionEnd int64) []publicSleepTransition {
	var transitions []publicSleepTransition
	emitRuns := func(delay int64, isStage func(string) bool, state string) {
		for i := 0; i < len(slots); {
			if !isStage(slots[i].Stage) {
				i++
				continue
			}
			runEnd := i
			for runEnd+1 < len(slots) && isStage(slots[runEnd+1].Stage) {
				gap := slots[runEnd+1].SlotStartTS - slots[runEnd].SlotStartTS
				if gap <= 0 || gap > publicStageMaxGapMS {
					break
				}
				runEnd++
			}
			for j := i; j <= runEnd; j++ {
				span := slots[j].SlotStartTS + publicStageSlotMS - slots[i].SlotStartTS
				if span >= delay {
					at := slots[j].ObservedTS
					if at <= 0 {
						at = slots[j].SlotStartTS + publicStageSlotMS
					}
					transitions = append(transitions, publicSleepTransition{At: at, State: state})
					break
				}
			}
			i = runEnd + 1
		}
	}
	emitRuns(publicSleepOnsetDelayMS, sleepStageIsAsleep, "sleeping")
	emitRuns(publicWakeDelayMS, sleepStageIsAwake, "awake")
	if sessionEnd > 0 {
		transitions = append(transitions, publicSleepTransition{At: sessionEnd + publicWakeDelayMS, State: "awake"})
	}
	sort.SliceStable(transitions, func(i, j int) bool {
		if transitions[i].At != transitions[j].At {
			return transitions[i].At < transitions[j].At
		}
		// If both transitions publish at the same instant, the wake wins.
		return transitions[i].State == "sleeping" && transitions[j].State == "awake"
	})
	return transitions
}

// sleepStateForPublicSlots publishes the same sustained onset/wake rules as the
// top-level sleep latch. A short sleep fragment never marks a public bucket.
func sleepStateForPublicSlots(stageSamples []publicSleepStageSample, windowStart, currentBucket, cutoff int64, latchedSleep string) map[int64]string {
	type bestSlot struct {
		stage      string
		sequence   int64
		observedTS int64
		id         int64
	}
	sessions := make(map[string]map[int64]publicSleepSlot)
	sessionEnds := make(map[string]int64)
	for _, row := range stageSamples {
		id, active, slotStart, stage, observedTS, sequence, ok := decodeSleepStageRecord([]byte(row.ValueText), row.SourceTS, row.ID)
		if !ok || observedTS > cutoff {
			continue
		}
		if id == "" {
			id = "default"
		}
		if active != nil && !*active {
			if observedTS > sessionEnds[id] {
				sessionEnds[id] = observedTS
			}
			continue
		}
		if slotStart <= 0 || !(sleepStageIsAwake(stage) || sleepStageIsAsleep(stage)) {
			continue
		}
		slots := sessions[id]
		if slots == nil {
			slots = make(map[int64]publicSleepSlot)
			sessions[id] = slots
		}
		slot := publicSleepSlot{SlotStartTS: slotStart, Stage: stage, ObservedTS: observedTS, ID: row.ID, Sequence: sequence}
		existing, exists := slots[slotStart]
		if !exists || sequence > existing.Sequence ||
			(sequence == existing.Sequence && (observedTS > existing.ObservedTS ||
				(observedTS == existing.ObservedTS && row.ID > existing.ID))) {
			slots[slotStart] = slot
		}
	}

	out := make(map[int64]string)
	for id, slotMap := range sessions {
		slots := make([]publicSleepSlot, 0, len(slotMap))
		hasSlot := make(map[int64]bool)
		for _, slot := range slotMap {
			slots = append(slots, slot)
			bucket := statusBucketStart(slot.SlotStartTS)
			if bucket >= windowStart && bucket <= currentBucket {
				hasSlot[bucket] = true
			}
		}
		sort.Slice(slots, func(i, j int) bool { return slots[i].SlotStartTS < slots[j].SlotStartTS })
		transitions := sessionSleepTransitions(slots, sessionEnds[id])
		state := "unknown"
		next := 0
		for bucket := windowStart; bucket <= currentBucket; bucket += statusBucketMS {
			evalAt := min(bucket+statusBucketMS-1, cutoff)
			if evalAt < bucket {
				evalAt = cutoff
			}
			awakeTransitionBucket := false
			for next < len(transitions) && transitions[next].At <= evalAt {
				tr := transitions[next]
				state = tr.State
				if tr.State == "awake" && statusBucketStart(tr.At) == bucket {
					awakeTransitionBucket = true
				}
				next++
			}
			switch {
			case state == "awake" && (hasSlot[bucket] || awakeTransitionBucket):
				out[bucket] = "awake"
			case state == "sleeping" && hasSlot[bucket] && out[bucket] != "awake":
				out[bucket] = "sleeping"
			}
		}
	}
	if latchedSleep == "sleeping" {
		if _, ok := out[currentBucket]; !ok {
			out[currentBucket] = "sleeping"
		}
	}
	return out
}

func (s *Store) savePublicStatusRows(ctx context.Context, buckets []statusBucketRow, daily []statusDailyRow) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()

	for _, b := range buckets {
		observed := 0
		if b.Observed {
			observed = 1
		}
		if _, err := tx.ExecContext(ctx, `
			INSERT INTO public_status_buckets (bucket_start, day, status, observed, hr_bpm, sleep_state, generated_at)
			VALUES (?, ?, ?, ?, ?, ?, ?)
			ON CONFLICT(bucket_start) DO UPDATE SET
			  day = excluded.day, status = excluded.status, observed = excluded.observed,
			  hr_bpm = excluded.hr_bpm, sleep_state = excluded.sleep_state, generated_at = excluded.generated_at
			WHERE public_status_buckets.day IS NOT excluded.day
			   OR public_status_buckets.status IS NOT excluded.status
			   OR public_status_buckets.observed IS NOT excluded.observed
			   OR public_status_buckets.hr_bpm IS NOT excluded.hr_bpm
			   OR public_status_buckets.sleep_state IS NOT excluded.sleep_state`,
			b.BucketStart, b.Day, b.Status, observed, b.Bpm, b.SleepState, b.GeneratedAt); err != nil {
			return fmt.Errorf("upsert public status bucket: %w", err)
		}
	}
	for _, d := range daily {
		if _, err := tx.ExecContext(ctx, `
			INSERT INTO public_daily (day, status, uptime_pct, sleep_grade, observed_buckets, expected_buckets, updated_at)
			VALUES (?, ?, ?, ?, ?, ?, ?)
			ON CONFLICT(day) DO UPDATE SET
			  status = excluded.status, uptime_pct = excluded.uptime_pct, sleep_grade = excluded.sleep_grade,
			  observed_buckets = excluded.observed_buckets, expected_buckets = excluded.expected_buckets,
			  updated_at = excluded.updated_at
			WHERE public_daily.status IS NOT excluded.status
			   OR public_daily.uptime_pct IS NOT excluded.uptime_pct
			   OR public_daily.sleep_grade IS NOT excluded.sleep_grade
			   OR public_daily.observed_buckets IS NOT excluded.observed_buckets
			   OR public_daily.expected_buckets IS NOT excluded.expected_buckets`,
			d.Day, d.Status, d.UptimePct, d.SleepGrade, d.ObservedBuckets, d.ExpectedBuckets, d.UpdatedAt); err != nil {
			return fmt.Errorf("upsert public daily row: %w", err)
		}
	}
	if len(buckets) > 0 {
		oldest := buckets[0].BucketStart - 7*statusDayMS
		if _, err := tx.ExecContext(ctx, `DELETE FROM public_status_buckets WHERE bucket_start < ?`, oldest); err != nil {
			return fmt.Errorf("prune public status buckets: %w", err)
		}
	}
	// Keep daily history bounded to the 30-day window plus a small margin.
	if len(daily) > 0 {
		oldestDay := daily[0].Day
		if _, err := tx.ExecContext(ctx, `DELETE FROM public_daily WHERE day < ?`, oldestDay); err != nil {
			return fmt.Errorf("prune public daily rows: %w", err)
		}
	}
	return tx.Commit()
}

// Start replay early enough to keep the identity of episodes overlapping a
// rolling window. Revisit recent wakes so late sleep reports can update them.
func (s *Store) incidentScanAnchors(ctx context.Context, sleepFrom, hrFrom int64) (sleep, hr sql.NullInt64, err error) {
	err = s.db.QueryRowContext(ctx, `
		SELECT MIN(CASE WHEN kind IN ('sleep_enter', 'wake') AND (resolved_at IS NULL OR resolved_at >= ?) THEN started_at END),
		       MIN(CASE WHEN kind = 'high_load' AND (resolved_at IS NULL OR resolved_at >= ?) THEN started_at END)
		FROM public_incidents
		WHERE source = 'auto' AND source_key LIKE 'auto:v2:%'`, sleepFrom, hrFrom).Scan(&sleep, &hr)
	return
}

func (s *Store) upsertAutoIncidents(ctx context.Context, inputs []autoIncidentInput, now int64) error {
	if len(inputs) == 0 {
		return nil
	}
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	for _, in := range inputs {
		status := "open"
		if in.ResolvedAt != nil {
			status = "resolved"
		}
		if in.SleepThrough > 0 {
			if err := reconcileLegacySleepIncidents(ctx, tx, in, now); err != nil {
				return err
			}
		}
		var deletedAt int64
		existing, err := scanPublicIncident(func(fields ...any) error {
			return tx.QueryRowContext(ctx, `SELECT `+incidentColumns+`, deleted_at FROM public_incidents WHERE source_key = ?`,
				in.SourceKey).Scan(append(fields, &deletedAt)...)
		})
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		if deletedAt != 0 {
			// Retain the tombstone and stop extending replay once the episode ends.
			if in.ResolvedAt != nil && existing.ResolvedAt == nil {
				if _, err := tx.ExecContext(ctx, `UPDATE public_incidents SET resolved_at = ?, status = 'resolved' WHERE id = ?`,
					in.ResolvedAt, existing.ID); err != nil {
					return err
				}
			}
			continue
		}
		if err == nil {
			if status == "open" && (existing.Status == "resolved" || len(existing.Timeline) > len(in.Timeline)) {
				continue
			}
			// Keep published copy for completed phases. The wake line can be
			// revised in place when the daily sleep score arrives.
			in.Timeline = slices.Clone(in.Timeline)
			for i, update := range in.Timeline {
				if in.Kind == "wake" && i == len(in.Timeline)-1 {
					break
				}
				for _, old := range existing.Timeline {
					if old.At == update.At {
						in.Timeline[i] = old
						break
					}
				}
			}
			in.Title = existing.Title
		}
		timeline, err := json.Marshal(in.Timeline)
		if err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, `
			INSERT INTO public_incidents
			  (id, component, kind, title, summary, started_at, resolved_at, source, status, source_key, created_at, updated_at, timeline_json)
			VALUES (?, ?, ?, ?, ?, ?, ?, 'auto', ?, ?, ?, ?, ?)
			ON CONFLICT(source_key) DO UPDATE SET
			  component = excluded.component, kind = excluded.kind, title = excluded.title,
			  summary = excluded.summary, started_at = excluded.started_at,
			  resolved_at = excluded.resolved_at, status = excluded.status,
			  updated_at = excluded.updated_at, timeline_json = excluded.timeline_json
			WHERE public_incidents.source = 'auto' AND public_incidents.deleted_at = 0
			  AND (public_incidents.status <> 'resolved' OR excluded.status = 'resolved')
			  AND (public_incidents.title <> excluded.title OR public_incidents.summary <> excluded.summary
			    OR public_incidents.resolved_at IS NOT excluded.resolved_at
			    OR public_incidents.kind <> excluded.kind OR public_incidents.timeline_json <> excluded.timeline_json)`,
			newIncidentID(), in.Component, in.Kind, in.Title, in.timelineSummary(), in.StartedAt, in.ResolvedAt,
			status, in.SourceKey, now, now, string(timeline)); err != nil {
			return fmt.Errorf("upsert auto public incident: %w", err)
		}
	}
	return tx.Commit()
}

const incidentColumns = `id, COALESCE(source_key, ''), component, kind, title, summary, started_at, resolved_at, source, status, created_at, updated_at, timeline_json`

func scanPublicIncident(scan func(...any) error) (incidentRow, error) {
	var row incidentRow
	var resolved sql.NullInt64
	var timeline string
	if err := scan(&row.ID, &row.SourceKey, &row.Component, &row.Kind, &row.Title, &row.Summary,
		&row.StartedAt, &resolved, &row.Source, &row.Status, &row.CreatedAt, &row.UpdatedAt, &timeline); err != nil {
		return row, err
	}
	if resolved.Valid {
		row.ResolvedAt = &resolved.Int64
	}
	if err := json.Unmarshal([]byte(timeline), &row.Timeline); err != nil {
		return row, fmt.Errorf("decode incident %s timeline: %w", row.ID, err)
	}
	return row, nil
}

func (s *Store) queryPublicIncidents(ctx context.Context, from int64, limit int) ([]incidentRow, error) {
	if limit <= 0 {
		limit = 20
	}
	rows, err := s.db.QueryContext(ctx, `
		SELECT `+incidentColumns+`
		FROM public_incidents
		WHERE deleted_at = 0 AND (started_at >= ? OR resolved_at >= ? OR status = 'open')
		ORDER BY started_at DESC, created_at DESC
		LIMIT ?`, from, from, limit)
	if err != nil {
		return nil, fmt.Errorf("query public incidents: %w", err)
	}
	defer rows.Close()
	out := make([]incidentRow, 0, limit)
	for rows.Next() {
		row, err := scanPublicIncident(rows.Scan)
		if err != nil {
			return nil, err
		}
		out = append(out, row)
	}
	return out, rows.Err()
}

func roundPublicTimestamp(ts int64) int64 {
	if ts <= 0 {
		return ts
	}
	return ts - ts%publicTimestampBucketMS
}

// publicIncidentFromPublicRow keeps internal incident timestamps exact while
// exposing only coarse 5-minute timestamps on the public status page.
func publicIncidentFromPublicRow(row incidentRow) PublicIncident {
	rounded := row
	rounded.StartedAt = roundPublicTimestamp(row.StartedAt)
	if row.ResolvedAt != nil {
		ts := roundPublicTimestamp(*row.ResolvedAt)
		rounded.ResolvedAt = &ts
	}
	rounded.Timeline = make([]incidentUpdate, len(row.Timeline))
	for i, update := range row.Timeline {
		update.At = roundPublicTimestamp(update.At)
		rounded.Timeline[i] = update
	}
	return publicIncidentFromRow(rounded)
}

func publicIncidentFromRow(row incidentRow) PublicIncident {
	out := PublicIncident{
		ID:          row.ID,
		Day:         statusDayKey(row.StartedAt),
		Component:   row.Component,
		Kind:        row.Kind,
		Title:       row.Title,
		Summary:     row.Summary,
		StartedAt:   row.StartedAt,
		StartedHour: formatStatusHour(row.StartedAt),
		Ongoing:     row.ResolvedAt == nil,
		Source:      row.Source,
	}
	if row.ResolvedAt != nil {
		resolved := *row.ResolvedAt
		resolvedHour := formatStatusHour(*row.ResolvedAt)
		out.ResolvedAt = &resolved
		out.ResolvedHour = &resolvedHour
	}
	out.Timeline = append(out.Timeline, row.Timeline...)
	return out
}

func publicSlotStatus(observed bool, sleepState string, bpm *int) string {
	switch {
	case sleepState == "sleeping":
		return "maintenance"
	case bpm != nil && *bpm >= 100:
		return "high_load"
	case bpm != nil && *bpm < 60:
		return "idle"
	case observed || bpm != nil:
		return "operational"
	default:
		return "unknown"
	}
}

func (s *Store) getPublicIncident(ctx context.Context, id string) (incidentRow, error) {
	return scanPublicIncident(s.db.QueryRowContext(ctx,
		`SELECT `+incidentColumns+` FROM public_incidents WHERE id = ? AND deleted_at = 0`, id).Scan)
}

func (r *Relay) buildPublicStatusPage(ctx context.Context, legacy SilemaStatus, bucket int64) (PublicStatusPage, error) {
	return r.buildPublicStatusPageWithMode(ctx, legacy, bucket, true)
}

// buildPublicStatusPageWithMode computes the full public snapshot. With
// persist=true it also materializes status rows and automatic incidents; read
// paths use persist=false so a public request cannot advance server state.
func (r *Relay) buildPublicStatusPageWithMode(ctx context.Context, legacy SilemaStatus, bucket int64, persist bool) (PublicStatusPage, error) {
	now := r.now()
	private := legacy.AliveState == "private"
	latchedSleep := legacy.SleepState
	if private {
		if state, err := r.store.GetSilemaState(ctx); err == nil {
			latchedSleep = state.SleepState
		}
	}

	todayStart := statusDayStart(bucket)
	monthStart := todayStart - int64(statusHistoryDay-1)*statusDayMS
	curBucket := statusBucketStart(bucket)
	windowStart := curBucket - int64(statusSlotCount-1)*statusBucketMS

	historyStart := curBucket - 7*statusDayMS
	sleepAnchor, hrAnchor, err := r.store.incidentScanAnchors(ctx, historyStart, windowStart-statusHourMS)
	if err != nil {
		return PublicStatusPage{}, err
	}
	sleepStart := clampIncidentScanStart(sleepAnchor, windowStart, historyStart)
	hrStart := clampIncidentScanStart(hrAnchor, windowStart-statusHourMS, historyStart)

	observedMap, err := r.store.queryObservedStatusBuckets(ctx, monthStart, bucket+1)
	if err != nil {
		return PublicStatusPage{}, err
	}
	hrSamples, err := r.store.queryPublicHRSamples(ctx, hrStart, bucket)
	if err != nil {
		return PublicStatusPage{}, err
	}
	hrBuckets := publicHRBuckets(hrSamples, bucket)
	latest, err := r.store.GetLatest(ctx)
	if err != nil {
		return PublicStatusPage{}, err
	}
	liveWorn, wornChangedAt := publicWornState(latest)
	stageSamples, err := r.store.queryPublicSleepStageSamples(ctx, sleepStart-statusHourMS, bucket+1)
	if err != nil {
		return PublicStatusPage{}, err
	}
	sleepByBucket := sleepStateForPublicSlots(stageSamples, sleepStart, curBucket, bucket, latchedSleep)
	resolution, err := r.store.resolvePublicSleep(ctx, monthStart, bucket)
	if err != nil {
		return PublicStatusPage{}, err
	}
	sleepGrades := resolution.grades
	sleepScores := resolution.scores
	sleepReports := resolution.reports

	slots := make([]PublicSlot, 0, statusSlotCount)
	bucketRows := make([]statusBucketRow, 0, statusSlotCount)
	for i := 0; i < statusSlotCount; i++ {
		start := windowStart + int64(i)*statusBucketMS
		_, observed := observedMap[start]
		phase := publicSlotPhase(start, bucket)

		slotEnd := start + statusBucketMS
		var bpm *int
		if phase == publicSlotCurrent {
			if liveWorn {
				minStart := bucket - silemaHRStaleMS - silemaBucketMS
				if wornChangedAt > minStart {
					minStart = wornChangedAt
				}
				if start > minStart {
					minStart = start
				}
				bpm = publicHRSlotBucket(hrBuckets, start, slotEnd, bucket, minStart)
			}
		} else {
			bpm = publicHRSlotBucket(hrBuckets, start, slotEnd, bucket, start)
		}

		sleepState := sleepByBucket[start]
		if sleepState == "" {
			sleepState = "unknown"
		}
		status := publicSlotStatus(observed, sleepState, bpm)
		slot := PublicSlot{Start: start, Status: status, Bpm: bpm, SleepState: sleepState, Phase: phase}
		slots = append(slots, slot)
		bucketRows = append(bucketRows, statusBucketRow{
			BucketStart: start,
			Day:         statusDayKey(start),
			Status:      status,
			Observed:    observed,
			Bpm:         bpm,
			SleepState:  sleepState,
			GeneratedAt: now,
		})
	}

	// 30 daily bars. Uptime is measured over observed health-monitoring time,
	// so phone-off/unworn gaps are reported as Disconnected incidents instead
	// of being silently counted as a core-vitality failure. Missing whole days
	// stay explicitly unknown (gray) until history accumulates.
	dailyRows := make([]statusDailyRow, 0, statusHistoryDay)
	publicDays := make([]PublicDay, 0, statusHistoryDay)
	totalHealthy, totalSeen, daysObserved := 0, 0, 0
	var uptimePct *float64
	for offset := statusHistoryDay - 1; offset >= 0; offset-- {
		dayStart := todayStart - int64(offset)*statusDayMS
		day := statusDayKey(dayStart)
		expected := 48
		if offset == 0 {
			elapsed := int((curBucket-dayStart)/statusBucketMS) + 1
			if elapsed < 1 {
				elapsed = 1
			}
			if elapsed > 48 {
				elapsed = 48
			}
			expected = elapsed
		}
		observedCount := 0
		for b := dayStart; b < dayStart+statusDayMS; b += statusBucketMS {
			if b > curBucket {
				break
			}
			if _, observed := observedMap[b]; observed {
				observedCount++
			}
		}
		grade := sleepGrades[day]
		if grade == "" {
			grade = "unknown"
		}
		status := "unknown"
		var pctPtr *float64
		if observedCount > 0 {
			// Every received core-vitality bucket is healthy; short sleep is
			// surfaced as a degraded day without pretending the relay was down.
			pct := 100.0
			pctPtr = &pct
			status = "operational"
			if grade == "short" {
				status = "degraded"
			}
			totalHealthy += observedCount
			totalSeen += observedCount
			daysObserved++
		}
		var sleepScore *float64
		if score, ok := sleepScores[day]; ok {
			value := score
			sleepScore = &value
		}
		publicDays = append(publicDays, PublicDay{Day: day, Status: status, UptimePct: pctPtr, SleepGrade: grade, SleepScore: sleepScore})
		dailyRows = append(dailyRows, statusDailyRow{
			Day: day, Status: status, UptimePct: pctPtr, SleepGrade: grade,
			ObservedBuckets: observedCount, ExpectedBuckets: expected, UpdatedAt: now,
		})
	}
	if totalSeen > 0 {
		pct := roundStatusPct(float64(totalHealthy) / float64(totalSeen) * 100)
		uptimePct = &pct
	}

	if persist {
		if err := r.store.savePublicStatusRows(ctx, bucketRows, dailyRows); err != nil {
			return PublicStatusPage{}, err
		}
	}

	var incidentRows []incidentRow
	if autoIncidentsEnabled {
		cutoff, err := r.store.previousIncidentCutoff(ctx)
		if err != nil {
			return PublicStatusPage{}, err
		}
		templates := r.cfg.incidentCopy
		autoIncidents := templates.sleepSessionEvents(stageSamples, sleepReports, bucket, cutoff)
		autoIncidents = append(autoIncidents, templates.cardiacEvents(hrSamples, cutoff)...)
		// A continuing outage can outlive the 30-day status window.
		var previousSignal sql.NullInt64
		if err := r.store.db.QueryRowContext(ctx,
			`SELECT MAX(last_ts) FROM public_observed_buckets WHERE bucket_start < ?`, monthStart).Scan(&previousSignal); err != nil {
			return PublicStatusPage{}, err
		}
		if previousSignal.Valid {
			ts := previousSignal.Int64
			observedMap[statusBucketStart(ts)] = observedStatusBucket{First: ts, Last: ts}
		}
		autoIncidents = append(autoIncidents, templates.signalEvents(observedMap, bucket, cutoff)...)
		if persist {
			if err := r.store.upsertAutoIncidents(ctx, autoIncidents, now); err != nil {
				return PublicStatusPage{}, err
			}
		}
		incidentRows, err = r.store.queryPublicIncidents(ctx, historyStart, 20)
		if err != nil {
			return PublicStatusPage{}, err
		}
		if !persist {
			incidentRows = previewAutoIncidents(incidentRows, autoIncidents, now, historyStart, 20)
		}
	} else {
		rows, err := r.store.queryPublicIncidents(ctx, historyStart, 20)
		if err != nil {
			return PublicStatusPage{}, err
		}
		incidentRows = rows
	}
	incidents := make([]PublicIncident, 0, len(incidentRows))
	for _, row := range incidentRows {
		incidents = append(incidents, publicIncidentFromPublicRow(row))
	}
	if private {
		return privatePublicStatusPage(bucket), nil
	}

	components := publicComponents(legacy, latest)
	overall := publicOverall(legacy.AliveState)
	yesterday := statusDayKey(statusDayStart(bucket) - statusDayMS)
	meta := PublicStatusMeta{
		GeneratedAt:   bucket,
		HRDelayMin:    silemaHRDelayMin,
		HRDelayMax:    silemaHRDelayMax,
		BucketMin:     30,
		SlotSettleMin: int(statusSlotSettleMS / (60 * 1000)),
		Timezone:      statusTimezone,
		Today:         statusDayKey(bucket),
		Yesterday:     yesterday,
		DaysObserved:  daysObserved,
		UptimePct:     uptimePct,
	}
	return PublicStatusPage{
		Private:      false,
		Overall:      overall,
		Meta:         meta,
		Components:   components,
		CoreHistory:  publicDays,
		CardiacSleep: slots,
		Incidents:    incidents,
	}, nil
}

// previewAutoIncidents folds computed automatic incidents into a read-only
// status snapshot so a cold public request does not need to persist rows
// before showing the current episode.
func previewAutoIncidents(rows []incidentRow, inputs []autoIncidentInput, now, from int64, limit int) []incidentRow {
	if limit <= 0 {
		limit = 20
	}
	known := make(map[string]bool, len(rows))
	for _, row := range rows {
		if row.SourceKey != "" {
			known[row.SourceKey] = true
		}
	}
	out := append([]incidentRow(nil), rows...)
	for _, in := range inputs {
		if known[in.SourceKey] {
			continue
		}
		if in.StartedAt < from && (in.ResolvedAt == nil || *in.ResolvedAt < from) {
			continue
		}
		status := "open"
		if in.ResolvedAt != nil {
			status = "resolved"
		}
		var resolved *int64
		if in.ResolvedAt != nil {
			value := *in.ResolvedAt
			resolved = &value
		}
		out = append(out, incidentRow{
			ID: fmt.Sprintf("preview_%x_%d", in.StartedAt, len(out)), SourceKey: in.SourceKey,
			Component: in.Component, Kind: in.Kind, Title: in.Title, Summary: in.timelineSummary(),
			StartedAt: in.StartedAt, ResolvedAt: resolved, Source: "auto", Status: status,
			CreatedAt: now, UpdatedAt: now, Timeline: slices.Clone(in.Timeline),
		})
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].StartedAt != out[j].StartedAt {
			return out[i].StartedAt > out[j].StartedAt
		}
		return out[i].CreatedAt > out[j].CreatedAt
	})
	if len(out) > limit {
		out = out[:limit]
	}
	return out
}

func privatePublicStatusPage(bucket int64) PublicStatusPage {
	components := []PublicComponent{
		{ID: "core_vitality", Label: "Core Vitality", Status: "private"},
		{ID: "consciousness", Label: "Consciousness", Status: "private"},
		{ID: "cardiac_pump", Label: "Cardiac Pump", Status: "private"},
		{ID: "sleep_recovery", Label: "Sleep Recovery", Status: "private"},
		{ID: "kairo_telemetry", Label: "Kairo Telemetry", Status: "private"},
	}
	return PublicStatusPage{
		Private: true,
		Overall: "private",
		Meta: PublicStatusMeta{
			GeneratedAt:   bucket,
			HRDelayMin:    silemaHRDelayMin,
			HRDelayMax:    silemaHRDelayMax,
			BucketMin:     30,
			SlotSettleMin: int(statusSlotSettleMS / (60 * 1000)),
			Timezone:      statusTimezone,
			Today:         statusDayKey(bucket),
			Yesterday:     statusDayKey(statusDayStart(bucket) - statusDayMS),
		},
		Components:   components,
		CoreHistory:  []PublicDay{},
		CardiacSleep: []PublicSlot{},
		Incidents:    []PublicIncident{},
	}
}

func publicOverall(aliveState string) string {
	switch aliveState {
	case "sleeping":
		return "maintenance"
	case "signal_lost":
		return "monitoring"
	case "check_needed":
		return "major_outage"
	case "private":
		return "private"
	default:
		return "operational"
	}
}

func publicSleepComponent(latest *LatestRecord, fallback *string) (string, string) {
	if latest != nil {
		if fv, ok := latest.Metrics["sleep_score"]; ok && !fv.Stale {
			if score, ok := fv.Value.(map[string]any); ok {
				if value, ok := toFloat(score["score"]); ok && value > 0 {
					return fmt.Sprintf("睡眠评分 %.0f 分", value), "operational"
				}
				if status, _ := score["status"].(string); status == "insufficient" {
					return "评分数据不足", "unknown"
				}
			}
		}
	}
	return "", "unknown"
}

func publicComponents(st SilemaStatus, latest *LatestRecord) []PublicComponent {
	core := "operational"
	switch st.AliveState {
	case "signal_lost":
		core = "no_telemetry"
	case "check_needed":
		core = "outage"
	case "private":
		core = "private"
	}

	consciousness := "operational"
	if st.SleepState == "sleeping" || st.AliveState == "sleeping" {
		consciousness = "maintenance"
	} else if st.AliveState == "signal_lost" || st.AliveState == "check_needed" {
		consciousness = "no_telemetry"
	} else if st.SleepState == "unknown" {
		consciousness = "operational"
	}

	cardiac := "offline"
	cardiacDetail := ""
	if st.HRApproxBPM != nil {
		cardiacDetail = fmt.Sprintf("~%d bpm", *st.HRApproxBPM)
		switch {
		case *st.HRApproxBPM < 60:
			cardiac = "idle"
		case *st.HRApproxBPM >= 100:
			cardiac = "high_load"
		default:
			cardiac = "operational"
		}
	}
	if st.AliveState == "private" {
		cardiac = "private"
		cardiacDetail = ""
	}

	sleepDetail, sleep := publicSleepComponent(latest, st.LastSleepText)
	if st.AliveState == "private" {
		sleep = "private"
		sleepDetail = ""
	}

	telemetry := "operational"
	switch st.AliveState {
	case "signal_lost", "check_needed":
		telemetry = "disconnected"
	case "private":
		telemetry = "private"
	}

	return []PublicComponent{
		{ID: "core_vitality", Label: "Core Vitality", Status: core},
		{ID: "consciousness", Label: "Consciousness", Status: consciousness},
		{ID: "cardiac_pump", Label: "Cardiac Pump", Status: cardiac, Detail: cardiacDetail},
		{ID: "sleep_recovery", Label: "Sleep Recovery", Status: sleep, Detail: sleepDetail},
		{ID: "kairo_telemetry", Label: "手表上下行链路", Status: telemetry},
	}
}

func (r *Relay) publicStatusPage(ctx context.Context) (PublicStatusPage, error) {
	bucket := roundToBucket(r.now())
	legacy, err := r.publicStatus(ctx)
	if err != nil {
		return PublicStatusPage{}, err
	}
	return r.buildPublicStatusPage(ctx, legacy, bucket)
}

// ---- Protected manual incident management ----

var allowedIncidentComponents = map[string]bool{
	"core_vitality":   true,
	"consciousness":   true,
	"cardiac_pump":    true,
	"sleep_recovery":  true,
	"kairo_telemetry": true,
}

var allowedIncidentKinds = map[string]bool{
	"maintenance":  true,
	"high_load":    true,
	"degraded":     true,
	"outage":       true,
	"disconnected": true,
	"info":         true,
}

func validateIncidentFields(component, kind, title, summary string) error {
	if !allowedIncidentComponents[component] {
		return fmt.Errorf("invalid component")
	}
	if !allowedIncidentKinds[kind] {
		return fmt.Errorf("invalid kind")
	}
	title = strings.TrimSpace(title)
	summary = strings.TrimSpace(summary)
	if title == "" || len([]rune(title)) > 80 {
		return fmt.Errorf("title must be 1-80 characters")
	}
	if summary == "" || len([]rune(summary)) > 280 {
		return fmt.Errorf("summary must be 1-280 characters")
	}
	if strings.ContainsAny(title, "\r\n") || strings.ContainsAny(summary, "\r\n") {
		return fmt.Errorf("title and summary must be single-line")
	}
	return nil
}

func validateIncidentUpdate(title, text string) error {
	title = strings.TrimSpace(title)
	text = strings.TrimSpace(text)
	if len([]rune(title)) > 80 {
		return fmt.Errorf("update title must be at most 80 characters")
	}
	if text == "" || len([]rune(text)) > 280 {
		return fmt.Errorf("update text must be 1-280 characters")
	}
	if strings.ContainsAny(title, "\r\n") || strings.ContainsAny(text, "\r\n") {
		return fmt.Errorf("update title and text must be single-line")
	}
	return nil
}

func (s *Store) insertManualIncident(ctx context.Context, component, kind, title, summary string, startedAt int64, resolvedAt *int64, now int64) (incidentRow, error) {
	id := newIncidentID()
	status := "open"
	if resolvedAt != nil {
		status = "resolved"
	}
	if _, err := s.db.ExecContext(ctx, `
		INSERT INTO public_incidents
		  (id, component, kind, title, summary, started_at, resolved_at, source, status, source_key, created_at, updated_at)
		VALUES (?, ?, ?, ?, ?, ?, ?, 'manual', ?, NULL, ?, ?)`,
		id, component, kind, strings.TrimSpace(title), strings.TrimSpace(summary), startedAt, nullableTimestamp(resolvedAt), status, now, now); err != nil {
		return incidentRow{}, fmt.Errorf("insert manual incident: %w", err)
	}
	return s.getPublicIncident(ctx, id)
}
