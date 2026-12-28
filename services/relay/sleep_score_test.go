package main

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"path/filepath"
	"testing"
)

const (
	testScoreMinuteMS = int64(60 * 1000)
	testScoreStart    = int64(1701016560000)
)

func scoreSummaryData(sessionID string, revision int, start, end, sleepMinutes, awakeMinutes, deepMinutes, remMinutes int64) map[string]any {
	lightMinutes := sleepMinutes - deepMinutes - remMinutes
	totalMinutes := end - start
	_ = totalMinutes
	spanMinutes := awakeMinutes + sleepMinutes
	return map[string]any{
		"sessionId":   sessionID,
		"revision":    revision,
		"startUnixMs": start,
		"endUnixMs":   end,
		"intervals": []map[string]any{
			{"stage": "light", "startUnixMs": start, "endUnixMs": start + lightMinutes*testScoreMinuteMS},
			{"stage": "deep", "startUnixMs": start + lightMinutes*testScoreMinuteMS, "endUnixMs": start + (lightMinutes+deepMinutes)*testScoreMinuteMS},
			{"stage": "rem", "startUnixMs": start + (lightMinutes+deepMinutes)*testScoreMinuteMS, "endUnixMs": start + sleepMinutes*testScoreMinuteMS},
		},
		"stats": map[string]any{
			"totalSpanMs":      spanMinutes * testScoreMinuteMS,
			"sleepDurationMs":  sleepMinutes * testScoreMinuteMS,
			"awakeDurationMs":  awakeMinutes * testScoreMinuteMS,
			"stageDurationsMs": []int64{awakeMinutes * testScoreMinuteMS, lightMinutes * testScoreMinuteMS, deepMinutes * testScoreMinuteMS, remMinutes * testScoreMinuteMS},
		},
	}
}

func scoreCaptureRecord(captureID, frameSeq uint32, kind string, sourceTS int64, data map[string]any) map[string]any {
	return map[string]any{
		"captureId": captureID, "frameSeq": frameSeq, "recordIndex": 0,
		"kind": kind, "sourceTs": sourceTS, "data": data,
	}
}

func sendScoreCapture(t *testing.T, store *Store, seq int64, now int64, records ...map[string]any) *ApplyOutcome {
	t.Helper()
	raw, err := json.Marshal(map[string]any{"records": records})
	if err != nil {
		t.Fatal(err)
	}
	return applyTest(t, store, &UplinkMessage{
		Type: "event", SessionID: "score-phone", Seq: seq, SourceTS: now,
		Source: "android", Name: "health.capture", Data: raw,
	}, now)
}

func scoreBreakdown(t *testing.T, value any) (map[string]float64, map[string]float64) {
	t.Helper()
	score, ok := value.(map[string]any)
	if !ok {
		t.Fatalf("sleep_score is not an object: %#v", value)
	}
	scores := map[string]float64{}
	weights := map[string]float64{}
	list, _ := score["breakdown"].([]any)
	if list == nil {
		if maps, ok := score["breakdown"].([]map[string]any); ok {
			for _, item := range maps {
				key, _ := item["key"].(string)
				scores[key], _ = toFloat(item["score"])
				weights[key], _ = toFloat(item["weight"])
			}
		}
		return scores, weights
	}
	for _, entry := range list {
		item, _ := entry.(map[string]any)
		key, _ := item["key"].(string)
		scores[key], _ = toFloat(item["score"])
		weights[key], _ = toFloat(item["weight"])
	}
	return scores, weights
}

