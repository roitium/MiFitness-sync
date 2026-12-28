package main

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

const publicBase = int64(1701046200000) // divisible by the 5-minute public bucket

func publicRelay(t *testing.T, now *int64) (*Relay, *Store) {
	t.Helper()
	store := openTestStore(t)
	relay := NewRelay(Config{Addr: ":0", Token: testToken, DBPath: "unused"}, store)
	relay.now = func() int64 { return *now }
	return relay, store
}

func insertRawSample(t *testing.T, store *Store, seq int64, kind, name, valueType string, num *float64, text *string, sourceTS int64, stale bool) {
	t.Helper()
	var valueNum any
	var valueText any
	if num != nil {
		valueNum = *num
	}
	if text != nil {
		valueText = *text
	}
	staleInt := 0
	if stale {
		staleInt = 1
	}
	if _, err := store.db.Exec(`INSERT INTO samples
		(session_id, seq, kind, name, value_type, value_num, value_text, source, source_ts, client_observed_at, received_at, stale)
		VALUES (?, ?, ?, ?, ?, ?, ?, 'android', ?, ?, ?, ?)`,
		"public-raw", seq, kind, name, valueType, valueNum, valueText, sourceTS, sourceTS, sourceTS, staleInt); err != nil {
		t.Fatalf("insert raw sample %s: %v", name, err)
	}
}

func insertHRSample(t *testing.T, store *Store, seq int64, sourceTS int64, bpm float64, stale bool) {
	t.Helper()
	insertRawSample(t, store, seq, "metric", "hr_bpm", "num", &bpm, nil, sourceTS, stale)
}

func insertSleepStageSample(t *testing.T, store *Store, seq int64, sessionID string, stage string, slotStart int64, observedTS int64, order int64) {
	t.Helper()
	data := map[string]any{
		"sessionId":   sessionID,
		"active":      stage != "",
		"slotStartTs": slotStart,
		"stage":       stage,
		"observedTs":  observedTS,
		"sequence":    order,
	}
	raw, err := json.Marshal(map[string]any{
		"captureId": 1, "frameSeq": seq, "recordIndex": 0, "kind": "sleep_stage",
		"sourceTs": observedTS, "data": data,
	})
	if err != nil {
		t.Fatal(err)
	}
	text := string(raw)
	insertRawSample(t, store, seq, "event", "health.sleep_stage", "json", nil, &text, observedTS, false)
}

func applyPresence(t *testing.T, store *Store, seq int64, ts int64, worn bool) {
	t.Helper()
	msg := &UplinkMessage{
		Type: "update", SessionID: "phone", Seq: seq, SourceTS: ts, Source: "android",
		State: map[string]FieldValue{
			"worn":        field(worn, ts),
			"battery_pct": field(float64(55), ts),
		},
	}
	applyTest(t, store, msg, ts)
}

func decodePublic(t *testing.T, relay *Relay) SilemaStatus {
	t.Helper()
	status, err := relay.publicStatus(context.Background())
	if err != nil {
		t.Fatalf("publicStatus: %v", err)
	}
	return status
}

func assertPublicKeys(t *testing.T, raw []byte) {
	t.Helper()
	var got map[string]any
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatalf("public json: %v (%s)", err, raw)
	}
	want := map[string]bool{
		"alive_state": true, "alive_text": true, "sleep_state": true,
		"hr_approx_bpm": true, "hr_band": true, "hr_delay_min": true, "hr_delay_max": true,
		"last_seen_bucket": true, "last_sleep_text": true, "snapshot_at": true,
	}
	if len(got) != len(want) {
		t.Fatalf("public payload keys = %v, want exactly %v", got, want)
	}
	for key := range got {
		if !want[key] {
			t.Fatalf("public payload leaked unexpected key %q: %v", key, got)
		}
	}
}

