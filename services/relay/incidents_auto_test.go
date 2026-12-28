package main

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"testing"
)

func TestEditableIncidentPools(t *testing.T) {
	path := filepath.Join(t.TempDir(), "incidents.json")
	if err := os.WriteFile(path, []byte(`{"wake_high":{"titles":["好好醒了","早"],"bodies":["{score} 分"]}}`), 0600); err != nil {
		t.Fatal(err)
	}
	custom, err := loadIncidentTemplates(path)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(custom.HighLoad, defaultIncidentTemplates.HighLoad) {
		t.Fatal("partial override modified the defaults")
	}
	start := statusBucketStart(publicBase)
	wake := start + 3*statusHourMS
	now := wake + statusBucketMS + statusSlotSettleMS
	makeStage := func(at int64, stage string, active bool) publicSleepStageSample {
		body := fmt.Sprintf(`{"data":{"sessionId":"night","active":%t,"slotStartTs":%d,"stage":%q}}`, active, at, stage)
		return publicSleepStageSample{SourceTS: at, ValueText: body}
	}
	var samples []publicSleepStageSample
	for at := start; at < start+35*60*1000; at += 30_000 {
		samples = append(samples, makeStage(at, "light", true))
	}
	samples = append(samples,
		makeStage(start+statusHourMS, "awake", true),
		makeStage(start+statusHourMS+30_000, "light", true),
		makeStage(wake, "", false),
	)
	open := custom.sleepSessionEvents(samples[:len(samples)-1], nil, now, 0)
	if len(open) != 1 || open[0].Kind != "sleep_enter" || open[0].ResolvedAt != nil || len(open[0].Timeline) != 1 {
		t.Fatalf("expected one open sleep event without awake updates: %+v", open)
	}
	if open[0].StartedAt != start+35*60*1000-30_000 {
		t.Fatalf("sleep event leaked un-delayed onset: %+v", open[0])
	}
	for _, test := range []struct {
		score float64
		pool  incidentCopyPool
	}{{85, custom.WakeHigh}, {84, custom.WakeMedium}, {70, custom.WakeMedium}, {69, custom.WakeLow}} {
		events := custom.sleepSessionEvents(samples, []incidentSleepReport{{Start: start, End: wake, Score: &test.score}}, now, 0)
		if len(events) != 1 || events[0].Kind != "wake" || events[0].SourceKey != open[0].SourceKey ||
			len(events[0].Timeline) != 2 || events[0].Timeline[0] != open[0].Timeline[0] ||
			events[0].Timeline[1].At != wake+publicWakeDelayMS || events[0].ResolvedAt == nil || *events[0].ResolvedAt != wake+publicWakeDelayMS {
			t.Fatalf("unexpected sleep events: %+v", events)
		}
		title, text := test.pool.render(events[0].SourceKey, "{score}", strconv.Itoa(int(test.score)))
		if events[0].Title != open[0].Title || events[0].Timeline[1].Title != title || events[0].Timeline[1].Text != text {
			t.Fatalf("incorrect score tier %.0f: %+v", test.score, events[0])
		}
	}

	ctx := context.Background()
	store := openTestStore(t)
	unscored := custom.sleepSessionEvents(samples, nil, now, 0)
	score := 85.0
	scored := custom.sleepSessionEvents(samples, []incidentSleepReport{{Start: start, End: wake, Score: &score}}, now, 0)
	var id string
	for i, inputs := range [][]autoIncidentInput{open, unscored, scored, scored, open} {
		if err := store.upsertAutoIncidents(ctx, inputs, start+int64(i)); err != nil {
			t.Fatal(err)
		}
		rows, err := store.queryPublicIncidents(ctx, start, 10)
		if err != nil || len(rows) != 1 {
			t.Fatalf("step %d: rows = %+v, err = %v", i, rows, err)
		}
		if i == 0 {
			id = rows[0].ID
		}
		if rows[0].ID != id || (i >= 2 && (len(rows[0].Timeline) != 2 ||
			rows[0].Timeline[1] != scored[0].Timeline[1] || rows[0].UpdatedAt != start+2)) {
			t.Fatalf("step %d: unexpected persisted event %+v", i, rows[0])
		}
	}
	if _, err := decodeIncidentTemplates([]byte(`{"wake_high":{"bodies":["{hr}"]}}`), custom); err == nil {
		t.Fatal("invalid placeholder accepted")
	}
}