func TestSleepScoreFullNightFromRealMetricsShape(t *testing.T) {
	store := openTestStore(t)
	currentStart := testScoreStart
	currentEnd := currentStart + 500*testScoreMinuteMS
	records := make([]map[string]any, 0, 16)
	// 14 prior main sleeps establish both duration and rhythm references.
	for i := 0; i < 14; i++ {
		priorStart := currentStart - int64(i+1)*24*60*testScoreMinuteMS
		priorEnd := priorStart + 480*testScoreMinuteMS
		records = append(records, scoreCaptureRecord(uint32(100+i), uint32(i+1), "sleep_summary", priorEnd,
			scoreSummaryData(fmt.Sprintf("prior-%d", i), 1, priorStart, priorEnd, 480, 0, 48, 120)))
	}
	records = append(records,
		scoreCaptureRecord(1, 10, "sleep_summary", currentEnd, scoreSummaryData("night-current", 1, currentStart, currentEnd, 488, 12, 70, 100)),
		scoreCaptureRecord(1, 11, "sleep_report", currentEnd, map[string]any{
			"sleepStartTs": currentStart, "sleepEndTs": currentEnd,
			"efficiencyPct": 94, "sleepLatencyMinutes": 12,
			"lightMinutes": 318, "deepMinutes": 70, "remMinutes": 100,
		}),
		scoreCaptureRecord(1, 12, "hrv_night", currentEnd-7*testScoreMinuteMS, map[string]any{"status": 30, "averageMs": 52, "medianMs": 58}),
		scoreCaptureRecord(1, 13, "hrv_baseline", currentEnd-7*testScoreMinuteMS, map[string]any{"status": 50, "lowerMs": 40, "upperMs": 80}),
	)
	out := sendScoreCapture(t, store, 1, currentEnd+1000, records...)
	fieldValue, ok := out.Latest.Metrics["sleep_score"]
	if !ok {
		t.Fatal("sleep_score missing from latest metrics")
	}
	if fieldValue.Source != "relay" {
		t.Fatalf("sleep_score source = %q", fieldValue.Source)
	}
	score := fieldValue.Value.(map[string]any)
	if score["algorithm"] != "kairo_sleep_v1" || score["status"] != "ok" || score["confidence"] != "full" || score["excluded"] != false {
		t.Fatalf("unexpected score status: %+v", score)
	}
	if math.Abs(fieldValueFloat(t, score["score"])-96.4) > 0.0001 {
		t.Fatalf("score = %v, want 96.4 (%+v)", score["score"], score)
	}
	if math.Abs(fieldValueFloat(t, score["effectiveWeightPct"])-100) > 0.0001 {
		t.Fatalf("effective weight = %v", score["effectiveWeightPct"])
	}
	scores, weights := scoreBreakdown(t, fieldValue.Value)
	if math.Abs(scores["duration"]-100) > 0.01 || math.Abs(scores["continuity"]-100) > 0.01 ||
		math.Abs(scores["structure"]-97.8) > 0.05 || math.Abs(scores["hrv"]-79) > 0.05 || math.Abs(scores["rhythm"]-100) > 0.01 {
		t.Fatalf("unexpected breakdown scores: %+v", scores)
	}
	if weights["duration"] != 30 || weights["continuity"] != 25 || weights["structure"] != 20 || weights["hrv"] != 15 || weights["rhythm"] != 10 {
		t.Fatalf("unexpected weights: %+v", weights)
	}
	if got := healthFloat(t, score["deepPct"]); math.Abs(got-14.3) > 0.05 {
		t.Fatalf("deepPct = %v", got)
	}
	if got := healthFloat(t, score["remPct"]); math.Abs(got-20.5) > 0.05 {
		t.Fatalf("remPct = %v", got)
	}
	if got := healthFloat(t, score["rhythmDeviationMinutes"]); math.Abs(got-10) > 0.01 {
		t.Fatalf("rhythm deviation = %v, want 10", got)
	}
	if score["sessionId"] != "night-current" || fieldValueFloat(t, score["revision"]) != 1 {
		t.Fatalf("score identity mismatch: %+v", score)
	}
}

func fieldValueFloat(t *testing.T, value any) float64 {
	t.Helper()
	f, ok := toFloat(value)
	if !ok {
		t.Fatalf("not a number: %#v", value)
	}
	return f
}

func healthFloat(t *testing.T, value any) float64 {
	t.Helper()
	return fieldValueFloat(t, value)
}