func TestSilemaPublicPayloadAllowlistAndPage(t *testing.T) {
	now := publicBase + 2*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, publicBase-10*60*1000, true)
	insertHRSample(t, store, 2, publicBase-3*60*1000, 63, false)

	records := []map[string]any{
		{"captureId": 1, "frameSeq": 1, "recordIndex": 0, "kind": "sleep_state", "sourceTs": publicBase - 31*60*1000,
			"data": map[string]any{"event": 4, "state": "awake"}},
		{"captureId": 1, "frameSeq": 2, "recordIndex": 0, "kind": "sleep_summary", "sourceTs": publicBase - 1*60*60*1000,
			"data": map[string]any{
				"sessionId": "secret-session", "revision": 4,
				"startUnixMs": publicBase - 9*60*60*1000, "endUnixMs": publicBase - 1*60*60*1000,
				"intervals": []map[string]any{{"stage": "deep", "startUnixMs": publicBase - 9*60*60*1000, "endUnixMs": publicBase - 8*60*60*1000}},
				"stats": map[string]any{
					"sleepDurationMs": 8*60*60*1000 + 12*60*1000,
					"deepDurationMs":  36 * 60 * 1000,
				},
			}},
	}
	raw, _ := json.Marshal(map[string]any{"records": records})
	applyTest(t, store, &UplinkMessage{Type: "event", SessionID: "phone", Seq: 3, SourceTS: publicBase,
		Source: "android", Name: "health.capture", Data: raw}, publicBase)

	srv := httptestServer(t, relay)
	resp, err := http.Get(srv.URL + "/api/public/silema")
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("public status code = %d (%s)", resp.StatusCode, body)
	}
	assertPublicKeys(t, body)
	if got := resp.Header.Get("Cache-Control"); !strings.Contains(got, "no-store") {
		t.Fatalf("public endpoint cache-control = %q", got)
	}
	var status SilemaStatus
	if err := json.Unmarshal(body, &status); err != nil {
		t.Fatal(err)
	}
	if status.SnapshotAt != publicBase || status.SnapshotAt%300000 != 0 {
		t.Fatalf("snapshot_at = %d, want bucket %d", status.SnapshotAt, publicBase)
	}
	if status.AliveState != "alive" || status.SleepState != "awake" {
		t.Fatalf("unexpected public state: %+v", status)
	}
	if status.HRApproxBPM == nil || *status.HRApproxBPM != 65 || status.HRBand != "normal" ||
		status.HRDelayMin != 0 || status.HRDelayMax != 5 {
		t.Fatalf("unexpected public HR: %+v", status)
	}
	if status.LastSeenBucket != "recent" {
		t.Fatalf("last_seen_bucket = %q", status.LastSeenBucket)
	}
	if status.LastSleepText == nil || *status.LastSleepText != "昨晚睡得挺香" {
		t.Fatalf("last_sleep_text = %v", status.LastSleepText)
	}
	for _, secret := range []string{"secret-session", "sleep_summary", "sleep_stage", "deep", "captureId"} {
		if strings.Contains(string(body), secret) {
			t.Fatalf("public payload contains sensitive marker %q: %s", secret, body)
		}
	}

	// The public page itself must use SSE, never WebSocket, and must not embed auth tokens.
	pageResp, err := http.Get(srv.URL + "/silema")
	if err != nil {
		t.Fatal(err)
	}
	page, _ := io.ReadAll(pageResp.Body)
	pageResp.Body.Close()
	if pageResp.StatusCode != http.StatusOK || !strings.Contains(string(page), "似了吗") {
		t.Fatalf("silema page status=%d", pageResp.StatusCode)
	}
	if !strings.Contains(string(page), "EventSource") || !strings.Contains(string(page), "/api/public/status/stream") {
		t.Fatal("silema page does not subscribe via SSE")
	}
	if strings.Contains(string(page), "WebSocket") || strings.Contains(string(page), "/ws/client") {
		t.Fatal("silema page must not use WebSocket")
	}
	if !strings.Contains(pageResp.Header.Get("Content-Security-Policy"), "connect-src 'self'") {
		t.Fatalf("missing CSP: %q", pageResp.Header.Get("Content-Security-Policy"))
	}
	for _, name := range []string{"avatar"} {
		assetResp, err := http.Get(srv.URL + "/api/public/silema/assets/" + name + ".png")
		if err != nil {
			t.Fatal(err)
		}
		assetBody, _ := io.ReadAll(assetResp.Body)
		assetResp.Body.Close()
		if assetResp.StatusCode != http.StatusOK || assetResp.Header.Get("Content-Type") != "image/png" {
			t.Fatalf("asset %s status=%d content-type=%q", name, assetResp.StatusCode, assetResp.Header.Get("Content-Type"))
		}
		if len(assetBody) < 8 || string(assetBody[:8]) != "\x89PNG\r\n\x1a\n" {
			t.Fatalf("asset %s is not a PNG", name)
		}
	}
	missingResp, err := http.Get(srv.URL + "/api/public/silema/assets/unknown.png")
	if err != nil {
		t.Fatal(err)
	}
	missingResp.Body.Close()
	if missingResp.StatusCode != http.StatusNotFound {
		t.Fatalf("unknown asset status=%d, want 404", missingResp.StatusCode)
	}
	// Existing private endpoints stay protected.
	latestResp, err := http.Get(srv.URL + "/api/private/latest")
	if err != nil {
		t.Fatal(err)
	}
	latestResp.Body.Close()
	if latestResp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("/api/private/latest without token = %d, want 401", latestResp.StatusCode)
	}
}