func TestMigrationRemovesMidSleepAwakenings(t *testing.T) {
	ctx := context.Background()
	path := filepath.Join(t.TempDir(), "relay.db")
	store, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	timeline := []incidentUpdate{
		{At: statusHourMS, Title: "该睡觉了", Text: "晚安"},
		{At: 2 * statusHourMS, Title: "中途清醒", Text: "曾短暂清醒，随后继续睡眠。"},
		{At: 3 * statusHourMS, Title: "中途清醒", Text: "曾短暂清醒，随后继续睡眠。"},
		{At: 4 * statusHourMS, Title: "醒了", Text: "90 分"},
	}
	data, err := json.Marshal(timeline)
	if err != nil {
		t.Fatal(err)
	}
	insert := `INSERT INTO public_incidents
		(id, component, kind, title, summary, started_at, resolved_at, source, status, source_key, created_at, updated_at, timeline_json)
		VALUES (?, 'consciousness', 'wake', ?, ?, ?, ?, ?, ?, ?, 1, 1, ?)`
	if _, err := store.db.ExecContext(ctx, insert,
		"inc_auto_sleep", "醒了", incidentTimelineSummary(timeline), statusHourMS, 4*statusHourMS,
		"auto", "resolved", "auto:v2:sleep_session:night", string(data)); err != nil {
		t.Fatal(err)
	}
	if _, err := store.db.ExecContext(ctx, insert,
		"inc_manual_sleep", "手动睡眠", incidentTimelineSummary(timeline), statusHourMS, 4*statusHourMS,
		"manual", "resolved", nil, string(data)); err != nil {
		t.Fatal(err)
	}
	if _, err := store.db.ExecContext(ctx, `DELETE FROM schema_migrations WHERE version >= 11`); err != nil {
		t.Fatal(err)
	}
	if err := store.Close(); err != nil {
		t.Fatal(err)
	}

	store, err = OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	defer store.Close()
	var summary, raw string
	if err := store.db.QueryRowContext(ctx,
		`SELECT summary, timeline_json FROM public_incidents WHERE id = 'inc_auto_sleep'`).Scan(&summary, &raw); err != nil {
		t.Fatal(err)
	}
	var cleaned []incidentUpdate
	if err := json.Unmarshal([]byte(raw), &cleaned); err != nil {
		t.Fatal(err)
	}
	want := []incidentUpdate{timeline[0], timeline[3]}
	if !reflect.DeepEqual(cleaned, want) || summary != incidentTimelineSummary(want) {
		t.Fatalf("cleaned auto sleep incident = %+v, summary = %q", cleaned, summary)
	}
	var manualRaw string
	if err := store.db.QueryRowContext(ctx,
		`SELECT timeline_json FROM public_incidents WHERE id = 'inc_manual_sleep'`).Scan(&manualRaw); err != nil {
		t.Fatal(err)
	}
	var manual []incidentUpdate
	if err := json.Unmarshal([]byte(manualRaw), &manual); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(manual, timeline) {
		t.Fatalf("manual incident changed: %+v", manual)
	}
}

func TestCardiacIncidentKeepsIDWhenRecovered(t *testing.T) {
	ctx := context.Background()
	store := openTestStore(t)
	start := publicBase
	samples := []publicHRSample{{start, 101}, {start + 300000, 106}, {start + 600000, 110}}
	if events := defaultIncidentTemplates.cardiacEvents(samples, 0); len(events) != 0 {
		t.Fatalf("high load appeared too early: %+v", events)
	}
	samples = append(samples, publicHRSample{start + highLoadMS, 113})
	open := defaultIncidentTemplates.cardiacEvents(samples, 0)
	if len(open) != 1 || open[0].ResolvedAt != nil || !strings.Contains(open[0].Timeline[0].Text, "115") {
		t.Fatalf("expected a single open high load event: %+v", open)
	}
	if err := store.upsertAutoIncidents(ctx, open, start); err != nil {
		t.Fatal(err)
	}
	initial, err := store.queryPublicIncidents(ctx, start, 10)
	if err != nil || len(initial) != 1 {
		t.Fatalf("initial events: %v %v", initial, err)
	}
	samples = append(samples, publicHRSample{start + highLoadMS + 500, 149}, publicHRSample{start + highLoadMS + 1000, 94}, publicHRSample{start + highLoadMS + 1000 + hrRecoveryMS, 90})
	resolved := defaultIncidentTemplates.cardiacEvents(samples, 0)
	wantTitle, _ := defaultIncidentTemplates.HighLoadRecovered.render(open[0].SourceKey, "", "")
	if len(resolved) != 1 || resolved[0].ResolvedAt == nil || resolved[0].Title != open[0].Title ||
		len(resolved[0].Timeline) != 2 || resolved[0].Timeline[1].Title != wantTitle || resolved[0].Timeline[1].At != *resolved[0].ResolvedAt {
		t.Fatalf("recovered event = %+v", resolved)
	}
	if err := store.upsertAutoIncidents(ctx, resolved, start+statusHourMS); err != nil {
		t.Fatal(err)
	}
	updated, err := store.queryPublicIncidents(ctx, start, 10)
	if err != nil || len(updated) != 1 || updated[0].ID != initial[0].ID || updated[0].Status != "resolved" ||
		len(updated[0].Timeline) != 2 || updated[0].Timeline[0] != initial[0].Timeline[0] {
		t.Fatalf("recovery did not update the same incident: %+v %v", updated, err)
	}
}

