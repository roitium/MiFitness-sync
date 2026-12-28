package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

func openTestStore(t *testing.T) *Store {
	t.Helper()
	store, err := OpenStore(filepath.Join(t.TempDir(), "relay-test.db"))
	if err != nil {
		t.Fatalf("OpenStore: %v", err)
	}
	t.Cleanup(func() { _ = store.Close() })
	return store
}

func field(value any, ts int64) FieldValue {
	return FieldValue{Value: value, Source: "test", SourceTS: ts}
}

func applyTest(t *testing.T, store *Store, msg *UplinkMessage, now int64) *ApplyOutcome {
	t.Helper()
	out, err := store.Apply(context.Background(), msg, now)
	if err != nil {
		t.Fatalf("Apply(%s seq=%d): %v", msg.Type, msg.Seq, err)
	}
	return out
}

func TestOpenStoreSeedsSingleDeviceSingletonAndPersists(t *testing.T) {
	path := filepath.Join(t.TempDir(), "single.db")
	s, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	var infoRows, latestRows, recent int
	if err := s.db.QueryRow(`SELECT COUNT(*) FROM device_info`).Scan(&infoRows); err != nil {
		t.Fatal(err)
	}
	if err := s.db.QueryRow(`SELECT COUNT(*) FROM device_latest`).Scan(&latestRows); err != nil {
		t.Fatal(err)
	}
	if err := s.db.QueryRow(`SELECT COUNT(*) FROM sqlite_master WHERE type IN ('table','index') AND name IN ('relay_clients','participants','messages','conversations','latest_metrics')`).Scan(&recent); err != nil {
		t.Fatal(err)
	}
	if infoRows != 1 || latestRows != 1 {
		t.Fatalf("want singleton rows, got device_info=%d device_latest=%d", infoRows, latestRows)
	}
	if recent != 0 {
		t.Fatalf("unexpected unrelated runtime tables/indexes: %d", recent)
	}
	applyTest(t, s, &UplinkMessage{
		Type: "snapshot", SessionID: "sess", Seq: 1, SourceTS: 100,
		Device: &DeviceMeta{DisplayName: "Band 10", Model: "C905"},
		State:  map[string]FieldValue{"worn": field(true, 100)},
	}, 5000)
	if err := s.Close(); err != nil {
		t.Fatal(err)
	}

	reopened, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	defer reopened.Close()
	rec, err := reopened.GetLatest(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if rec.Version != 1 || rec.SessionID != "sess" || rec.Device.DisplayName != "Band 10" {
		t.Fatalf("unexpected persisted latest: %+v", rec)
	}
	if got := rec.State["worn"].Value; got != true {
		t.Fatalf("worn = %#v", got)
	}
	if err := reopened.db.QueryRow(`SELECT COUNT(*) FROM device_info`).Scan(&infoRows); err != nil || infoRows != 1 {
		t.Fatalf("device_info after reopen = %d err=%v", infoRows, err)
	}
}

func TestFutureSourceTimestampsAreClampedAndDirtyLatestRecovers(t *testing.T) {
	s := openTestStore(t)
	ctx := context.Background()
	now := int64(1_800_000_000_000)

	applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-future", Seq: 1, SourceTS: now,
		Metrics: map[string]FieldValue{"hr_bpm": field(80, now)},
	}, now)

	// A watch RTC that is +4h ahead must not put future timestamps into latest/history.
	futureTS := now + 4*60*60*1000
	clientObserved := now + 1200
	out := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-future", Seq: 2, SourceTS: clientObserved,
		Metrics: map[string]FieldValue{
			"hr_bpm": {
				Value: 90, Source: "android", SourceTS: futureTS,
				ClientObservedAt: clientObserved,
			},
		},
	}, now+1100)
	hr := out.Latest.Metrics["hr_bpm"]
	if !isNum(hr.Value, 90.0) || hr.SourceTS != clientObserved || hr.ChangedAt != clientObserved {
		t.Fatalf("future source_ts not clamped: %+v", hr)
	}
	if out.Latest.Timing.SourceTS != clientObserved {
		t.Fatalf("timing source_ts = %d, want %d", out.Latest.Timing.SourceTS, clientObserved)
	}

	history, err := s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "hr_bpm"})
	if err != nil {
		t.Fatal(err)
	}
	if len(history.Items) != 2 || history.Items[0].SourceTS != clientObserved {
		t.Fatalf("history source_ts not clamped: %+v", history.Items)
	}

	// Simulate a legacy polluted latest row whose source_ts is hours in the future.
	rec, err := s.GetLatest(ctx)
	if err != nil {
		t.Fatal(err)
	}
	dirtyTS := now + 6*60*60*1000
	rec.Metrics["hr_bpm"] = FieldValue{
		Value: 88, Source: "android", SourceTS: dirtyTS,
		ClientObservedAt: now + 1500, ObservedAt: now + 1500,
		ChangedAt: dirtyTS - 60*1000,
	}
	raw, err := json.Marshal(rec.Metrics)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.db.ExecContext(ctx, `UPDATE device_latest SET metrics_json = ? WHERE id = 1`, string(raw)); err != nil {
		t.Fatal(err)
	}

	correctedTS := now + 2000
	recovered := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-future", Seq: 3, SourceTS: correctedTS,
		Metrics: map[string]FieldValue{"hr_bpm": field(95, correctedTS)},
	}, now+2100)
	hr = recovered.Latest.Metrics["hr_bpm"]
	if !isNum(hr.Value, 95.0) || hr.SourceTS != correctedTS || hr.ChangedAt != correctedTS {
		t.Fatalf("dirty future latest did not recover: %+v", hr)
	}
	if recovered.Latest.LastSourceTS != correctedTS {
		t.Fatalf("last_source_ts = %d, want %d", recovered.Latest.LastSourceTS, correctedTS)
	}
}