func TestSilemaHRCompletedFiveMinuteBucketAverage(t *testing.T) {
	now := publicBase + 2*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, publicBase-20*60*1000, true)
	// Latest completed bucket [publicBase-5m, publicBase): average of 61 and 62
	// rounds to 60 (rest). Stale and current-open-bucket samples are ignored.
	insertHRSample(t, store, 2, publicBase-4*60*1000, 61, false)
	insertHRSample(t, store, 3, publicBase-2*60*1000, 62, false)
	insertHRSample(t, store, 4, publicBase-60*1000, 200, true)
	insertHRSample(t, store, 5, publicBase+60*1000, 200, false)
	status := decodePublic(t, relay)
	if status.HRApproxBPM == nil || *status.HRApproxBPM != 60 || status.HRBand != "rest" {
		t.Fatalf("bucket-averaged HR = %+v, want 60 rest", status)
	}

	if got := roundPublicHR(1); got != 20 {
		t.Fatalf("roundPublicHR(1) = %d, want 20", got)
	}
	if got := roundPublicHR(999); got != 240 {
		t.Fatalf("roundPublicHR(999) = %d, want 240", got)
	}

	t.Run("bucket_end_exactly_15m_ago_still_fresh", func(t *testing.T) {
		localNow := now
		localRelay, localStore := publicRelay(t, &localNow)
		applyPresence(t, localStore, 1, publicBase-25*60*1000, true)
		insertHRSample(t, localStore, 2, publicBase-16*60*1000, 72, false)
		got := decodePublic(t, localRelay)
		if got.HRApproxBPM == nil || *got.HRApproxBPM != 70 {
			t.Fatalf("15m-old bucket end HR = %+v, want 70", got)
		}
	})

	for name, sourceTS := range map[string]int64{
		"too_old": publicBase - 25*60*1000,
		"no_data": publicBase - 50*60*1000,
	} {
		t.Run(name, func(t *testing.T) {
			localNow := now
			localRelay, localStore := publicRelay(t, &localNow)
			applyPresence(t, localStore, 1, publicBase-30*60*1000, true)
			insertHRSample(t, localStore, 2, sourceTS, 75, false)
			got := decodePublic(t, localRelay)
			if got.HRApproxBPM != nil || got.HRBand != "unknown" {
				t.Fatalf("HR should be suppressed: %+v", got)
			}
		})
	}

	t.Run("unworn", func(t *testing.T) {
		localNow := now
		localRelay, localStore := publicRelay(t, &localNow)
		applyPresence(t, localStore, 1, publicBase-10*60*1000, true)
		applyPresence(t, localStore, 2, publicBase-1*60*1000, false)
		insertHRSample(t, localStore, 3, publicBase-3*60*1000, 75, false)
		got := decodePublic(t, localRelay)
		if got.HRApproxBPM != nil || got.HRBand != "unknown" {
			t.Fatalf("unworn HR should be null: %+v", got)
		}
		if got.AliveState != "alive" || got.LastSeenBucket != "recent" {
			t.Fatalf("fresh unworn data should not mark signal lost: %+v", got)
		}
	})

	t.Run("rewear_waits_for_first_complete_new_bucket", func(t *testing.T) {
		localNow := publicBase + 2*60*1000
		localRelay, localStore := publicRelay(t, &localNow)
		applyPresence(t, localStore, 1, publicBase-10*60*1000, false)
		// Old sample before removal, then re-worn at publicBase-2m.
		insertHRSample(t, localStore, 2, publicBase-6*60*1000, 80, false)
		applyPresence(t, localStore, 3, publicBase-2*60*1000, true)
		if got := decodePublic(t, localRelay); got.HRApproxBPM != nil {
			t.Fatalf("old HR resurfaced right after re-wear: %+v", got)
		}
		// New sample lands in the open bucket [publicBase, publicBase+5m), which
		// must stay hidden until that bucket completes.
		insertHRSample(t, localStore, 4, publicBase+60*1000, 90, false)
		if got := decodePublic(t, localRelay); got.HRApproxBPM != nil {
			t.Fatalf("open bucket exposed HR before completion: %+v", got)
		}
		localNow = publicBase + 6*60*1000
		got := decodePublic(t, localRelay)
		if got.HRApproxBPM == nil || *got.HRApproxBPM != 90 {
			t.Fatalf("first complete new bucket = %+v, want 90", got)
		}
	})
}

