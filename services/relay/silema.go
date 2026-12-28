package main

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"sort"
	"strings"
)

const (
	silemaBucketMS   = int64(5 * 60 * 1000)
	silemaHRStaleMS  = int64(15 * 60 * 1000)
	silemaHRDelayMin = 0
	silemaHRDelayMax = 5
)

// SilemaStatus is the complete public allowlist for the "似了吗" page. Do not
// add precise timestamps, fine-grained sleep stages, or raw device identifiers.
type SilemaStatus struct {
	AliveState     string  `json:"alive_state"`
	AliveText      string  `json:"alive_text"`
	SleepState     string  `json:"sleep_state"`
	HRApproxBPM    *int    `json:"hr_approx_bpm"`
	HRBand         string  `json:"hr_band"`
	HRDelayMin     int     `json:"hr_delay_min"`
	HRDelayMax     int     `json:"hr_delay_max"`
	LastSeenBucket string  `json:"last_seen_bucket"`
	LastSleepText  *string `json:"last_sleep_text"`
	SnapshotAt     int64   `json:"snapshot_at"`
}

type SilemaState struct {
	Private        bool   `json:"private"`
	SleepState     string `json:"sleep_state"`
	SleepUpdatedAt int64  `json:"sleep_updated_at"`
	UpdatedAt      int64  `json:"updated_at"`
}

func (s *Store) GetSilemaState(ctx context.Context) (SilemaState, error) {
	var private int
	var out SilemaState
	err := s.db.QueryRowContext(ctx,
		`SELECT private, sleep_state, sleep_updated_at, updated_at FROM silema_state WHERE id = 1`).
		Scan(&private, &out.SleepState, &out.SleepUpdatedAt, &out.UpdatedAt)
	if err != nil {
		return out, fmt.Errorf("get silema state: %w", err)
	}
	out.Private = private != 0
	return out, nil
}

func (s *Store) SetSilemaPrivate(ctx context.Context, private bool, now int64) (SilemaState, error) {
	flag := 0
	if private {
		flag = 1
	}
	if _, err := s.db.ExecContext(ctx,
		`UPDATE silema_state SET private = ?, updated_at = ? WHERE id = 1`, flag, now); err != nil {
		return SilemaState{}, fmt.Errorf("set silema privacy: %w", err)
	}
	return s.GetSilemaState(ctx)
}

func (s *Store) SetSilemaSleepState(ctx context.Context, state string, now int64) (bool, error) {
	if state != "unknown" && state != "awake" && state != "sleeping" {
		return false, fmt.Errorf("invalid silema sleep state %q", state)
	}
	res, err := s.db.ExecContext(ctx,
		`UPDATE silema_state SET sleep_state = ?, sleep_updated_at = ?, updated_at = ? WHERE id = 1 AND sleep_state <> ?`,
		state, now, now, state)
	if err != nil {
		return false, fmt.Errorf("set silema sleep state: %w", err)
	}
	n, err := res.RowsAffected()
	if err != nil {
		return false, err
	}
	return n > 0, nil
}

type publicSleepStageRow struct {
	ID       int64
	SourceTS int64
	Value    []byte
}

func (s *Store) QueryRecentSleepStageSamples(ctx context.Context, fromTS int64, limit int) ([]publicSleepStageRow, error) {
	if limit <= 0 {
		limit = 3500
	}
	rows, err := s.db.QueryContext(ctx,
		`SELECT id, source_ts, value_text FROM samples
		 WHERE kind = 'event' AND name = 'health.sleep_stage' AND stale = 0 AND source_ts >= ?
		 ORDER BY source_ts DESC, id DESC LIMIT ?`, fromTS, limit)
	if err != nil {
		return nil, fmt.Errorf("query sleep stage samples: %w", err)
	}
	defer rows.Close()
	out := make([]publicSleepStageRow, 0, 256)
	for rows.Next() {
		var row publicSleepStageRow
		var text *string
		if err := rows.Scan(&row.ID, &row.SourceTS, &text); err != nil {
			return nil, err
		}
		if text != nil {
			row.Value = []byte(*text)
			out = append(out, row)
		}
	}
	return out, rows.Err()
}

type publicSleepSlot struct {
	SlotStartTS int64
	Stage       string
	ObservedTS  int64
	ID          int64
	Sequence    int64
}

type publicSleepAnalysis struct {
	LatestSessionID    string
	LatestObservedTS   int64
	LatestStage        string
	Timeline           []publicSleepSlot
	SessionEndTS       int64
	ContiguousAwakeMS  int64
	ContiguousAsleepMS int64
}