func TestSnapshotIdempotencyUpdateOrderingStaleAndKeepalive(t *testing.T) {
	s := openTestStore(t)
	ctx := context.Background()

	// Snapshot creates latest + one baseline sample per field.
	out := applyTest(t, s, &UplinkMessage{
		Type: "snapshot", SessionID: "sess-1", Seq: 1, SourceTS: 1000,
		Device: &DeviceMeta{DisplayName: "Mi Band", Firmware: "1.0"},
		State: map[string]FieldValue{
			"worn":     field(true, 1000),
			"activity": field("walking", 1000),
		},
		Metrics: map[string]FieldValue{
			"hr_bpm": field(72, 1000),
		},
	}, 5000)
	if out.Latest.Version != 1 || !out.Changed || !out.VersionBumped {
		t.Fatalf("after snapshot: version=%d changed=%v bumped=%v", out.Latest.Version, out.Changed, out.VersionBumped)
	}
	hr := out.Latest.Metrics["hr_bpm"]
	if n, ok := toFloat(hr.Value); !ok || n != 72.0 || hr.ObservedAt != 5000 || hr.ChangedAt != 1000 || hr.Stale {
		t.Fatalf("hr metadata: %+v", hr)
	}
	if out.Latest.Device.DisplayName != "Mi Band" || out.Latest.Device.Firmware != "1.0" || out.Latest.Device.LastSeenAt != 5000 {
		t.Fatalf("device: %+v", out.Latest.Device)
	}
	if out.Latest.Device.CreatedAt == 0 {
		t.Fatal("device created_at should be seeded")
	}

	// Replaying the exact same snapshot is idempotent: no version bump, no new history.
	dup := applyTest(t, s, &UplinkMessage{
		Type: "snapshot", SessionID: "sess-1", Seq: 1, SourceTS: 1000,
		Device: &DeviceMeta{DisplayName: "Mi Band", Firmware: "1.0"},
		State: map[string]FieldValue{
			"worn":     field(true, 1000),
			"activity": field("walking", 1000),
		},
		Metrics: map[string]FieldValue{"hr_bpm": field(72, 1000)},
	}, 6000)
	if dup.Latest.Version != 1 || dup.VersionBumped {
		t.Fatalf("duplicate snapshot bumped version: %d", dup.Latest.Version)
	}
	if dup.Latest.LastSeenAt != 6000 || dup.Latest.Metrics["hr_bpm"].ObservedAt != 5000 {
		t.Fatalf("duplicate refreshed unexpected timestamps: seen=%d hr=%+v", dup.Latest.LastSeenAt, dup.Latest.Metrics["hr_bpm"])
	}
	history, err := s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "hr_bpm"})
	if err != nil {
		t.Fatal(err)
	}
	if len(history.Items) != 1 {
		t.Fatalf("duplicate snapshot appended history: %d", len(history.Items))
	}

	// Update with newer source_ts changes value and appends one sample.
	up := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 2, SourceTS: 2000,
		Metrics: map[string]FieldValue{"hr_bpm": field(75, 2000)},
	}, 7000)
	if up.Latest.Version != 2 || !isNum(up.Latest.Metrics["hr_bpm"].Value, 75.0) {
		t.Fatalf("after update: %+v", up.Latest)
	}
	if up.Latest.Metrics["hr_bpm"].ChangedAt != 2000 || up.Latest.Metrics["hr_bpm"].ObservedAt != 7000 {
		t.Fatalf("update metadata: %+v", up.Latest.Metrics["hr_bpm"])
	}

	// Out-of-order older update must not overwrite latest or roll back last_source_ts.
	old := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 3, SourceTS: 1500,
		Metrics: map[string]FieldValue{"hr_bpm": field(80, 1500)},
	}, 7500)
	if old.Latest.Version != 2 || !isNum(old.Latest.Metrics["hr_bpm"].Value, 75.0) {
		t.Fatalf("older update overwrote latest: %+v", old.Latest.Metrics["hr_bpm"])
	}
	if old.Latest.LastSourceTS != 2000 {
		t.Fatalf("last_source_ts rolled back to %d", old.Latest.LastSourceTS)
	}

	// Update with same source_ts but a different value is allowed and appends history.
	sameTS := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 4, SourceTS: 2000,
		Metrics: map[string]FieldValue{"hr_bpm": field(78, 2000)},
	}, 7600)
	if sameTS.Latest.Version != 3 || !isNum(sameTS.Latest.Metrics["hr_bpm"].Value, 78.0) {
		t.Fatalf("same-ts newer seq not applied: %+v", sameTS.Latest.Metrics["hr_bpm"])
	}

	// Update with an unchanged value refreshes source_ts/observed_at (so latest changed -> version bump)
	// but must not append duplicate history.
	unchanged := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 5, SourceTS: 2100,
		Metrics: map[string]FieldValue{"hr_bpm": field(78, 2100)},
	}, 7700)
	if unchanged.Latest.Version != 4 || !unchanged.VersionBumped {
		t.Fatalf("unchanged update version = %d bumped=%v", unchanged.Latest.Version, unchanged.VersionBumped)
	}
	hr = unchanged.Latest.Metrics["hr_bpm"]
	if hr.SourceTS != 2100 || hr.ChangedAt != 2000 || hr.ObservedAt != 7700 || !isNum(hr.Value, 78.0) {
		t.Fatalf("unchanged update metadata: %+v", hr)
	}
	history, _ = s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "hr_bpm"})
	if len(history.Items) != 3 { // 72 baseline, 75, 78
		t.Fatalf("want 3 hr samples, got %d", len(history.Items))
	}

	// Stale field missing from latest: creates a stale entry, does not write history.
	staleNew := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 6, SourceTS: 2200,
		State: map[string]FieldValue{
			"cadence_spm": {Value: 120, Source: "test", SourceTS: 2200, Stale: true},
		},
	}, 7800)
	if staleNew.Latest.Version != 5 || !staleNew.Latest.State["cadence_spm"].Stale {
		t.Fatalf("stale missing field: %+v", staleNew.Latest)
	}
	histCadence, _ := s.QueryHistory(ctx, HistoryFilter{Kind: "state", Name: "cadence_spm"})
	if len(histCadence.Items) != 0 {
		t.Fatalf("stale field wrote history: %d", len(histCadence.Items))
	}

	// Non-stale replaces stale and appends.
	revive := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 7, SourceTS: 2300,
		State: map[string]FieldValue{"cadence_spm": field(125, 2300)},
	}, 7900)
	if revive.Latest.Version != 6 || revive.Latest.State["cadence_spm"].Stale || !isNum(revive.Latest.State["cadence_spm"].Value, 125.0) {
		t.Fatalf("revive stale field: %+v", revive.Latest.State["cadence_spm"])
	}
	histCadence, _ = s.QueryHistory(ctx, HistoryFilter{Kind: "state", Name: "cadence_spm"})
	if len(histCadence.Items) != 1 {
		t.Fatalf("revived sample count = %d", len(histCadence.Items))
	}

	// Stale never overwrites an existing non-stale field and does not bump version.
	staleExisting := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "sess-1", Seq: 8, SourceTS: 2400,
		State: map[string]FieldValue{
			"cadence_spm": {Value: 999, Source: "test", SourceTS: 2400, Stale: true},
		},
	}, 8000)
	if staleExisting.Latest.Version != 6 || !isNum(staleExisting.Latest.State["cadence_spm"].Value, 125.0) || staleExisting.Latest.State["cadence_spm"].Stale {
		t.Fatalf("stale overwrote existing: %+v", staleExisting.Latest.State["cadence_spm"])
	}

	// Keepalive with no field list refreshes observed_at of all currently valid fields.
	ka := applyTest(t, s, &UplinkMessage{Type: "keepalive", SessionID: "sess-1"}, 9000)
	if ka.Latest.Version != 7 {
		t.Fatalf("keepalive version = %d", ka.Latest.Version)
	}
	for name, fv := range ka.Latest.State {
		if fv.Stale {
			t.Fatalf("%s should not be stale", name)
		}
		if fv.ObservedAt != 9000 {
			t.Fatalf("%s observed_at = %d", name, fv.ObservedAt)
		}
	}
	if ka.Latest.Metrics["hr_bpm"].ObservedAt != 9000 {
		t.Fatalf("keepalive didn't refresh hr: %+v", ka.Latest.Metrics["hr_bpm"])
	}
	// Keepalive with explicit field list only refreshes the specified valid fields.
	ka2 := applyTest(t, s, &UplinkMessage{
		Type: "keepalive", SessionID: "sess-1",
		Metrics: map[string]FieldValue{"hr_bpm": {SourceTS: 9100}},
	}, 9100)
	if ka2.Latest.Metrics["hr_bpm"].ObservedAt != 9100 || ka2.Latest.State["worn"].ObservedAt != 9000 {
		t.Fatalf("selective keepalive wrong: hr=%d worn=%d", ka2.Latest.Metrics["hr_bpm"].ObservedAt, ka2.Latest.State["worn"].ObservedAt)
	}

	// Event: latest JSON data stored once, duplicate event ignored.
	ev := &UplinkMessage{
		Type: "event", SessionID: "sess-1", Seq: 10, SourceTS: 3000,
		Name: "record_progress", Data: []byte(`{"state":"capturing","bytes":123}`), Source: "kairo_probe",
	}
	evOut := applyTest(t, s, ev, 9500)
	if evOut.Event == nil {
		t.Fatal("event was not inserted")
	}
	evDup := applyTest(t, s, ev, 9600)
	if evDup.Event != nil {
		t.Fatal("duplicate event inserted twice")
	}
	evHistory, err := s.QueryHistory(ctx, HistoryFilter{Kind: "event", Name: "record_progress"})
	if err != nil {
		t.Fatal(err)
	}
	if len(evHistory.Items) != 1 {
		t.Fatalf("event count = %d", len(evHistory.Items))
	}
	data, ok := evHistory.Items[0].Value.(map[string]any)
	if !ok || data["state"] != "capturing" {
		t.Fatalf("event data = %#v (%T)", evHistory.Items[0].Value, evHistory.Items[0].Value)
	}

	// cmd_ack does not touch metrics or history, only seen timestamps.
	ackOK := true
	cmdOut := applyTest(t, s, &UplinkMessage{
		Type: "cmd_ack", SessionID: "sess-1", CmdID: "cmd-1", OK: &ackOK, RTTMs: ptr(42),
	}, 10000)
	if cmdOut.Latest.Version != 8 || cmdOut.Latest.LastSeenAt != 10000 {
		t.Fatalf("cmd_ack changed wrong things: %+v", cmdOut.Latest)
	}
}