func TestSilemaSleepLatchRevisionAndWake(t *testing.T) {
	now := publicBase + 2*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, publicBase, true)
	seq := int64(10)
	slotOrder := int64(1)
	session := "sleep-session-secret"
	// 45 minutes of non-awake slots ending exactly at the snapshot bucket.
	for slot := publicBase - 45*60*1000; slot <= publicBase-30*1000; slot += 30 * 1000 {
		insertSleepStageSample(t, store, seq, session, "light", slot, slot+30*1000, slotOrder)
		seq++
		slotOrder++
	}
	// A revised observation for the last slot should replace its earlier stage.
	insertSleepStageSample(t, store, seq, session, "deep", publicBase-30*1000, publicBase, slotOrder)
	seq++
	slotOrder++
	sleeping := decodePublic(t, relay)
	if sleeping.AliveState != "sleeping" || sleeping.SleepState != "sleeping" || sleeping.LastSeenBucket != "sleeping" || sleeping.LastSleepText != nil {
		t.Fatalf("expected sleeping latch after 45m asleep: %+v", sleeping)
	}
	if sleeping.SnapshotAt != publicBase {
		t.Fatalf("sleeping snapshot_at = %d", sleeping.SnapshotAt)
	}

	// A four-minute awakening must not flip the latched state back to awake.
	now = publicBase + 5*60*1000
	applyPresence(t, store, seq, now, true)
	seq++
	for slot := publicBase; slot <= publicBase+3*60*1000+30*1000; slot += 30 * 1000 {
		insertSleepStageSample(t, store, seq, session, "awake", slot, slot+30*1000, slotOrder)
		seq++
		slotOrder++
	}
	stillSleeping := decodePublic(t, relay)
	if stillSleeping.AliveState != "sleeping" || stillSleeping.SleepState != "sleeping" {
		t.Fatalf("short awakening flipped state: %+v", stillSleeping)
	}

	// Continue the awake run past 30 minutes; now waking up is allowed.
	now = publicBase + 40*60*1000
	applyPresence(t, store, seq, now, true)
	seq++
	for slot := publicBase + 4*60*1000; slot <= publicBase+39*60*1000; slot += 30 * 1000 {
		insertSleepStageSample(t, store, seq, session, "awake", slot, slot+30*1000, slotOrder)
		seq++
		slotOrder++
	}
	awake := decodePublic(t, relay)
	if awake.AliveState != "alive" || awake.SleepState != "awake" || awake.LastSeenBucket != "recent" {
		t.Fatalf("expected awake after 30m continuous wake: %+v", awake)
	}
	if awake.LastSleepText == nil || *awake.LastSleepText != "昨晚睡得挺香" {
		// No sleep summary/report was inserted in this subtest, so it should stay null.
		if awake.LastSleepText != nil {
			t.Fatalf("unexpected last_sleep_text without sleep summary: %v", *awake.LastSleepText)
		}
	}
}