func decodeSleepStageRecord(raw []byte, outerSourceTS int64, rowID int64) (sessionID string, active *bool, slotStartTS int64, stage string, observedTS int64, sequence int64, ok bool) {
	dec := json.NewDecoder(strings.NewReader(string(raw)))
	dec.UseNumber()
	var wrapper map[string]any
	if err := dec.Decode(&wrapper); err != nil {
		return "", nil, 0, "", 0, 0, false
	}
	data, _ := wrapper["data"].(map[string]any)
	if data == nil {
		return "", nil, 0, "", 0, 0, false
	}
	sessionID = stringFromAny(data["sessionId"])
	if a, exists := data["active"].(bool); exists {
		active = &a
	}
	if v, exists := toFloat(data["slotStartTs"]); exists {
		slotStartTS = int64(math.Round(v))
	}
	stage, _ = data["stage"].(string)
	stage = strings.ToLower(strings.TrimSpace(stage))
	if v, exists := toFloat(data["observedTs"]); exists {
		observedTS = int64(math.Round(v))
	}
	if observedTS <= 0 {
		observedTS = outerSourceTS
	}
	if v, exists := toFloat(data["sequence"]); exists {
		sequence = int64(math.Round(v))
	}
	return sessionID, active, slotStartTS, stage, observedTS, sequence, true
}

func stringFromAny(v any) string {
	switch x := v.(type) {
	case string:
		return x
	case json.Number:
		return x.String()
	case float64:
		return fmt.Sprintf("%.0f", x)
	case int64:
		return fmt.Sprintf("%d", x)
	default:
		return ""
	}
}

func sleepStageIsAwake(stage string) bool {
	return stage == "awake"
}

func sleepStageIsAsleep(stage string) bool {
	return stage == "light" || stage == "deep" || stage == "rem"
}

func contiguousStageSpan(timeline []publicSleepSlot, predicate func(string) bool) int64 {
	if len(timeline) == 0 || !predicate(timeline[len(timeline)-1].Stage) {
		return 0
	}
	first := timeline[len(timeline)-1].SlotStartTS
	prev := first
	for i := len(timeline) - 2; i >= 0; i-- {
		slot := timeline[i]
		if !predicate(slot.Stage) {
			break
		}
		gap := prev - slot.SlotStartTS
		if gap <= 0 || gap > 65_000 {
			break
		}
		first = slot.SlotStartTS
		prev = slot.SlotStartTS
	}
	return (timeline[len(timeline)-1].SlotStartTS + 30_000) - first
}

func analyzePublicSleep(rows []publicSleepStageRow, bucket int64) publicSleepAnalysis {
	var out publicSleepAnalysis
	type latestSession struct {
		sessionID  string
		observedTS int64
		rowID      int64
	}
	var latest latestSession
	sessionSlots := map[string]map[int64]publicSleepSlot{}
	sessionEnds := map[string]int64{}
	for _, row := range rows {
		sessionID, active, slotStart, stage, observedTS, seq, ok := decodeSleepStageRecord(row.Value, row.SourceTS, row.ID)
		if !ok || observedTS > bucket {
			continue
		}
		if active != nil && !*active {
			if sessionID != "" && observedTS > sessionEnds[sessionID] {
				sessionEnds[sessionID] = observedTS
			}
		}
		if slotStart <= 0 || !(sleepStageIsAwake(stage) || sleepStageIsAsleep(stage)) {
			continue
		}
		if sessionID == "" {
			sessionID = "default"
		}
		slots := sessionSlots[sessionID]
		if slots == nil {
			slots = map[int64]publicSleepSlot{}
			sessionSlots[sessionID] = slots
		}
		slot := publicSleepSlot{SlotStartTS: slotStart, Stage: stage, ObservedTS: observedTS, ID: row.ID, Sequence: seq}
		existing, exists := slots[slotStart]
		if !exists || slot.Sequence > existing.Sequence ||
			(slot.Sequence == existing.Sequence && (slot.ObservedTS > existing.ObservedTS ||
				(slot.ObservedTS == existing.ObservedTS && slot.ID > existing.ID))) {
			slots[slotStart] = slot
		}
		if sessionID != "default" && (latest.sessionID == "" || observedTS > latest.observedTS ||
			(observedTS == latest.observedTS && row.ID > latest.rowID)) {
			latest = latestSession{sessionID: sessionID, observedTS: observedTS, rowID: row.ID}
		}
	}
	if latest.sessionID == "" {
		return out
	}
	slots := sessionSlots[latest.sessionID]
	if len(slots) == 0 {
		return out
	}
	timeline := make([]publicSleepSlot, 0, len(slots))
	for _, slot := range slots {
		timeline = append(timeline, slot)
	}
	sort.Slice(timeline, func(i, j int) bool { return timeline[i].SlotStartTS < timeline[j].SlotStartTS })
	out.LatestSessionID = latest.sessionID
	for _, slot := range timeline {
		if slot.ObservedTS > out.LatestObservedTS {
			out.LatestObservedTS = slot.ObservedTS
		}
	}
	out.Timeline = timeline
	out.LatestStage = timeline[len(timeline)-1].Stage
	out.SessionEndTS = sessionEnds[latest.sessionID]
	out.ContiguousAwakeMS = contiguousStageSpan(timeline, sleepStageIsAwake)
	out.ContiguousAsleepMS = contiguousStageSpan(timeline, sleepStageIsAsleep)
	return out
}