func ptr(v int64) *int64 { return &v }

func isNum(v any, want float64) bool {
	n, ok := toFloat(v)
	return ok && n == want
}

func TestHistoryCursorPagination(t *testing.T) {
	s := openTestStore(t)
	ctx := context.Background()
	for i := 1; i <= 6; i++ {
		applyTest(t, s, &UplinkMessage{
			Type: "update", SessionID: "pag", Seq: int64(i), SourceTS: int64(1000 + i),
			Metrics: map[string]FieldValue{"hr_bpm": field(60+i, int64(1000+i))},
		}, int64(5000+i))
	}
	// Add a same-source-ts point with a higher id to exercise (source_ts, id) cursor.
	applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "pag", Seq: 7, SourceTS: 1006,
		Metrics: map[string]FieldValue{"hr_bpm": field(70, 1006)},
	}, 5100)

	page1, err := s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "hr_bpm", Limit: 3})
	if err != nil {
		t.Fatal(err)
	}
	if len(page1.Items) != 3 || page1.NextCursor == "" {
		t.Fatalf("page1 len=%d cursor=%q", len(page1.Items), page1.NextCursor)
	}
	parseCursor := func(cursor string) (int64, int64) {
		parts := strings.SplitN(cursor, ":", 2)
		if len(parts) != 2 {
			t.Fatalf("bad cursor %q", cursor)
		}
		ts, err1 := strconv.ParseInt(parts[0], 10, 64)
		id, err2 := strconv.ParseInt(parts[1], 10, 64)
		if err1 != nil || err2 != nil {
			t.Fatalf("bad cursor %q: %v %v", cursor, err1, err2)
		}
		return ts, id
	}
	seen := append([]Sample{}, page1.Items...)
	curTS, curID := parseCursor(page1.NextCursor)
	for {
		page, err := s.QueryHistory(ctx, HistoryFilter{
			Kind: "metric", Name: "hr_bpm", Limit: 3,
			HasCursor: true, CursorTS: curTS, CursorID: curID,
		})
		if err != nil {
			t.Fatal(err)
		}
		if len(page.Items) == 0 {
			break
		}
		seen = append(seen, page.Items...)
		if page.NextCursor == "" {
			break
		}
		curTS, curID = parseCursor(page.NextCursor)
	}
	if len(seen) != 7 {
		t.Fatalf("paginated samples = %d, want 7", len(seen))
	}
	for i := 1; i < len(seen); i++ {
		if seen[i].SourceTS > seen[i-1].SourceTS || (seen[i].SourceTS == seen[i-1].SourceTS && seen[i].ID >= seen[i-1].ID) {
			t.Fatalf("not strictly descending: %+v then %+v", seen[i-1], seen[i])
		}
	}
	// Filters from/to.
	filtered, err := s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "hr_bpm", From: 1002, To: 1004})
	if err != nil {
		t.Fatal(err)
	}
	if len(filtered.Items) != 3 {
		t.Fatalf("from/to filtered = %d", len(filtered.Items))
	}
}