func TestSilemaSignalLostCheckNeededAndLatchReset(t *testing.T) {
	now := publicBase + 2*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, publicBase, true)
	seq := int64(10)
	for slot := publicBase - 45*60*1000; slot <= publicBase-30*1000; slot += 30 * 1000 {
		insertSleepStageSample(t, store, seq, "s", "light", slot, slot+30*1000, seq)
		seq++
	}
	if got := decodePublic(t, relay); got.AliveState != "sleeping" {
		t.Fatalf("setup sleeping: %+v", got)
	}

	now = publicBase + 60*60*1000 // bucket age since presence = 60m
	lost := decodePublic(t, relay)
	if lost.AliveState != "signal_lost" || lost.SleepState != "unknown" || lost.HRApproxBPM != nil || lost.LastSeenBucket != "hours_ago" {
		t.Fatalf("signal lost status: %+v", lost)
	}
	st, err := store.GetSilemaState(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if st.SleepState != "unknown" {
		t.Fatalf("sleeping latch not cleared on signal_lost: %+v", st)
	}

	now = publicBase + 25*60*60*1000
	check := decodePublic(t, relay)
	if check.AliveState != "check_needed" || check.SleepState != "unknown" || check.LastSeenBucket != "over_24h" {
		t.Fatalf("check needed status: %+v", check)
	}
}

func TestSilemaLastSleepBuckets(t *testing.T) {
	makeStatus := func(hours float64, endAge time.Duration, stale bool) *LatestRecord {
		end := publicBase - endAge.Milliseconds()
		return &LatestRecord{Metrics: map[string]FieldValue{
			"sleep_summary": {
				Value: map[string]any{
					"endUnixMs": float64(end),
					"stats":     map[string]any{"sleepDurationMs": hours * 3600 * 1000},
				},
				SourceTS: end, Stale: stale,
			},
		}}
	}
	cases := []struct {
		name string
		rec  *LatestRecord
		want string
	}{
		{"under_6h", makeStatus(5.99, time.Hour, false), "昨晚睡得有点少"},
		{"exactly_6h", makeStatus(6, time.Hour, false), "昨晚睡得还行"},
		{"exactly_8h", makeStatus(8, time.Hour, false), "昨晚睡得还行"},
		{"over_8h", makeStatus(8.01, time.Hour, false), "昨晚睡得挺香"},
		{"too_old", makeStatus(8, 25*time.Hour, false), ""},
		{"future_inside_bucket", makeStatus(8, -time.Minute, false), ""},
		{"stale", makeStatus(8, time.Hour, true), ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := lastSleepText(tc.rec, publicBase)
			if tc.want == "" {
				if got != nil {
					t.Fatalf("lastSleepText = %q, want nil", *got)
				}
				return
			}
			if got == nil || *got != tc.want {
				t.Fatalf("lastSleepText = %v, want %q", got, tc.want)
			}
		})
	}

	// The newer report wins if it ends later than the summary.
	rec := &LatestRecord{Metrics: map[string]FieldValue{
		"sleep_summary": {Value: map[string]any{"endUnixMs": float64(publicBase - 2*int64(time.Hour/time.Millisecond)), "stats": map[string]any{"sleepDurationMs": float64(5 * 3600 * 1000)}}},
		"sleep_report":  {Value: map[string]any{"sleepEndTs": float64(publicBase - int64(time.Hour/time.Millisecond)), "sleepDurationSec": float64(7 * 3600)}},
	}}
	if got := lastSleepText(rec, publicBase); got == nil || *got != "昨晚睡得还行" {
		t.Fatalf("newer report should win: %v", got)
	}
}

