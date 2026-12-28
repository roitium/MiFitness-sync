package main

import (
	"context"
	"encoding/json"
	"testing"
)

func TestCaptureHealthPersistsHistoryAndLatestAcrossResend(t *testing.T) {
	store := openTestStore(t)
	const start = int64(1701016560000)
	const end = int64(1701046080000)
	const now = end + 60000
	records := []map[string]any{
		{"captureId": 7, "frameSeq": 1, "recordIndex": 0, "kind": "sleep_state", "sourceTs": start, "data": map[string]any{"event": 3, "state": "asleep"}},
		{"captureId": 7, "frameSeq": 2, "recordIndex": 0, "kind": "sleep_stage", "sourceTs": start + 1000, "data": map[string]any{"sessionId": "1000000000000000001", "active": true, "slotStartTs": start, "stage": "awake"}},
		{"captureId": 7, "frameSeq": 3, "recordIndex": 0, "kind": "sleep_stage", "sourceTs": start + 31000, "data": map[string]any{"sessionId": "1000000000000000001", "active": true, "slotStartTs": start + 30000, "stage": "deep"}},
		{"captureId": 7, "frameSeq": 4, "recordIndex": 0, "kind": "sleep_stage", "sourceTs": start + 32000, "data": map[string]any{"sessionId": "1000000000000000001", "active": true, "slotStartTs": start, "stage": "light"}},
		{"captureId": 7, "frameSeq": 5, "recordIndex": 0, "kind": "hrv_cycle", "sourceTs": end - 420000, "data": map[string]any{"status": 10, "rmssdMs": 50}},
		{"captureId": 7, "frameSeq": 6, "recordIndex": 0, "kind": "sleep_report", "sourceTs": end, "data": map[string]any{"sleepStartTs": start, "sleepEndTs": end, "efficiencyPct": 94, "lightMinutes": 310, "deepMinutes": 70, "remMinutes": 100}},
		{"captureId": 7, "frameSeq": 6, "recordIndex": 1, "kind": "sleep_state", "sourceTs": end + 1000, "data": map[string]any{"event": 4, "state": "awake"}},
		{"captureId": 7, "frameSeq": 7, "recordIndex": 0, "kind": "hrv_night", "sourceTs": end - 420000, "data": map[string]any{"status": 30, "averageMs": 52, "stdSlotMs": nil}},
		{"captureId": 7, "frameSeq": 7, "recordIndex": 0, "kind": "hrv_baseline", "sourceTs": end - 420000, "data": map[string]any{"status": 50, "lowerMs": 40, "upperMs": 80}},
		{"captureId": 7, "frameSeq": 8, "recordIndex": 2, "kind": "sleep_summary", "sourceTs": end, "data": map[string]any{"sessionId": "1000000000000000002", "revision": 1, "startUnixMs": start, "endUnixMs": end, "intervals": []map[string]any{{"stage": "light", "startUnixMs": start, "endUnixMs": end}}}},
	}
	raw, err := json.Marshal(map[string]any{"records": records})
	if err != nil {
		t.Fatal(err)
	}
	msg := &UplinkMessage{Type: "event", SessionID: "test", Seq: 1, SourceTS: now, Source: "android", Name: "health.capture", Data: raw}
	out := applyTest(t, store, msg, now)
	if out.Latest.State["sleep_state"].Value != "awake" || out.Latest.Metrics["hrv_ms"].Value != float64(50) {
		t.Fatalf("unexpected latest state: %+v", out.Latest)
	}
	stage := out.Latest.State["sleep_stage"].Value.(map[string]any)
	if stage["stage"] != "deep" {
		t.Fatalf("revision replaced newer stage: %+v", stage)
	}
	if out.Latest.Metrics["hrv_night"].Value.(map[string]any)["averageMs"] != float64(52) {
		t.Fatal("missing night HRV")
	}
	if out.Latest.Metrics["sleep_summary"].Value.(map[string]any)["sessionId"] != "1000000000000000002" {
		t.Fatal("summary session ID lost precision")
	}
	if out.Latest.Metrics["sleep_report"].Value.(map[string]any)["efficiencyPct"] != float64(94) {
		t.Fatal("missing report")
	}
	for _, group := range []map[string]FieldValue{out.Latest.State, out.Latest.Metrics} {
		for name, fv := range group {
			if name == "sleep_score" || name == "sleep_session" {
				if fv.Source != "relay" {
					t.Fatalf("%s source = %q", name, fv.Source)
				}
				continue
			}
			if fv.Source != "android" {
				t.Fatalf("%s source = %q", name, fv.Source)
			}
		}
	}
	// Queued legacy telemetry must not duplicate or override the original observations.
	telemetry := &UplinkMessage{Type: "update", SessionID: "test", Seq: 2, SourceTS: now + 1, Source: "android",
		State:   map[string]FieldValue{"sleep_state": field("asleep", now+1), "battery_pct": field(float64(39), now+1)},
		Metrics: map[string]FieldValue{"hrv_ms": field(99, now+1)}}
	updated := applyTest(t, store, telemetry, now+1)
	battery, batteryOK := toFloat(updated.Latest.State["battery_pct"].Value)
	hrv, hrvOK := toFloat(updated.Latest.Metrics["hrv_ms"].Value)
	if updated.Latest.State["sleep_state"].Value != "awake" || !hrvOK || hrv != 50 || !batteryOK || battery != 39 {
		t.Fatalf("unexpected latest after legacy telemetry: %+v", updated.Latest)
	}
	for _, name := range []string{"sleep_state", "hrv_ms"} {
		var count int
		if err := store.db.QueryRow(`SELECT COUNT(*) FROM samples WHERE name=? AND session_id='test'`, name).Scan(&count); err != nil || count != 0 {
			t.Fatalf("duplicate telemetry history for %s: %d, %v", name, count, err)
		}
	}
	msg.SessionID, msg.Seq = "new-connection", 2
	applyTest(t, store, msg, now+1000)
	var total int
	if err := store.db.QueryRow(`SELECT COUNT(*) FROM samples WHERE kind='event' AND name LIKE 'health.%'`).Scan(&total); err != nil || total != len(records) {
		t.Fatalf("health history count=%d want=%d err=%v", total, len(records), err)
	}
	page, err := store.QueryHistory(context.Background(), HistoryFilter{Kind: "event", Name: "health.sleep_stage", Limit: 10})
	if err != nil || len(page.Items) != 3 {
		t.Fatalf("stage history: %+v %v", page, err)
	}
	for _, item := range page.Items {
		if item.Source != "android" {
			t.Fatalf("history source = %q", item.Source)
		}
	}
}