func TestSleepScorePartialThenRecomputesWhenHRVArrives(t *testing.T) {
	store := openTestStore(t)
	start := testScoreStart
	end := start + 500*testScoreMinuteMS
	now := end + 1000
	first := sendScoreCapture(t, store, 1, now,
		scoreCaptureRecord(1, 1, "sleep_summary", end, scoreSummaryData("partial-night", 1, start, end, 488, 12, 70, 100)),
		scoreCaptureRecord(1, 2, "sleep_report", end, map[string]any{
			"sleepStartTs": start, "sleepEndTs": end, "efficiencyPct": 94, "sleepLatencyMinutes": 12,
			"lightMinutes": 318, "deepMinutes": 70, "remMinutes": 100,
		}),
	)
	firstField := first.Latest.Metrics["sleep_score"]
	firstScore := firstField.Value.(map[string]any)
	if firstScore["status"] != "partial" || math.Abs(fieldValueFloat(t, firstScore["effectiveWeightPct"])-75) > 0.01 {
		t.Fatalf("unexpected partial score: %+v", firstScore)
	}
	if math.Abs(fieldValueFloat(t, firstScore["score"])-99.4) > 0.05 {
		t.Fatalf("partial score = %v", firstScore["score"])
	}
	if _, ok := firstScore["hrvMs"]; ok {
		t.Fatal("HRV should be absent before it arrives")
	}
	firstVersion := first.Latest.Version

	second := sendScoreCapture(t, store, 2, now+1000,
		scoreCaptureRecord(2, 1, "hrv_night", end-7*testScoreMinuteMS, map[string]any{"status": 30, "averageMs": 52}),
		scoreCaptureRecord(2, 2, "hrv_baseline", end-7*testScoreMinuteMS, map[string]any{"status": 50, "lowerMs": 40, "upperMs": 80}),
	)
	secondScore := second.Latest.Metrics["sleep_score"].Value.(map[string]any)
	if secondScore["status"] != "partial" || math.Abs(fieldValueFloat(t, secondScore["effectiveWeightPct"])-90) > 0.01 {
		t.Fatalf("HRV did not recompute score: %+v", secondScore)
	}
	if math.Abs(fieldValueFloat(t, secondScore["score"])-96) > 0.05 || fieldValueFloat(t, secondScore["hrvMs"]) != 52 {
		t.Fatalf("unexpected recomputed score: %+v", secondScore)
	}
	if second.Latest.Version <= firstVersion {
		t.Fatalf("version did not advance after score refresh: %d -> %d", firstVersion, second.Latest.Version)
	}
}

func TestSleepScoreNapAndReplayDeduplication(t *testing.T) {
	store := openTestStore(t)
	start := testScoreStart
	end := start + 500*testScoreMinuteMS
	now := end + 1000
	out := sendScoreCapture(t, store, 1, now,
		scoreCaptureRecord(1, 1, "sleep_summary", end, scoreSummaryData("real-night", 1, start, end, 488, 12, 70, 100)),
		scoreCaptureRecord(1, 2, "sleep_report", end, map[string]any{"sleepStartTs": start, "sleepEndTs": end, "efficiencyPct": 94, "sleepLatencyMinutes": 12}),
	)
	version := out.Latest.Version
	firstScore := out.Latest.Metrics["sleep_score"].Value

	// A startup replay of the same committed summary uses a new capture ID but
	// business identity (sessionId, revision) is unchanged: no broadcast, no
	// duplicate score history, no version bump.
	replay := sendScoreCapture(t, store, 2, now+1000,
		scoreCaptureRecord(9, 99, "sleep_summary", end, scoreSummaryData("real-night", 1, start, end, 488, 12, 70, 100)),
	)
	if replay.Event != nil || replay.Changed || replay.Latest.Version != version {
		t.Fatalf("replayed summary changed state: event=%v changed=%v version=%d->%d", replay.Event, replay.Changed, version, replay.Latest.Version)
	}
	if !valuesEqual(replay.Latest.Metrics["sleep_score"].Value, firstScore) {
		t.Fatal("replayed summary changed sleep_score")
	}

	// A later short daytime session is tagged as a nap and is not scored.
	napStart := end + 48*60*testScoreMinuteMS
	napEnd := napStart + 90*testScoreMinuteMS
	nap := sendScoreCapture(t, store, 3, napEnd+1000,
		scoreCaptureRecord(10, 1, "sleep_summary", napEnd, scoreSummaryData("nap-session", 1, napStart, napEnd, 90, 0, 10, 20)),
	)
	// The later nap must not overwrite the day's main sleep score.
	mainScore := nap.Latest.Metrics["sleep_score"].Value.(map[string]any)
	if mainScore["sessionId"] != "real-night" || mainScore["status"] == "nap" {
		t.Fatalf("nap overwrote main sleep score: %+v", mainScore)
	}
	projection := nap.Latest.Metrics["sleep_session"].Value.(map[string]any)
	if projection["latestIsNap"] != true || projection["day"] == "" {
		t.Fatalf("nap projection not recorded: %+v", projection)
	}
	summary := projection["summary"].(map[string]any)
	if summary["sessionId"] != "real-night" {
		t.Fatalf("daily main sleep projection changed to nap: %+v", projection)
	}
}