func TestAutomaticSignalEvents(t *testing.T) {
	start := publicBase
	next := start + 25*statusHourMS
	observed := map[int64]observedStatusBucket{start: {start, start}}
	if events := defaultIncidentTemplates.signalEvents(observed, start+signalLostMS, 0); len(events) != 0 {
		t.Fatalf("disconnection appeared before its threshold: %+v", events)
	}
	lost := defaultIncidentTemplates.signalEvents(observed, start+2*statusHourMS, 0)
	if len(lost) != 1 || lost[0].Kind != "disconnected" || lost[0].ResolvedAt != nil ||
		len(lost[0].Timeline) != 2 || lost[0].Timeline[0].At != start || lost[0].Timeline[1].At != start+signalLostMS {
		t.Fatalf("unexpected disconnection: %+v", lost)
	}
	open := defaultIncidentTemplates.signalEvents(observed, next, 0)
	if len(open) != 1 || open[0].Kind != "unresponsive" || open[0].ResolvedAt != nil ||
		open[0].SourceKey != lost[0].SourceKey || open[0].Title != lost[0].Title || len(open[0].Timeline) != 3 ||
		open[0].Timeline[2].At != start+unresponsiveMS || !strings.Contains(open[0].Timeline[2].Text, "24") {
		t.Fatalf("unexpected escalation: %+v", open)
	}
	observed[next] = observedStatusBucket{next, next}
	events := defaultIncidentTemplates.signalEvents(observed, next, 0)
	if len(events) != 1 || events[0].SourceKey != open[0].SourceKey || events[0].ResolvedAt == nil ||
		events[0].Kind != "reconnected" || events[0].Title != lost[0].Title || len(events[0].Timeline) != 4 ||
		events[0].Timeline[2] != open[0].Timeline[2] || events[0].Timeline[3].At != next ||
		!strings.Contains(events[0].Timeline[3].Text, "25.0") {
		t.Fatalf("unexpected reconnection: %+v", events)
	}
}

func TestBackfillIncidentTitlesKeepsPublishedUpdates(t *testing.T) {
	ctx := context.Background()
	store := openTestStore(t)
	start := publicBase
	resolved := start + 25*statusHourMS
	event := defaultIncidentTemplates.signalEvents(map[int64]observedStatusBucket{
		start: {start, start}, resolved: {resolved, resolved},
	}, resolved, 0)[0]
	legacy := event
	legacy.Timeline = make([]incidentUpdate, len(event.Timeline)-1)
	for i, update := range event.Timeline[1:] {
		legacy.Timeline[i] = incidentUpdate{At: update.At, Text: update.Text}
	}
	legacy.Timeline[0].Title = ""
	legacy.Title = "之前显示的重连标题"
	if err := store.upsertAutoIncidents(ctx, []autoIncidentInput{legacy}, start); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := store.backfillIncidentTitles(ctx, defaultIncidentTemplates); err != nil {
			t.Fatal(err)
		}
	}
	rows, err := store.queryPublicIncidents(ctx, start, 10)
	if err != nil || len(rows) != 1 {
		t.Fatalf("rows = %+v, err = %v", rows, err)
	}
	event.Timeline[3].Title = legacy.Title
	item := publicIncidentFromRow(rows[0])
	if rows[0].Title != event.Title || rows[0].Summary != legacy.timelineSummary() ||
		!reflect.DeepEqual(rows[0].Timeline, event.Timeline) ||
		item.Timeline[3].Title != legacy.Title || item.Timeline[3].At != resolved {
		t.Fatalf("unexpected backfilled event: %+v", rows[0])
	}
}

func TestSleepSessionReconcilesSplitCards(t *testing.T) {
	ctx := context.Background()
	store := openTestStore(t)
	start := statusBucketStart(publicBase)
	end := start + 7*statusHourMS
	makeSplit := func(from, to int64) autoIncidentInput {
		event := makeAutoIncident("sleep_enter", "consciousness", from, from, defaultIncidentTemplates.SleepEnter, "", "")
		event.Kind = "wake"
		event.ResolvedAt = &to
		event.addUpdate(to, defaultIncidentTemplates.WakeUnscored, "", "")
		return event
	}
	short := makeSplit(start+statusBucketMS, start+statusHourMS)
	main := makeSplit(start+2*statusHourMS, end)
	if err := store.upsertAutoIncidents(ctx, []autoIncidentInput{short, main}, end); err != nil {
		t.Fatal(err)
	}
	before, err := store.queryPublicIncidents(ctx, start, 10)
	if err != nil || len(before) != 2 {
		t.Fatalf("split incidents = %+v, err = %v", before, err)
	}
	merged := makeSplit(start, end)
	merged.SourceKey = "auto:v2:sleep_session:night"
	merged.SleepThrough = end
	for range 2 {
		if err := store.upsertAutoIncidents(ctx, []autoIncidentInput{merged}, end+statusHourMS); err != nil {
			t.Fatal(err)
		}
	}
	after, err := store.queryPublicIncidents(ctx, start, 10)
	if err != nil || len(after) != 1 || after[0].ID != before[0].ID || after[0].StartedAt != start {
		t.Fatalf("merged incidents = %+v, err = %v", after, err)
	}
}