func TestSleepSummaryDeduplicatesBySessionAndRevision(t *testing.T) {
	store := openTestStore(t)
	const start = int64(1701016560000)
	const end = int64(1701046080000)
	const now = end + 120000
	summary := func(sessionID string, revision int, stage string) map[string]any {
		return map[string]any{"sessionId": sessionID, "revision": revision, "startUnixMs": start, "endUnixMs": end,
			"intervals": []map[string]any{{"stage": stage, "startUnixMs": start, "endUnixMs": end}}}
	}
	record := func(captureID, frameSeq uint32, kind string, sourceTS int64, data map[string]any) map[string]any {
		return map[string]any{"captureId": captureID, "frameSeq": frameSeq, "recordIndex": 0,
			"kind": kind, "sourceTs": sourceTS, "data": data}
	}
	send := func(seq int64, records ...map[string]any) *ApplyOutcome {
		raw, err := json.Marshal(map[string]any{"records": records})
		if err != nil {
			t.Fatal(err)
		}
		return applyTest(t, store, &UplinkMessage{Type: "event", SessionID: "phone", Seq: seq, SourceTS: now + seq,
			Source: "android", Name: "health.capture", Data: raw}, now+seq)
	}
	eventRecords := func(out *ApplyOutcome) []map[string]any {
		if out.Event == nil || len(out.EventData) == 0 {
			t.Fatalf("expected health event, got %+v", out.Event)
		}
		var batch struct {
			Records []map[string]any `json:"records"`
		}
		if err := json.Unmarshal(out.EventData, &batch); err != nil {
			t.Fatal(err)
		}
		return batch.Records
	}
	countSummaries := func() int {
		var count int
		if err := store.db.QueryRow(`SELECT COUNT(*) FROM samples WHERE kind='event' AND name='health.sleep_summary'`).Scan(&count); err != nil {
			t.Fatal(err)
		}
		return count
	}

	first := send(1,
		record(1, 1, "sleep_summary", end, summary("1000000000000000002", 1, "light")),
		record(1, 2, "hrv_cycle", end-60000, map[string]any{"status": 10, "rmssdMs": 50}),
	)
	if got := eventRecords(first); len(got) != 2 {
		t.Fatalf("first broadcast records = %d", len(got))
	}
	version := first.Latest.Version
	if countSummaries() != 1 {
		t.Fatalf("summary count after first capture = %d", countSummaries())
	}

	// Replaying the same committed summary from a new capture (new capture ID
	// and frame sequence, as after a band capture restart) must be ignored.
	replay := send(2, record(2, 10, "sleep_summary", end, summary("1000000000000000002", 1, "light")))
	if replay.Event != nil || replay.Changed || replay.VersionBumped || replay.Latest.Version != version {
		t.Fatalf("unexpected replay outcome: event=%v changed=%v version=%d -> %d", replay.Event, replay.Changed, version, replay.Latest.Version)
	}
	if countSummaries() != 1 {
		t.Fatalf("summary count after replay = %d", countSummaries())
	}

	// A mixed batch broadcasts only records that were actually inserted.
	mixed := send(3,
		record(3, 20, "sleep_summary", end, summary("1000000000000000002", 1, "light")),
		record(3, 21, "hrv_cycle", end-30000, map[string]any{"status": 10, "rmssdMs": 52}),
	)
	got := eventRecords(mixed)
	if len(got) != 1 || got[0]["kind"] != "hrv_cycle" {
		t.Fatalf("mixed broadcast records = %+v", got)
	}
	if countSummaries() != 1 {
		t.Fatalf("summary count after mixed replay = %d", countSummaries())
	}

	// A newer revision or a different session is a distinct final summary.
	newRevision := send(4, record(4, 30, "sleep_summary", end, summary("1000000000000000002", 2, "deep")))
	if got := eventRecords(newRevision); len(got) != 1 || got[0]["kind"] != "sleep_summary" {
		t.Fatalf("revision broadcast records = %+v", got)
	}
	latestSummary := newRevision.Latest.Metrics["sleep_summary"].Value.(map[string]any)
	if latestSummary["revision"] != float64(2) || countSummaries() != 2 {
		t.Fatalf("latest summary=%+v count=%d", latestSummary, countSummaries())
	}
	otherSession := send(5, record(5, 40, "sleep_summary", end, summary("1000000000000000003", 1, "light")))
	if otherSession.Event == nil || countSummaries() != 3 {
		t.Fatalf("other session summary not inserted: event=%v count=%d", otherSession.Event, countSummaries())
	}
}