func TestSilemaPrivacyEndpointAndSSE(t *testing.T) {
	now := publicBase + 2*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, publicBase-10*60*1000, true)
	insertHRSample(t, store, 2, publicBase-3*60*1000, 63, false)
	srv := httptestServer(t, relay)

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, srv.URL+"/api/public/silema/stream", nil)
	if err != nil {
		t.Fatal(err)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !strings.Contains(resp.Header.Get("Content-Type"), "text/event-stream") {
		t.Fatalf("SSE headers status=%d type=%q", resp.StatusCode, resp.Header.Get("Content-Type"))
	}
	if resp.Header.Get("X-Accel-Buffering") != "no" {
		t.Fatalf("missing X-Accel-Buffering: no: %q", resp.Header.Get("X-Accel-Buffering"))
	}
	eventCh := make(chan sseTestEvent, 8)
	scanDone := make(chan struct{})
	go func() {
		defer close(scanDone)
		scanner := bufio.NewScanner(resp.Body)
		var event string
		var data []string
		for scanner.Scan() {
			line := scanner.Text()
			switch {
			case strings.HasPrefix(line, "event:"):
				event = strings.TrimSpace(strings.TrimPrefix(line, "event:"))
			case strings.HasPrefix(line, "data:"):
				data = append(data, strings.TrimSpace(strings.TrimPrefix(line, "data:")))
			case line == "":
				if event != "" {
					eventCh <- sseTestEvent{event: event, data: strings.Join(data, "\n")}
				}
				event, data = "", nil
			}
		}
	}()
	readEvent := func() sseTestEvent {
		t.Helper()
		select {
		case ev := <-eventCh:
			return ev
		case <-time.After(2 * time.Second):
			t.Fatal("timed out waiting for SSE status event")
			return sseTestEvent{}
		}
	}

	initial := readEvent()
	if initial.event != "status" {
		t.Fatalf("initial SSE event = %+v", initial)
	}
	assertPublicKeys(t, []byte(initial.data))
	var status SilemaStatus
	if err := json.Unmarshal([]byte(initial.data), &status); err != nil {
		t.Fatal(err)
	}
	if status.AliveState != "alive" || status.HRApproxBPM == nil || *status.HRApproxBPM != 65 {
		t.Fatalf("initial SSE status: %+v", status)
	}

	code, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/privacy", testToken, []byte(`{"private":true}`))
	if code != http.StatusOK {
		t.Fatalf("set private status = %d", code)
	}
	privateEvent := readEvent()
	if privateEvent.event != "status" {
		t.Fatalf("private SSE event = %+v", privateEvent)
	}
	var privateStatus SilemaStatus
	if err := json.Unmarshal([]byte(privateEvent.data), &privateStatus); err != nil {
		t.Fatal(err)
	}
	if privateStatus.AliveState != "private" || privateStatus.AliveText != "已隐身" || privateStatus.SleepState != "unknown" ||
		privateStatus.HRApproxBPM != nil || privateStatus.HRDelayMin != 0 || privateStatus.HRDelayMax != 5 || privateStatus.LastSleepText != nil ||
		privateStatus.LastSeenBucket != "over_24h" || privateStatus.SnapshotAt != publicBase {
		t.Fatalf("private SSE status: %+v", privateStatus)
	}
	// Public endpoint must immediately reflect privacy mode.
	code, publicPrivate := httpJSON(t, http.MethodGet, srv.URL+"/api/public/silema", "", nil)
	if code != http.StatusOK || publicPrivate["alive_state"] != "private" || publicPrivate["hr_approx_bpm"] != nil {
		t.Fatalf("public endpoint private = %d %+v", code, publicPrivate)
	}

	// Unauthorized toggle is rejected and does not change privacy.
	code, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/privacy", "", []byte(`{"private":false}`))
	if code != http.StatusUnauthorized {
		t.Fatalf("unauthorized privacy status = %d", code)
	}
	code, protected := httpJSON(t, http.MethodGet, srv.URL+"/api/private/privacy", testToken, nil)
	if code != http.StatusOK || protected["private"] != true {
		t.Fatalf("protected privacy GET = %d %+v", code, protected)
	}

	code, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/privacy", testToken, []byte(`{"private":false}`))
	if code != http.StatusOK {
		t.Fatalf("clear private status = %d", code)
	}
	publicAgain := readEvent()
	if publicAgain.event != "status" {
		t.Fatalf("public-again SSE event = %+v", publicAgain)
	}
	var again SilemaStatus
	if err := json.Unmarshal([]byte(publicAgain.data), &again); err != nil {
		t.Fatal(err)
	}
	if again.AliveState != "alive" || again.HRApproxBPM == nil || *again.HRApproxBPM != 65 {
		t.Fatalf("public again status: %+v", again)
	}

	// Invalid body is rejected.
	code, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/privacy", testToken, []byte(`{}`))
	if code != http.StatusBadRequest {
		t.Fatalf("invalid privacy body status = %d", code)
	}

	cancel()
	_ = resp.Body.Close()
	select {
	case <-scanDone:
	case <-time.After(time.Second):
		t.Log("SSE scanner did not stop promptly after close")
	}
}