func TestSleepScoreBlendedHRVBelowAndAboveBaseline(t *testing.T) {
	store := openTestStore(t)
	start := testScoreStart
	end := start + 500*testScoreMinuteMS
	now := end + 1000
	send := func(seq int64, average float64) map[string]any {
		out := sendScoreCapture(t, store, seq, now+seq*1000,
			scoreCaptureRecord(uint32(seq), 1, "sleep_summary", end, scoreSummaryData(fmt.Sprintf("hrv-%d", seq), 1, start, end, 488, 12, 70, 100)),
			scoreCaptureRecord(uint32(seq), 2, "sleep_report", end, map[string]any{"sleepStartTs": start, "sleepEndTs": end, "efficiencyPct": 90, "sleepLatencyMinutes": 30}),
			scoreCaptureRecord(uint32(seq), 3, "hrv_night", end-7*testScoreMinuteMS, map[string]any{"status": 30, "averageMs": average}),
			scoreCaptureRecord(uint32(seq), 4, "hrv_baseline", end-7*testScoreMinuteMS, map[string]any{"status": 50, "lowerMs": 40, "upperMs": 80}),
		)
		return out.Latest.Metrics["sleep_score"].Value.(map[string]any)
	}
	below := send(1, 20)
	scoresBelow, _ := scoreBreakdown(t, below)
	if math.Abs(scoresBelow["hrv"]-35) > 0.05 { // 70 * 20 / 40
		t.Fatalf("below-baseline HRV score = %v", scoresBelow["hrv"])
	}
	above := send(2, 120)
	scoresAbove, _ := scoreBreakdown(t, above)
	if math.Abs(scoresAbove["hrv"]-100) > 0.01 {
		t.Fatalf("above-baseline HRV score = %v", scoresAbove["hrv"])
	}
}