func TestMigrationV3RenamesStandHoursToStandCount(t *testing.T) {
	path := filepath.Join(t.TempDir(), "legacy-v2.db")
	db, err := sql.Open("sqlite", path)
	if err != nil {
		t.Fatal(err)
	}
	for _, stmt := range []string{migrationV1, migrationV2} {
		if _, err := db.Exec(stmt); err != nil {
			t.Fatalf("legacy schema: %v", err)
		}
	}
	if _, err := db.Exec(`INSERT INTO schema_migrations (version, applied_at, description) VALUES (1, 1, 'v1'), (2, 2, 'v2')`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(`INSERT INTO daily_summary_snapshots (local_date, stand_hours, source_ts, received_at) VALUES ('2026-12-21', 7, 100, 200)`); err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}

	s, err := OpenStore(path)
	if err != nil {
		t.Fatalf("OpenStore legacy: %v", err)
	}
	defer s.Close()
	var version int
	if err := s.db.QueryRow(`SELECT MAX(version) FROM schema_migrations`).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != 12 {
		t.Fatalf("schema version = %d, want 12", version)
	}
	for table, column := range map[string]string{"device_latest": "timing_json", "samples": "client_observed_at"} {
		rows, err := s.db.Query("PRAGMA table_info(" + table + ")")
		if err != nil {
			t.Fatal(err)
		}
		found := false
		for rows.Next() {
			var cid int
			var name, colType string
			var notNull, pk int
			var dflt any
			if err := rows.Scan(&cid, &name, &colType, &notNull, &dflt, &pk); err != nil {
				rows.Close()
				t.Fatal(err)
			}
			if name == column {
				found = true
			}
		}
		rows.Close()
		if !found {
			t.Fatalf("%s missing column %s after migration", table, column)
		}
	}
	rows, err := s.db.Query(`PRAGMA table_info(daily_summary_snapshots)`)
	if err != nil {
		t.Fatal(err)
	}
	var columns []string
	for rows.Next() {
		var cid int
		var name, colType string
		var notNull, pk int
		var dflt any
		if err := rows.Scan(&cid, &name, &colType, &notNull, &dflt, &pk); err != nil {
			rows.Close()
			t.Fatal(err)
		}
		columns = append(columns, name)
	}
	rows.Close()
	if strings.Contains(strings.Join(columns, ","), "stand_hours") || !strings.Contains(strings.Join(columns, ","), "stand_count") {
		t.Fatalf("columns after migration = %v", columns)
	}
	items, err := s.QueryDaily(context.Background(), DailyFilter{LocalDate: "2026-12-21"})
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 1 || items[0].StandCount == nil || *items[0].StandCount != 7 {
		t.Fatalf("migrated daily summary = %+v", items)
	}
}