func roundToBucket(ts int64) int64 {
	if ts < 0 {
		return ts
	}
	return ts - ts%silemaBucketMS
}

func latestValidFieldTS(latest *LatestRecord) int64 {
	var last int64
	consider := func(fv FieldValue) {
		if fv.Stale || fv.SourceTS <= 0 {
			return
		}
		if fv.SourceTS > last {
			last = fv.SourceTS
		}
	}
	for _, fv := range latest.State {
		consider(fv)
	}
	for _, fv := range latest.Metrics {
		consider(fv)
	}
	if latest.LastSourceTS > 0 && latest.LastSourceTS > last {
		// last_source_ts may include non-field frames, but still represents a valid device uplink.
		last = latest.LastSourceTS
	}
	return last
}

func publicLastSeenBucket(aliveState string, lastTS, bucket int64) string {
	if aliveState == "sleeping" {
		return "sleeping"
	}
	if lastTS <= 0 {
		return "over_24h"
	}
	age := bucket - lastTS
	switch {
	case age < 15*60*1000:
		return "recent"
	case age < 60*60*1000:
		return "within_1h"
	case age < 24*60*60*1000:
		return "hours_ago"
	default:
		return "over_24h"
	}
}

func publicAliveText(state string) string {
	switch state {
	case "alive":
		return "还活着"
	case "sleeping":
		return "还活着，只是睡着了"
	case "signal_lost":
		return "暂时失联"
	case "check_needed":
		return "需要确认一下"
	case "private":
		return "已隐身"
	default:
		return "暂时失联"
	}
}

func publicHRBand(bpm *int) string {
	if bpm == nil {
		return "unknown"
	}
	switch {
	case *bpm < 65:
		return "rest"
	case *bpm < 90:
		return "normal"
	case *bpm < 120:
		return "active"
	default:
		return "high"
	}
}

func publicStatusFromLatest(latest *LatestRecord, st SilemaState, bucket int64) (SilemaStatus, bool) {
	lastTS := latestValidFieldTS(latest)
	age := bucket - lastTS

	aliveState := "alive"
	if lastTS <= 0 || age >= 24*60*60*1000 {
		aliveState = "check_needed"
	} else if age >= 60*60*1000 {
		aliveState = "signal_lost"
	}

	displaySleepState := "unknown"
	clearSleeping := false
	if aliveState == "signal_lost" || aliveState == "check_needed" {
		clearSleeping = st.SleepState == "sleeping"
	} else if st.SleepState == "sleeping" {
		aliveState = "sleeping"
		displaySleepState = "sleeping"
	} else if st.SleepState == "awake" {
		displaySleepState = "awake"
	}

	return SilemaStatus{
		AliveState:     aliveState,
		AliveText:      publicAliveText(aliveState),
		SleepState:     displaySleepState,
		HRBand:         "unknown",
		HRDelayMin:     silemaHRDelayMin,
		HRDelayMax:     silemaHRDelayMax,
		LastSeenBucket: publicLastSeenBucket(aliveState, lastTS, bucket),
		SnapshotAt:     bucket,
	}, clearSleeping
}