func TestCaptureSourceMigrationPreservesPayloadAndOtherEvents(t *testing.T) {
	store := openTestStore(t)
	ctx := context.Background()
	const now = int64(1701046080000)
	msg := &UplinkMessage{Type: "event", SessionID: "phone", Seq: 1, SourceTS: now, Source: "kairo_probe", Name: "health.capture",
		Data: json.RawMessage(`{"records":[{"captureId":1,"frameSeq":10,"recordIndex":0,"kind":"sleep_state","sourceTs":1701046080000,"data":{"state":"awake"}}]}`)}
	applyTest(t, store, msg, now)
	applyTest(t, store, &UplinkMessage{Type: "event", SessionID: "phone", Seq: 2, SourceTS: now, Source: "kairo_probe", Name: "record_progress", Data: json.RawMessage(`{"state":"capturing"}`)}, now)
	before, err := store.QueryHistory(ctx, HistoryFilter{Kind: "event", Name: "health.sleep_state"})
	if err != nil || len(before.Items) != 1 {
		t.Fatalf("before migration: %+v %v", before, err)
	}
	if _, err := store.db.ExecContext(ctx, migrationV5); err != nil {
		t.Fatal(err)
	}
	latest, err := store.GetLatest(ctx)
	if err != nil || latest.State["sleep_state"].Source != "android" || latest.State["sleep_state"].Value != "awake" || latest.State["sleep_state"].SourceTS != now {
		t.Fatalf("latest: %+v %v", latest, err)
	}
	after, err := store.QueryHistory(ctx, HistoryFilter{Kind: "event", Name: "health.sleep_state"})
	if err != nil || len(after.Items) != 1 {
		t.Fatalf("after migration: %+v %v", after, err)
	}
	if after.Items[0].Source != "android" || after.Items[0].ID != before.Items[0].ID || !valuesEqual(after.Items[0].Value, before.Items[0].Value) {
		t.Fatalf("unexpected migrated history: %+v", after)
	}
	other, err := store.QueryHistory(ctx, HistoryFilter{Kind: "event", Name: "record_progress"})
	if err != nil || len(other.Items) != 1 || other.Items[0].Source != "kairo_probe" {
		t.Fatalf("unrelated event: %+v %v", other, err)
	}
}