func TestDailySummarySnapshotsAndLatestSelection(t *testing.T) {
	s := openTestStore(t)
	ctx := context.Background()

	daily1 := map[string]any{
		"local_date":       "2026-12-21",
		"tz_offset_min":    480,
		"steps":            1000,
		"distance_m":       800.5,
		"calories_kcal":    55.0,
		"hr_max_today":     125,
		"hr_resting_today": 60,
		"source_ts":        5000,
	}
	out1 := applyTest(t, s, &UplinkMessage{
		Type: "snapshot", SessionID: "day", Seq: 1, SourceTS: 5000,
		Metrics: map[string]FieldValue{"daily_summary": field(daily1, 5000)},
	}, 6000)
	if out1.Latest.Version != 1 {
		t.Fatalf("daily snapshot version = %d", out1.Latest.Version)
	}
	if _, ok := out1.Latest.Metrics["daily_summary"]; !ok {
		t.Fatalf("daily_summary missing from latest metrics: %+v", out1.Latest.Metrics)
	}
	// daily_summary is latest_only: never in samples table.
	hist, err := s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "daily_summary"})
	if err != nil {
		t.Fatal(err)
	}
	if len(hist.Items) != 0 {
		t.Fatalf("daily_summary written to samples: %d", len(hist.Items))
	}

	daily2 := map[string]any{
		"local_date": "2026-12-21", "steps": 2500, "distance_m": 1900.0,
		"calories_kcal": 120.0, "exercise_minutes": 35, "stand_count": 6,
		"source_ts": 6200,
	}
	applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "day", Seq: 2, SourceTS: 6200,
		Metrics: map[string]FieldValue{"daily_summary": field(daily2, 6200)},
	}, 7000)

	// Replaying seq 2 must not append another snapshot.
	applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "day", Seq: 2, SourceTS: 6200,
		Metrics: map[string]FieldValue{"daily_summary": field(daily2, 6200)},
	}, 7100)

	all, err := s.QueryDaily(ctx, DailyFilter{LocalDate: "2026-12-21"})
	if err != nil {
		t.Fatal(err)
	}
	if len(all) != 2 {
		t.Fatalf("daily snapshots = %d, want 2", len(all))
	}
	if all[0].SourceTS != 6200 || all[1].SourceTS != 5000 {
		t.Fatalf("daily order wrong: %+v", all)
	}
	if all[0].Steps == nil || *all[0].Steps != 2500 || all[0].DistanceM == nil || *all[0].DistanceM != 1900.0 {
		t.Fatalf("daily latest values wrong: %+v", all[0])
	}
	if all[0].StandCount == nil || *all[0].StandCount != 6 {
		t.Fatalf("daily stand_count missing: %+v", all[0])
	}
	if all[0].HRMaxToday != nil {
		t.Fatalf("absent hr_max_today should be NULL, got %v", *all[0].HRMaxToday)
	}
	if all[1].HRRestingToday == nil || *all[1].HRRestingToday != 60 {
		t.Fatalf("first snapshot hr_resting_today missing: %+v", all[1])
	}

	latestOnly, err := s.QueryDaily(ctx, DailyFilter{LocalDate: "2026-12-21", LatestOnly: true})
	if err != nil {
		t.Fatal(err)
	}
	if len(latestOnly) != 1 || latestOnly[0].SourceTS != 6200 {
		t.Fatalf("latest_only = %+v", latestOnly)
	}

	// Another date appears in range query; latest_only returns one per date.
	daily3 := map[string]any{"local_date": "2026-12-20", "steps": 900, "source_ts": 4000}
	applyTest(t, s, &UplinkMessage{
		Type: "snapshot", SessionID: "day", Seq: 3, SourceTS: 4000,
		Metrics: map[string]FieldValue{"daily_summary": field(daily3, 4000)},
	}, 7200)
	rangeItems, err := s.QueryDaily(ctx, DailyFilter{FromDate: "2026-12-20", ToDate: "2026-12-21", LatestOnly: true})
	if err != nil {
		t.Fatal(err)
	}
	if len(rangeItems) != 2 || rangeItems[0].LocalDate != "2026-12-21" || rangeItems[1].LocalDate != "2026-12-20" {
		t.Fatalf("range latest_only = %+v", rangeItems)
	}
}