func lastSleepText(latest *LatestRecord, bucket int64) *string {
	// Canonical projection written by refreshLatestSleepTx always reflects the
	// day's main sleep, even when a later nap updated raw sleep metrics.
	if latest != nil {
		if fv, ok := latest.Metrics["sleep_session"]; ok && !fv.Stale {
			if session, ok := fv.Value.(map[string]any); ok {
				var endTS int64
				if summary, ok := session["summary"].(map[string]any); ok {
					endTS = int64FromAny(summary["endUnixMs"])
				}
				if endTS <= 0 {
					if report, ok := session["report"].(map[string]any); ok {
						endTS = int64FromAny(report["sleepEndTs"])
					}
				}
				if endTS > 0 {
					label := "昨晚睡得还行"
					if summary, ok := session["summary"].(map[string]any); ok {
						var durMS int64
						if stats, ok := summary["stats"].(map[string]any); ok {
							durMS = int64FromAny(stats["sleepDurationMs"])
						}
						if durMS <= 0 {
							durMS = int64FromAny(summary["sleepDurationMs"])
						}
						if durMS > 0 {
							hours := float64(durMS) / float64(statusHourMS)
							switch {
							case hours < 6:
								label = "昨晚睡得有点少"
							case hours <= 8:
								label = "昨晚睡得还行"
							default:
								label = "昨晚睡得挺香"
							}
						}
					}
					if report, ok := session["report"].(map[string]any); ok {
						if durSec := int64FromAny(report["sleepDurationSec"]); durSec > 0 {
							hours := float64(durSec) / 3600
							switch {
							case hours < 6:
								label = "昨晚睡得有点少"
							case hours <= 8:
								label = "昨晚睡得还行"
							default:
								label = "昨晚睡得挺香"
							}
						}
					}
					age := bucket - endTS
					if age < 0 || age > 24*60*60*1000 {
						return nil
					}
					return &label
				}
			}
		}
	}
	type sleepCandidate struct {
		endTS int64
		durMS int64
	}
	var candidates []sleepCandidate

	if fv, ok := latest.Metrics["sleep_summary"]; ok && !fv.Stale {
		if value, ok := fv.Value.(map[string]any); ok {
			endTS := int64FromAny(value["endUnixMs"])
			var durMS int64
			if stats, ok := value["stats"].(map[string]any); ok {
				durMS = int64FromAny(stats["sleepDurationMs"])
			}
			if endTS > 0 && durMS > 0 {
				candidates = append(candidates, sleepCandidate{endTS: endTS, durMS: durMS})
			}
		}
	}
	if fv, ok := latest.Metrics["sleep_report"]; ok && !fv.Stale {
		if value, ok := fv.Value.(map[string]any); ok {
			endTS := int64FromAny(value["sleepEndTs"])
			durSec := int64FromAny(value["sleepDurationSec"])
			if endTS > 0 && durSec > 0 {
				candidates = append(candidates, sleepCandidate{endTS: endTS, durMS: durSec * 1000})
			}
		}
	}
	if len(candidates) == 0 {
		return nil
	}
	sort.Slice(candidates, func(i, j int) bool { return candidates[i].endTS > candidates[j].endTS })
	chosen := candidates[0]
	age := bucket - chosen.endTS
	if age > 24*60*60*1000 || age < 0 {
		return nil
	}
	hours := float64(chosen.durMS) / float64(60*60*1000)
	var text string
	switch {
	case hours < 6:
		text = "昨晚睡得有点少"
	case hours <= 8:
		text = "昨晚睡得还行"
	default:
		text = "昨晚睡得挺香"
	}
	return &text
}

func lastMainSleepText(resolution publicSleepResolution, bucket int64) *string {
	var chosen resolvedSleep
	found := false
	for _, night := range resolution.main {
		end := night.summary.EndUnixMs
		if end <= 0 || end > bucket {
			continue
		}
		if !found || end > chosen.summary.EndUnixMs {
			chosen = night
			found = true
		}
	}
	if !found || bucket-chosen.summary.EndUnixMs > 24*60*60*1000 {
		return nil
	}
	return resolution.lastNightText(chosen.day)
}

func int64FromAny(v any) int64 {
	if f, ok := toFloat(v); ok {
		return int64(math.Round(f))
	}
	return 0
}

func privateSilemaStatus(bucket int64) SilemaStatus {
	return SilemaStatus{
		AliveState:     "private",
		AliveText:      publicAliveText("private"),
		SleepState:     "unknown",
		HRApproxBPM:    nil,
		HRBand:         "unknown",
		HRDelayMin:     silemaHRDelayMin,
		HRDelayMax:     silemaHRDelayMax,
		LastSeenBucket: "over_24h",
		LastSleepText:  nil,
		SnapshotAt:     bucket,
	}
}

func (r *Relay) publicStatus(ctx context.Context) (SilemaStatus, error) {
	return r.publicStatusWithMode(ctx, true)
}

