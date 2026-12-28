package main

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"reflect"
	"strings"
	"testing"
	"time"
)

func TestPublicSlotWithNormalDelayedHeartRate(t *testing.T) {
	bpm := 90
	if got := publicSlotStatus(false, "unknown", &bpm); got != "operational" {
		t.Fatalf("slot with delayed heart rate = %q, want operational", got)
	}
	if got := publicSlotStatus(false, "unknown", nil); got != "unknown" {
		t.Fatalf("slot without observations or heart rate = %q, want unknown", got)
	}
}

func TestPublicStatusPageGranularityHistoryAndAllowlist(t *testing.T) {
	bucketBase := (publicBase / statusBucketMS) * statusBucketMS
	now := bucketBase + 15*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, now-5*60*1000, true)

	// An observed awake slot followed by finalized sleep produces an entry event.
	seq := int64(10_000)
	insertSleepStageSample(t, store, seq-1, "sleep-session", "awake", bucketBase-4*statusBucketMS, bucketBase-4*statusBucketMS, 1)
	for slot := bucketBase - 3*statusBucketMS; slot <= bucketBase-2*statusBucketMS+5*60*1000; slot += 30 * 1000 {
		insertSleepStageSample(t, store, seq, "sleep-session", "deep",
			slot, slot+30*1000, slot/1000)
		seq++
	}

	// Sustained high samples trigger an incident. The chart shows the average
	// of the newest completed 5-minute bucket inside each half-hour slot.
	highA := bucketBase - 5*statusBucketMS
	highB := bucketBase - 4*statusBucketMS
	for slot := highA; slot < bucketBase-3*statusBucketMS; slot += silemaBucketMS {
		insertHRSample(t, store, 100+slot/60_000, slot, 117, false)
	}
	idle := bucketBase - 6*statusBucketMS
	insertHRSample(t, store, 4, idle+10*60*1000, 52, false)

	page, err := relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatalf("publicStatusPage: %v", err)
	}
	if page.Private || page.Overall != "operational" {
		t.Fatalf("overall = %q private=%v", page.Overall, page.Private)
	}
	if len(page.CoreHistory) != 30 {
		t.Fatalf("core_history len = %d, want 30", len(page.CoreHistory))
	}
	if len(page.CardiacSleep) != 48 {
		t.Fatalf("cardiac_sleep len = %d, want 48", len(page.CardiacSleep))
	}
	windowStart := statusBucketStart(bucketBase) - 47*statusBucketMS
	if page.CardiacSleep[0].Start != windowStart {
		t.Fatalf("first slot = %d, want %d", page.CardiacSleep[0].Start, windowStart)
	}
	if page.CardiacSleep[47].Start != bucketBase {
		t.Fatalf("last slot = %d, want current bucket %d", page.CardiacSleep[47].Start, bucketBase)
	}
	if page.CardiacSleep[47].Status != "operational" || page.CardiacSleep[47].Phase != publicSlotCurrent {
		t.Fatalf("current observed slot = %+v", page.CardiacSleep[47])
	}
	if page.CardiacSleep[46].Phase != publicSlotFinal {
		t.Fatalf("previous finalized slot = %+v", page.CardiacSleep[46])
	}
	if page.Meta.SlotSettleMin != 5 {
		t.Fatalf("slot settle minutes = %d, want 5", page.Meta.SlotSettleMin)
	}
	findSlot := func(start int64) PublicSlot {
		t.Helper()
		for _, slot := range page.CardiacSleep {
			if slot.Start == start {
				return slot
			}
		}
		t.Fatalf("slot %d not found", start)
		return PublicSlot{}
	}
	if got := findSlot(highA); got.Status != "high_load" || got.Bpm == nil || *got.Bpm != 115 {
		t.Fatalf("high slot A = %+v", got)
	}
	if got := findSlot(highB); got.Status != "high_load" || got.Bpm == nil || *got.Bpm != 115 {
		t.Fatalf("high slot B = %+v", got)
	}
	if got := findSlot(idle); got.Status != "idle" || got.Bpm == nil || *got.Bpm != 50 {
		t.Fatalf("idle slot = %+v", got)
	}
	if got := findSlot(bucketBase - 2*statusBucketMS); got.Status != "maintenance" || got.SleepState != "sleeping" {
		t.Fatalf("sleep slot = %+v", got)
	}
	if page.Meta.Today != statusDayKey(now) || page.Meta.BucketMin != 30 || page.Meta.HRDelayMin != 0 || page.Meta.HRDelayMax != 5 {
		t.Fatalf("meta = %+v", page.Meta)
	}
	if page.Meta.DaysObserved < 1 || page.Meta.UptimePct == nil {
		t.Fatalf("uptime meta = %+v", page.Meta)
	}
	lastDay := page.CoreHistory[len(page.CoreHistory)-1]
	if lastDay.Day != page.Meta.Today || lastDay.Status == "unknown" {
		t.Fatalf("today bar = %+v", lastDay)
	}

	if len(page.Incidents) != 0 {
		t.Fatalf("automatic incident generation is disabled, got %+v", page.Incidents)
	}

	// Rolling 24h: moving the clock by one half-hour drops the oldest bar.
	now += statusBucketMS
	next, err := relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if next.CardiacSleep[0].Start != page.CardiacSleep[1].Start ||
		next.CardiacSleep[47].Start != page.CardiacSleep[47].Start+statusBucketMS {
		t.Fatalf("24h window did not roll: first %d->%d last %d->%d",
			page.CardiacSleep[0].Start, next.CardiacSleep[0].Start,
			page.CardiacSleep[47].Start, next.CardiacSleep[47].Start)
	}

	// Public allowlist: no raw identifiers, stages, or unrounded internal values.
	body, err := json.Marshal(page)
	if err != nil {
		t.Fatal(err)
	}
	payload := string(body)
	for _, item := range page.Incidents {
		payload = strings.ReplaceAll(payload, item.ID, "inc_id")
	}
	for _, secret := range []string{"sleep-session", "sleep_stage", "captureId", "sessionId", "117", "106"} {
		if strings.Contains(payload, secret) {
			t.Fatalf("public status payload leaked %q: %s", secret, body)
		}
	}
	var raw map[string]any
	if err := json.Unmarshal(body, &raw); err != nil {
		t.Fatal(err)
	}
	wantKeys := map[string]bool{
		"private": true, "overall": true, "meta": true, "components": true,
		"core_history": true, "cardiac_sleep": true, "incidents": true,
	}
	if len(raw) != len(wantKeys) {
		t.Fatalf("top-level keys = %v", raw)
	}
	for k := range wantKeys {
		if _, ok := raw[k]; !ok {
			t.Fatalf("missing top-level key %q", k)
		}
	}
}