func TestTimingMetadataAndClientObservedAtPersistence(t *testing.T) {
	s := openTestStore(t)
	ctx := context.Background()

	out := applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "timing", Seq: 1, SourceTS: 1200,
		Metrics: map[string]FieldValue{
			"spo2_pct": {
				Value: 98, Source: "watch", SourceTS: 1000,
				ObservedAt: 1100, ClientObservedAt: 1200,
			},
		},
	}, 5000)
	field := out.Latest.Metrics["spo2_pct"]
	if field.ClientObservedAt != 1200 || field.ObservedAt != 5000 || field.SourceTS != 1000 {
		t.Fatalf("field timestamps = %+v", field)
	}
	if out.Timing.SourceTS != 1000 || out.Timing.ClientObservedAt != 1200 || out.Timing.ReceivedAt != 5000 {
		t.Fatalf("outcome timing = %+v", out.Timing)
	}
	if out.Timing.StoredAt < 5000 || out.Timing.ApplyMS < 0 {
		t.Fatalf("storage timing = %+v", out.Timing)
	}
	if out.Latest.Timing.ReceivedAt != 5000 || out.Latest.Timing.StoredAt == 0 {
		t.Fatalf("latest timing = %+v", out.Latest.Timing)
	}

	latest, err := s.GetLatest(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if latest.Timing.ReceivedAt != 5000 || latest.Timing.ClientObservedAt != 1200 || latest.Timing.SourceTS != 1000 {
		t.Fatalf("persisted timing = %+v", latest.Timing)
	}
	fullTiming := latest.Timing
	fullTiming.AckAt = 5010
	fullTiming.BroadcastAt = 5012
	if err := s.SaveTiming(ctx, fullTiming); err != nil {
		t.Fatal(err)
	}
	latest, err = s.GetLatest(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if latest.Timing.AckAt != 5010 || latest.Timing.BroadcastAt != 5012 {
		t.Fatalf("saved timing = %+v", latest.Timing)
	}

	// Legacy clients send observed_at only; preserve it as client_observed_at.
	out = applyTest(t, s, &UplinkMessage{
		Type: "update", SessionID: "timing", Seq: 2, SourceTS: 5600,
		Metrics: map[string]FieldValue{
			"hr_bpm": {Value: 70, Source: "phone", SourceTS: 5600, ObservedAt: 5600},
		},
	}, 6000)
	if got := out.Latest.Metrics["hr_bpm"].ClientObservedAt; got != 5600 {
		t.Fatalf("legacy observed_at -> client_observed_at = %d", got)
	}
	if out.Timing.ReceivedAt != 6000 || out.Timing.ClientObservedAt != 5600 {
		t.Fatalf("second timing = %+v", out.Timing)
	}

	hist, err := s.QueryHistory(ctx, HistoryFilter{Kind: "metric", Name: "spo2_pct"})
	if err != nil {
		t.Fatal(err)
	}
	if len(hist.Items) != 1 || hist.Items[0].ClientObservedAt != 1200 || hist.Items[0].ReceivedAt != 5000 {
		t.Fatalf("history timestamps = %+v", hist.Items)
	}

	// Keepalive keeps the persisted telemetry timing; its own Apply timing is separate.
	ka := applyTest(t, s, &UplinkMessage{
		Type: "keepalive", SessionID: "timing", Seq: 3,
		Metrics: map[string]FieldValue{"hr_bpm": {Value: 70, Source: "phone", SourceTS: 5600}},
	}, 7000)
	if ka.Timing.ReceivedAt != 7000 {
		t.Fatalf("keepalive timing = %+v", ka.Timing)
	}
	latest, err = s.GetLatest(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if latest.Timing.ReceivedAt != 6000 || latest.Timing.AckAt != 0 {
		t.Fatalf("keepalive overwrote telemetry timing = %+v", latest.Timing)
	}

	// Event timing falls back to the event source timestamp for both source/observed.
	ev := applyTest(t, s, &UplinkMessage{
		Type: "event", SessionID: "timing", Seq: 4, SourceTS: 8000,
		Name: "record_progress", Source: "probe", Data: []byte(`{"state":"capturing"}`),
	}, 8500)
	if ev.Timing.SourceTS != 8000 || ev.Timing.ClientObservedAt != 8000 || ev.Timing.ReceivedAt != 8500 {
		t.Fatalf("event timing = %+v", ev.Timing)
	}
	if ev.Event == nil || ev.Event.ClientObservedAt != 8000 {
		t.Fatalf("event sample = %+v", ev.Event)
	}
	latest, err = s.GetLatest(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if latest.Timing.ReceivedAt != 6000 || latest.Timing.SourceTS != 5600 {
		t.Fatalf("event overwrote telemetry timing = %+v", latest.Timing)
	}
}