// publicStatusWithMode computes the public status. Only persist=true advances
// the sticky sleep latch; read-only callers never modify the database.
func (r *Relay) publicStatusWithMode(ctx context.Context, persist bool) (SilemaStatus, error) {
	bucket := roundToBucket(r.now())
	st, err := r.store.GetSilemaState(ctx)
	if err != nil {
		return SilemaStatus{}, err
	}

	latest, err := r.store.GetLatest(ctx)
	if err != nil {
		return SilemaStatus{}, err
	}

	// Refresh the latched sleep state from recent 30-second stage slots. This
	// happens regardless of privacy so toggling visibility never changes when
	// the underlying sleep state advances.
	rows, err := r.store.QueryRecentSleepStageSamples(ctx, bucket-40*60*60*1000, 3500)
	if err != nil {
		return SilemaStatus{}, err
	}
	analysis := analyzePublicSleep(rows, bucket)
	candidateAwake := false
	candidateSleeping := false
	if analysis.LatestSessionID != "" {
		fresh := analysis.LatestObservedTS <= bucket && bucket-analysis.LatestObservedTS <= 15*60*1000
		if fresh && analysis.LatestStage == "awake" && analysis.ContiguousAwakeMS >= publicWakeDelayMS {
			candidateAwake = true
		}
		if fresh && sleepStageIsAsleep(analysis.LatestStage) && analysis.ContiguousAsleepMS >= publicSleepOnsetDelayMS {
			candidateSleeping = true
		}
		if analysis.SessionEndTS > 0 && analysis.SessionEndTS <= bucket && bucket-analysis.SessionEndTS >= publicWakeDelayMS {
			candidateAwake = true
		}
	}
	// The sleep_state event is emitted when the band's sleep session ends; once
	// it has been stable for 30 minutes it is a valid wake signal.
	if fv, ok := latest.State["sleep_state"]; ok && !fv.Stale && fv.Value == "awake" &&
		fv.SourceTS > 0 && fv.SourceTS <= bucket && bucket-fv.SourceTS >= publicWakeDelayMS {
		if latestSessionObserved := analysis.LatestObservedTS; latestSessionObserved == 0 || fv.SourceTS >= latestSessionObserved {
			candidateAwake = true
		}
	}
	// Sustained walking/active is also a wake signal.
	if fv, ok := latest.State["activity"]; ok && !fv.Stale {
		activity, _ := fv.Value.(string)
		if activity == "walking" || activity == "active" || activity == "running" {
			activeLongEnough := fv.ChangedAt > 0 && fv.SourceTS > 0 && fv.SourceTS <= bucket &&
				bucket-fv.SourceTS <= statusHourMS && bucket-fv.ChangedAt >= publicWakeDelayMS
			if activeLongEnough {
				candidateAwake = true
			}
		}
	}
	nextSleep := st.SleepState
	if candidateAwake {
		nextSleep = "awake"
	} else if candidateSleeping {
		nextSleep = "sleeping"
	}
	if nextSleep != st.SleepState {
		if persist {
			if _, err := r.store.SetSilemaSleepState(ctx, nextSleep, bucket); err != nil {
				return SilemaStatus{}, err
			}
		}
		st.SleepState = nextSleep
		st.SleepUpdatedAt = bucket
	}

	status, clearSleeping := publicStatusFromLatest(latest, st, bucket)
	if clearSleeping {
		if persist {
			if _, err := r.store.SetSilemaSleepState(ctx, "unknown", bucket); err != nil {
				return SilemaStatus{}, err
			}
		}
		st.SleepState = "unknown"
		st.SleepUpdatedAt = bucket
	}

	if st.Private {
		return privateSilemaStatus(bucket), nil
	}

	if (status.AliveState == "alive" || status.AliveState == "sleeping") && status.HRApproxBPM == nil {
		wornOK, wornChangedAt := publicWornState(latest)
		if wornOK {
			samples, err := r.store.queryPublicHRSamples(ctx, bucket-silemaHRStaleMS-silemaBucketMS, bucket)
			if err != nil {
				return SilemaStatus{}, err
			}
			buckets := publicHRBuckets(samples, bucket)
			minStart := bucket - silemaHRStaleMS - silemaBucketMS
			if wornChangedAt > minStart {
				minStart = wornChangedAt
			}
			status.HRApproxBPM = latestPublicHRBucket(buckets, bucket, minStart)
			status.HRBand = publicHRBand(status.HRApproxBPM)
		}
	}

	if status.AliveState != "private" && status.AliveState != "sleeping" {
		resolution, err := r.store.resolvePublicSleep(ctx, bucket-2*statusDayMS, bucket)
		if err != nil {
			return SilemaStatus{}, err
		}
		status.LastSleepText = lastMainSleepText(resolution, bucket)
	}
	return status, nil
}