func TestSleepScoreBackfillsExistingLatestOnOpen(t *testing.T) {
	path := filepath.Join(t.TempDir(), "score-backfill.db")
	store, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	start := testScoreStart
	end := start + 500*testScoreMinuteMS
	now := end + 1000
	sendScoreCapture(t, store, 1, now,
		scoreCaptureRecord(1, 1, "sleep_summary", end, scoreSummaryData("backfill-night", 1, start, end, 488, 12, 70, 100)),
		scoreCaptureRecord(1, 2, "sleep_report", end, map[string]any{"sleepStartTs": start, "sleepEndTs": end, "efficiencyPct": 94, "sleepLatencyMinutes": 12}),
		scoreCaptureRecord(1, 3, "hrv_night", end-7*testScoreMinuteMS, map[string]any{"status": 30, "averageMs": 52}),
		scoreCaptureRecord(1, 4, "hrv_baseline", end-7*testScoreMinuteMS, map[string]any{"status": 50, "lowerMs": 40, "upperMs": 80}),
	)
	// Simulate a pre-score database by removing only the derived metric.
	var stateJSON, metricsJSON string
	if err := store.db.QueryRow(`SELECT state_json, metrics_json FROM device_latest WHERE id = 1`).Scan(&stateJSON, &metricsJSON); err != nil {
		t.Fatal(err)
	}
	var metrics map[string]any
	if err := json.Unmarshal([]byte(metricsJSON), &metrics); err != nil {
		t.Fatal(err)
	}
	delete(metrics, "sleep_score")
	raw, _ := json.Marshal(metrics)
	if _, err := store.db.Exec(`UPDATE device_latest SET metrics_json = ? WHERE id = 1`, string(raw)); err != nil {
		t.Fatal(err)
	}
	if err := store.Close(); err != nil {
		t.Fatal(err)
	}

	reopened, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	defer reopened.Close()
	latest, err := reopened.GetLatest(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	scoreField, ok := latest.Metrics["sleep_score"]
	if !ok {
		t.Fatal("sleep_score was not backfilled on OpenStore")
	}
	if scoreField.Source != "relay" {
		t.Fatalf("backfilled source = %q", scoreField.Source)
	}
	score := scoreField.Value.(map[string]any)
	if score["status"] != "partial" || fieldValueFloat(t, score["score"]) <= 0 {
		t.Fatalf("unexpected backfilled score: %+v", score)
	}
}

func TestCanonicalSleepKeepsMainOverLaterNapAndPairsReportJitter(t *testing.T) {
	store := openTestStore(t)
	mainStart := testScoreStart
	mainEnd := mainStart + 500*testScoreMinuteMS
	sendScoreCapture(t, store, 1, mainEnd+1000,
		scoreCaptureRecord(1, 1, "sleep_summary", mainEnd, scoreSummaryData("main-night", 1, mainStart, mainEnd, 488, 12, 70, 100)),
		scoreCaptureRecord(1, 2, "sleep_report", mainEnd-30_000, map[string]any{
			"sleepStartTs": mainStart + 30_000, "sleepEndTs": mainEnd - 30_000,
			"efficiencyPct": 94, "sleepLatencyMinutes": 12,
		}),
	)
	napStart := mainEnd + 120*testScoreMinuteMS
	napEnd := napStart + 45*testScoreMinuteMS
	out := sendScoreCapture(t, store, 2, napEnd+1000,
		scoreCaptureRecord(2, 1, "sleep_summary", napEnd, scoreSummaryData("afternoon-nap", 1, napStart, napEnd, 45, 0, 5, 10)),
		scoreCaptureRecord(2, 2, "sleep_report", napEnd-30_000, map[string]any{
			"sleepStartTs": napStart + 30_000, "sleepEndTs": napEnd - 30_000,
			"efficiencyPct": 86, "sleepLatencyMinutes": 4,
			"lightMinutes": 30, "deepMinutes": 5, "remMinutes": 10,
		}),
	)
	score := out.Latest.Metrics["sleep_score"].Value.(map[string]any)
	if score["sessionId"] != "main-night" || score["status"] == "nap" {
		t.Fatalf("later nap replaced main score: %+v", score)
	}
	projection := out.Latest.Metrics["sleep_session"].Value.(map[string]any)
	if projection["latestIsNap"] != true {
		t.Fatalf("later nap not marked as latest nap: %+v", projection)
	}
	summary := projection["summary"].(map[string]any)
	report := projection["report"].(map[string]any)
	if summary["sessionId"] != "main-night" || report["efficiencyPct"] != float64(94) {
		t.Fatalf("canonical main session/report pairing lost: %+v", projection)
	}
	napProjection, ok := projection["latestNap"].(map[string]any)
	if !ok {
		t.Fatalf("latest nap projection missing: %+v", projection)
	}
	napSummary := napProjection["summary"].(map[string]any)
	napReport := napProjection["report"].(map[string]any)
	if napSummary["sessionId"] != "afternoon-nap" || napReport["efficiencyPct"] != float64(86) ||
		napProjection["day"] != statusDayKey(napEnd) {
		t.Fatalf("canonical nap session/report pairing lost: %+v", napProjection)
	}

	revised := sendScoreCapture(t, store, 3, napEnd+2000,
		scoreCaptureRecord(3, 1, "sleep_summary", napEnd, scoreSummaryData("afternoon-nap", 2, napStart, napEnd, 50, 0, 6, 12)),
	)
	revisedScore := revised.Latest.Metrics["sleep_score"].Value.(map[string]any)
	if revisedScore["sessionId"] != "main-night" || revisedScore["status"] == "nap" {
		t.Fatalf("nap revision replaced main score: %+v", revisedScore)
	}
	revisedProjection := revised.Latest.Metrics["sleep_session"].Value.(map[string]any)
	revisedNap := revisedProjection["latestNap"].(map[string]any)
	revisedNapSummary := revisedNap["summary"].(map[string]any)
	revisedNapReport := revisedNap["report"].(map[string]any)
	if fieldValueFloat(t, revisedNapSummary["revision"]) != 2 || revisedNapReport["efficiencyPct"] != float64(86) {
		t.Fatalf("nap revision did not update latest nap projection: %+v", revisedNap)
	}

	now := napEnd + 1000
	relay := NewRelay(Config{Addr: ":0", Token: testToken, DBPath: "unused"}, store)
	relay.now = func() int64 { return now }
	status, err := relay.publicStatus(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if status.LastSleepText == nil || *status.LastSleepText != "昨晚睡得挺香" {
		t.Fatalf("nap changed public last sleep text: %v", status.LastSleepText)
	}
}