type sseTestEvent struct {
	event string
	data  string
}

func TestSilemaStatePersistenceAndBucketMath(t *testing.T) {
	store := openTestStore(t)
	ctx := context.Background()
	st, err := store.GetSilemaState(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if st.Private || st.SleepState != "unknown" {
		t.Fatalf("default silema state: %+v", st)
	}
	if _, err := store.SetSilemaPrivate(ctx, true, 100); err != nil {
		t.Fatal(err)
	}
	if _, err := store.SetSilemaSleepState(ctx, "sleeping", 200); err != nil {
		t.Fatal(err)
	}
	changed, err := store.SetSilemaSleepState(ctx, "sleeping", 300)
	if err != nil || changed {
		t.Fatalf("idempotent sleep state changed=%v err=%v", changed, err)
	}
	st, _ = store.GetSilemaState(ctx)
	if !st.Private || st.SleepState != "sleeping" || st.SleepUpdatedAt != 200 {
		t.Fatalf("persisted silema state: %+v", st)
	}
	if _, err := store.SetSilemaSleepState(ctx, "bogus", 400); err == nil {
		t.Fatal("invalid sleep state accepted")
	}
	nextBucket := publicBase + 300000
	if roundToBucket(nextBucket+12345) != nextBucket || roundToBucket(publicBase) != publicBase {
		t.Fatalf("bucket math mismatch: %d %d", roundToBucket(nextBucket+12345), roundToBucket(publicBase))
	}
}

func TestSilemaAnalyzeSleepRevisionWinsBySequence(t *testing.T) {
	slot := publicBase - 30*60*1000
	rows := []publicSleepStageRow{
		stageRowForTest(1, slot+30*1000, "light", 100, 10),
		stageRowForTest(2, slot+30*1000, "deep", 90, 20),
		stageRowForTest(3, slot+60*1000, "awake", 80, 5),
	}
	analysis := analyzePublicSleep(rows, publicBase)
	if len(analysis.Timeline) != 2 {
		t.Fatalf("timeline = %+v", analysis.Timeline)
	}
	if analysis.Timeline[0].Stage != "deep" {
		t.Fatalf("higher sequence did not win revision: %+v", analysis.Timeline)
	}
	if analysis.LatestObservedTS != 90 {
		t.Fatalf("latest observed = %d, want 90", analysis.LatestObservedTS)
	}
}

func stageRowForTest(id, observed int64, stage string, observedTs int64, order int64) publicSleepStageRow {
	raw, _ := json.Marshal(map[string]any{
		"data": map[string]any{
			"sessionId": "s", "active": true, "slotStartTs": observed - 30*1000,
			"stage": stage, "observedTs": observedTs, "sequence": order,
		},
	})
	return publicSleepStageRow{ID: id, SourceTS: observed, Value: raw}
}

func httptestServer(t *testing.T, relay *Relay) *httptest.Server {
	t.Helper()
	srv := httptest.NewServer(relay.Handler())
	t.Cleanup(srv.Close)
	return srv
}