func TestPublicStatusHRBucketProjection(t *testing.T) {
	bucketBase := (publicBase / statusBucketMS) * statusBucketMS
	findSlot := func(t *testing.T, page PublicStatusPage, start int64) PublicSlot {
		t.Helper()
		for _, slot := range page.CardiacSleep {
			if slot.Start == start {
				return slot
			}
		}
		t.Fatalf("slot %d not found", start)
		return PublicSlot{}
	}

	t.Run("averages_latest_completed_bucket_inside_each_slot", func(t *testing.T) {
		now := bucketBase + 7*60*1000 // snapshot bucket = bucketBase+5m
		relay, store := publicRelay(t, &now)
		applyPresence(t, store, 1, bucketBase-10*60*1000, true)
		prevSlot := bucketBase - statusBucketMS
		// Older bucket in previous slot: 60/61 -> 60.
		insertHRSample(t, store, 10, prevSlot+6*60*1000, 60, false)
		insertHRSample(t, store, 11, prevSlot+7*60*1000, 61, false)
		// Newest completed bucket in previous slot: 131/133 -> 132 -> 130.
		insertHRSample(t, store, 12, bucketBase-4*60*1000, 131, false)
		insertHRSample(t, store, 13, bucketBase-2*60*1000, 133, false)
		// Newest completed bucket in current slot: (71+74+90)/3 = 78.33 -> 80.
		insertHRSample(t, store, 14, bucketBase+60*1000, 71, false)
		insertHRSample(t, store, 15, bucketBase+2*60*1000, 74, false)
		insertHRSample(t, store, 16, bucketBase+3*60*1000, 90, false)
		// Open bucket sample must stay hidden.
		insertHRSample(t, store, 17, bucketBase+6*60*1000, 200, false)

		page, err := relay.publicStatusPage(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if got := findSlot(t, page, prevSlot); got.Phase != publicSlotFinal || got.Bpm == nil || *got.Bpm != 130 {
			t.Fatalf("previous slot = %+v, want 130", got)
		}
		if got := findSlot(t, page, bucketBase); got.Phase != publicSlotCurrent || got.Bpm == nil || *got.Bpm != 80 {
			t.Fatalf("current slot = %+v, want 80", got)
		}
		body, _ := json.Marshal(page)
		for _, raw := range []string{`"bpm":131`, `"bpm":133`, `"bpm":200`, "~200 bpm"} {
			if strings.Contains(string(body), raw) {
				t.Fatalf("public page leaked raw HR %s: %s", raw, body)
			}
		}
	})

	t.Run("unworn_current_slot_hides_heart_rate", func(t *testing.T) {
		now := bucketBase + 7*60*1000
		relay, store := publicRelay(t, &now)
		applyPresence(t, store, 1, bucketBase-10*60*1000, true)
		insertHRSample(t, store, 2, bucketBase+2*60*1000, 80, false)
		applyPresence(t, store, 3, bucketBase+3*60*1000, false)
		page, err := relay.publicStatusPage(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if got := findSlot(t, page, bucketBase); got.Bpm != nil {
			t.Fatalf("unworn current slot HR = %v, want nil", *got.Bpm)
		}
	})

	t.Run("rewear_waits_for_first_complete_new_bucket", func(t *testing.T) {
		now := bucketBase + 2*60*1000 // snapshot bucket = bucketBase
		relay, store := publicRelay(t, &now)
		applyPresence(t, store, 1, bucketBase-10*60*1000, false)
		insertHRSample(t, store, 2, bucketBase-4*60*1000, 100, false)
		applyPresence(t, store, 3, bucketBase-3*60*1000, true)
		// Old bucket completed inside current slot but before re-wear boundary.
		page, err := relay.publicStatusPage(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if got := findSlot(t, page, bucketBase); got.Bpm != nil {
			t.Fatalf("old HR resurfaced after re-wear: %+v", got)
		}
		// New sample belongs to the first full bucket after re-wear; it stays
		// hidden until that bucket completes.
		insertHRSample(t, store, 4, bucketBase+60*1000, 85, false)
		page, err = relay.publicStatusPage(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if got := findSlot(t, page, bucketBase); got.Bpm != nil {
			t.Fatalf("open new bucket exposed HR: %+v", got)
		}
		now = bucketBase + 7*60*1000
		page, err = relay.publicStatusPage(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if got := findSlot(t, page, bucketBase); got.Bpm == nil || *got.Bpm != 85 {
			t.Fatalf("first complete new bucket = %+v, want 85", got)
		}
	})
}

func TestPublicStatusPageSlotPhasesAndSettleCooldown(t *testing.T) {
	bucketBase := (publicBase / statusBucketMS) * statusBucketMS
	now := bucketBase + 2*60*1000
	relay, store := publicRelay(t, &now)
	prevSlot := bucketBase - statusBucketMS
	insertSleepStageSample(t, store, 8999, "sleep-session", "awake", prevSlot-statusBucketMS, prevSlot-statusBucketMS, 1)
	seq := int64(9000)
	for at := prevSlot - 10*60*1000; at <= bucketBase; at += 30_000 {
		insertSleepStageSample(t, store, seq, "sleep-session", "deep", at, at, seq)
		seq++
	}

	page, err := relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	findPhase := func(p PublicStatusPage, start int64) string {
		t.Helper()
		for _, slot := range p.CardiacSleep {
			if slot.Start == start {
				return slot.Phase
			}
		}
		t.Fatalf("slot %d missing", start)
		return ""
	}
	if got := findPhase(page, bucketBase); got != publicSlotCurrent {
		t.Fatalf("current slot phase = %q", got)
	}
	if got := findPhase(page, prevSlot); got != publicSlotSettling {
		t.Fatalf("just-ended slot phase = %q, want settling", got)
	}
	if got := findPhase(page, prevSlot-statusBucketMS); got != publicSlotFinal {
		t.Fatalf("older slot phase = %q, want final", got)
	}
	for _, it := range page.Incidents {
		if it.Kind == "sleep_enter" {
			t.Fatalf("provisional slots produced a sleep event: %+v", it)
		}
	}

	now = bucketBase + statusSlotSettleMS
	page, err = relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got := findPhase(page, prevSlot); got != publicSlotFinal {
		t.Fatalf("settled slot phase = %q, want final", got)
	}
	if len(page.Incidents) != 0 {
		t.Fatalf("automatic incident generation is disabled, got %+v", page.Incidents)
	}
}

func TestPublicSleepFragmentDoesNotPublishStateOrEvent(t *testing.T) {
	bucketBase := (publicBase / statusBucketMS) * statusBucketMS
	now := bucketBase + 6*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, now-60*1000, true)
	slot := bucketBase + 30*1000
	insertSleepStageSample(t, store, 2, "short-session", "deep", slot, slot+30*1000, 1)

	status, err := relay.publicStatus(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if status.SleepState != "unknown" {
		t.Fatalf("single sleep slot advanced top-level state: %+v", status)
	}
	page, err := relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	for _, item := range page.CardiacSleep {
		if item.Start == bucketBase && item.SleepState != "unknown" {
			t.Fatalf("single sleep slot marked public bucket: %+v", item)
		}
	}
	for _, item := range page.Incidents {
		if item.Component == "consciousness" && item.Kind == "sleep_enter" {
			t.Fatalf("single sleep slot produced an incident: %+v", item)
		}
	}
}

func TestPublicColdReadDoesNotPersistStateOrRows(t *testing.T) {
	bucketBase := (publicBase / statusBucketMS) * statusBucketMS
	now := bucketBase + 15*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, now-5*60*1000, true)
	start := bucketBase - 2*statusBucketMS
	seq := int64(7200)
	for at := start; at < start+35*60*1000; at += 30 * 1000 {
		insertSleepStageSample(t, store, seq, "readonly-session", "deep", at, at+30*1000, seq)
		seq++
	}
	srv := httptestServer(t, relay)
	resp, err := http.Get(srv.URL + "/api/public/status")
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("public status code = %d (%s)", resp.StatusCode, body)
	}
	var page PublicStatusPage
	if err := json.Unmarshal(body, &page); err != nil {
		t.Fatal(err)
	}
	foundSleep := false
	for _, slot := range page.CardiacSleep {
		if slot.Start == bucketBase-statusBucketMS && slot.SleepState == "sleeping" {
			foundSleep = true
		}
	}
	if !foundSleep {
		t.Fatalf("expected sustained sleep slot in public page: %+v", page.CardiacSleep)
	}
	if len(page.Incidents) != 0 {
		t.Fatalf("automatic incident generation is disabled, got %+v", page.Incidents)
	}
	state, err := store.GetSilemaState(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if state.SleepState != "unknown" || state.SleepUpdatedAt != 0 {
		t.Fatalf("public read advanced sleep latch: %+v", state)
	}
	for _, table := range []string{"public_status_buckets", "public_daily", "public_incidents"} {
		var count int
		if err := store.db.QueryRow(`SELECT COUNT(*) FROM ` + table).Scan(&count); err != nil {
			t.Fatal(err)
		}
		if count != 0 {
			t.Fatalf("public read wrote %d rows to %s", count, table)
		}
	}
}

func TestPublicStatusManualIncidentsPrivacyAndSSE(t *testing.T) {
	bucketBase := (publicBase / statusBucketMS) * statusBucketMS
	now := bucketBase + 15*60*1000
	relay, store := publicRelay(t, &now)
	applyPresence(t, store, 1, now-5*60*1000, true)
	srv := httptestServer(t, relay)

	started := now - 3*statusHourMS - 17*60*1000
	createdBody, _ := json.Marshal(map[string]any{
		"component":  "kairo_telemetry",
		"kind":       "info",
		"title":      "Manual check",
		"summary":    "测试手动事件，确认分钟精度。",
		"started_at": started,
	})
	code, created := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents", testToken, createdBody)
	if code != http.StatusCreated {
		t.Fatalf("create incident status = %d (%+v)", code, created)
	}
	id, _ := created["id"].(string)
	if id == "" || created["source"] != "manual" || created["ongoing"] != true {
		t.Fatalf("created incident = %+v", created)
	}
	if got, _ := created["started_at"].(float64); int64(got) != started {
		t.Fatalf("created started_at = %v, want %d", created["started_at"], started)
	}

	// Validation failures.
	badBody, _ := json.Marshal(map[string]any{
		"component": "unknown", "kind": "info", "title": "x", "summary": "x", "started_at": now,
	})
	if code, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents", testToken, badBody); code != http.StatusBadRequest {
		t.Fatalf("invalid incident status = %d", code)
	}
	emptyTitle, _ := json.Marshal(map[string]any{
		"component": "kairo_telemetry", "kind": "info", "title": " ", "summary": "x", "started_at": now,
	})
	if code, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents", testToken, emptyTitle); code != http.StatusBadRequest {
		t.Fatalf("empty title status = %d", code)
	}
	if code, _ := httpJSON(t, http.MethodPatch, srv.URL+"/api/private/incidents/inc_missing", testToken, []byte(`{"title":"x"}`)); code != http.StatusNotFound {
		t.Fatalf("missing incident patch status = %d", code)
	}

	// Manual incident timelines accept follow-up updates.
	if code, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents/"+id+"/updates", testToken, []byte(`{"text":" "}`)); code != http.StatusBadRequest {
		t.Fatalf("empty incident update status = %d", code)
	}
	if code, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents/"+id+"/updates", testToken, []byte(`{"at":1,"text":"too early"}`)); code != http.StatusBadRequest {
		t.Fatalf("early incident update status = %d", code)
	}
	if code, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents/inc_missing/updates", testToken, []byte(`{"text":"x"}`)); code != http.StatusNotFound {
		t.Fatalf("missing incident update status = %d", code)
	}
	updateAt := started + statusHourMS + 17*60*1000
	updateBody, _ := json.Marshal(map[string]any{"at": updateAt, "title": "处理中", "text": "正在排查同步链路。"})
	code, updated := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents/"+id+"/updates", testToken, updateBody)
	if code != http.StatusCreated {
		t.Fatalf("add incident update status = %d (%+v)", code, updated)
	}
	var updatedIncident PublicIncident
	rawUpdated, _ := json.Marshal(updated)
	if err := json.Unmarshal(rawUpdated, &updatedIncident); err != nil {
		t.Fatal(err)
	}
	if len(updatedIncident.Timeline) != 1 || updatedIncident.Timeline[0].At != updateAt ||
		updatedIncident.Timeline[0].Title != "处理中" || updatedIncident.Timeline[0].Text != "正在排查同步链路。" {
		t.Fatalf("incident timeline after update = %+v", updatedIncident.Timeline)
	}
	// A second update appended without an explicit timestamp defaults to now.
	code, secondUpdated := httpJSON(t, http.MethodPost, srv.URL+"/api/private/incidents/"+id+"/updates", testToken, []byte(`{"text":"已恢复。"}`))
	if code != http.StatusCreated {
		t.Fatalf("second incident update status = %d (%+v)", code, secondUpdated)
	}
	var secondIncident PublicIncident
	rawSecond, _ := json.Marshal(secondUpdated)
	if err := json.Unmarshal(rawSecond, &secondIncident); err != nil {
		t.Fatal(err)
	}
	if len(secondIncident.Timeline) != 2 || secondIncident.Timeline[1].At != now {
		t.Fatalf("second incident timeline = %+v", secondIncident.Timeline)
	}

	// Manual incident appears in public status, then PATCH resolves it.
	page, err := relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, it := range page.Incidents {
		if it.ID == id && it.Title == "Manual check" && it.Source == "manual" {
			found = true
			if len(it.Timeline) != 2 || it.Timeline[0].Title != "处理中" || it.Timeline[1].Text != "已恢复。" {
				t.Fatalf("manual incident public timeline = %+v", it.Timeline)
			}
		}
	}
	if !found {
		t.Fatalf("manual incident missing from public page: %+v", page.Incidents)
	}
	resolvedAt := started + 2*statusHourMS
	patch, _ := json.Marshal(map[string]any{"resolved_at": resolvedAt, "title": "Manual check resolved"})
	code, patched := httpJSON(t, http.MethodPatch, srv.URL+"/api/private/incidents/"+id, testToken, patch)
	if code != http.StatusOK || patched["ongoing"] != false || patched["resolved_hour"] == nil {
		t.Fatalf("patch incident = %d %+v", code, patched)
	}

	// SSE sends the status projection and reacts to privacy changes.
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req, _ := http.NewRequestWithContext(ctx, http.MethodGet, srv.URL+"/api/public/status/stream", nil)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !strings.Contains(resp.Header.Get("Content-Type"), "text/event-stream") {
		t.Fatalf("status SSE headers status=%d type=%q", resp.StatusCode, resp.Header.Get("Content-Type"))
	}
	eventCh := make(chan sseTestEvent, 8)
	go func() {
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
			t.Fatal("timed out waiting for status SSE event")
			return sseTestEvent{}
		}
	}
	initial := readEvent()
	if initial.event != "status" {
		t.Fatalf("initial status event = %+v", initial)
	}
	var initialPage PublicStatusPage
	if err := json.Unmarshal([]byte(initial.data), &initialPage); err != nil {
		t.Fatal(err)
	}
	if len(initialPage.CardiacSleep) != 48 || len(initialPage.CoreHistory) != 30 {
		t.Fatalf("SSE page history sizes: %+v", initialPage)
	}

	code, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/privacy", testToken, []byte(`{"private":true}`))
	if code != http.StatusOK {
		t.Fatalf("set private status = %d", code)
	}
	privateEvent := readEvent()
	var privatePage PublicStatusPage
	if err := json.Unmarshal([]byte(privateEvent.data), &privatePage); err != nil {
		t.Fatal(err)
	}
	if !privatePage.Private || privatePage.Overall != "private" ||
		len(privatePage.CoreHistory) != 0 || len(privatePage.CardiacSleep) != 0 || len(privatePage.Incidents) != 0 {
		t.Fatalf("private status page = %+v", privatePage)
	}
	if strings.Contains(strings.ToLower(privateEvent.data), "manual check") || strings.Contains(privateEvent.data, "sleep_state") {
		t.Fatalf("private page leaked data: %s", privateEvent.data)
	}

	// Privacy changes what the API returns. Historical slots and events are retained.
	code, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/privacy", testToken, []byte(`{"private":false}`))
	if code != http.StatusOK {
		t.Fatalf("clear private status = %d", code)
	}
	after, err := relay.publicStatusPage(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if after.Private || !reflect.DeepEqual(after.CoreHistory, initialPage.CoreHistory) ||
		!reflect.DeepEqual(after.CardiacSleep, initialPage.CardiacSleep) || !reflect.DeepEqual(after.Incidents, initialPage.Incidents) {
		t.Fatalf("history or incidents changed after toggling privacy: %v", after.Incidents)
	}
}

func TestAutoIncidentGenerationDisabledForSleepLifecycle(t *testing.T) {
	ctx := context.Background()
	start := statusBucketStart(publicBase) + statusBucketMS
	now := start + 2*statusBucketMS + statusSlotSettleMS
	relay, store := publicRelay(t, &now)
	insertSleepStageSample(t, store, 1, "sleep-session", "awake", start-statusBucketMS, start-statusBucketMS, 1)
	seq := int64(2)
	for at := start; at < start+35*60*1000; at += 30_000 {
		insertSleepStageSample(t, store, seq, "sleep-session", "deep", at, at, seq)
		seq++
	}

	page, err := relay.publicStatusPage(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(page.Incidents) != 0 {
		t.Fatalf("automatic sleep incident generated: %+v", page.Incidents)
	}
	wake := start + 25*statusHourMS
	now = wake + statusBucketMS + statusSlotSettleMS
	insertSleepStageSample(t, store, seq, "sleep-session", "", wake, wake, seq)
	page, err = relay.publicStatusPage(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(page.Incidents) != 0 {
		t.Fatalf("automatic wake incident generated: %+v", page.Incidents)
	}
}
