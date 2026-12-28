package main

import (
	"context"
	"path/filepath"
	"testing"
)

func TestObservedBucketsBackfillAndInsertTrigger(t *testing.T) {
	ctx := context.Background()
	path := filepath.Join(t.TempDir(), "relay.db")
	store, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	bucket := int64(1800000 * 100)
	bpm := 72.0
	insertRawSample(t, store, 1, "metric", "hr_bpm", "num", &bpm, nil, bucket+2*60*1000, false)
	insertRawSample(t, store, 2, "metric", "hr_bpm", "num", &bpm, nil, bucket+18*60*1000, false)
	insertRawSample(t, store, 3, "metric", "hr_bpm", "num", &bpm, nil, bucket+22*60*1000, true)

	// Simulate upgrading a v11 database that already has samples.
	if _, err := store.db.ExecContext(ctx, `DROP TRIGGER trg_samples_observed_bucket_ai`); err != nil {
		t.Fatal(err)
	}
	if _, err := store.db.ExecContext(ctx, `DROP TABLE public_observed_buckets`); err != nil {
		t.Fatal(err)
	}
	if _, err := store.db.ExecContext(ctx, `DELETE FROM schema_migrations WHERE version = 12`); err != nil {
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
	got, err := store.queryObservedStatusBuckets(ctx, bucket, bucket+statusBucketMS)
	if err != nil {
		t.Fatal(err)
	}
	observed, ok := got[bucket]
	if !ok || len(got) != 1 {
		t.Fatalf("backfilled observed buckets = %+v", got)
	}
	if observed.First != bucket+2*60*1000 || observed.Last != bucket+18*60*1000 {
		t.Fatalf("backfilled bucket = %+v", observed)
	}

	// New non-stale samples update the aggregate through the recreated trigger;
	// stale samples and other half-hour buckets remain separate.
	insertRawSample(t, store, 4, "metric", "hr_bpm", "num", &bpm, nil, bucket+26*60*1000, false)
	insertRawSample(t, store, 5, "metric", "hr_bpm", "num", &bpm, nil, bucket+20*60*1000, true)
	got, err = store.queryObservedStatusBuckets(ctx, bucket, bucket+2*statusBucketMS)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[bucket].First != observed.First || got[bucket].Last != bucket+26*60*1000 {
		t.Fatalf("trigger-updated observed buckets = %+v", got)
	}
}

func TestPublicCacheSkipsUnchangedRebuilds(t *testing.T) {
	ctx := context.Background()
	base := (publicBase / statusBucketMS) * statusBucketMS
	now := base + 15*60*1000
	relay, store := publicRelay(t, &now)
	relay.publicCacheMu.Lock()
	relay.publicCache = publicCache{}
	relay.publicCacheMu.Unlock()

	changed, err := relay.refreshPublicCache(ctx, false)
	if err != nil || !changed {
		t.Fatalf("cold refresh changed=%v err=%v", changed, err)
	}
	changed, err = relay.refreshPublicCache(ctx, false)
	if err != nil || changed {
		t.Fatalf("unchanged refresh changed=%v err=%v", changed, err)
	}

	// Forced mutation refresh always rebuilds and notifies.
	changed, err = relay.refreshPublicCache(ctx, true)
	if err != nil || !changed {
		t.Fatalf("forced refresh changed=%v err=%v", changed, err)
	}

	// A new sample invalidates the fingerprint even before the 5s ticker fires.
	insertHRSample(t, store, 1001, now-2*60*1000, 88, false)
	changed, err = relay.refreshPublicCache(ctx, false)
	if err != nil || !changed {
		t.Fatalf("sample refresh changed=%v err=%v", changed, err)
	}

	// The five-minute presentation bucket boundary also invalidates the cache.
	now += silemaBucketMS
	changed, err = relay.refreshPublicCache(ctx, false)
	if err != nil || !changed {
		t.Fatalf("time-bucket refresh changed=%v err=%v", changed, err)
	}
}

func TestSavePublicStatusRowsSkipsUnchangedUpdates(t *testing.T) {
	ctx := context.Background()
	store := openTestStore(t)
	bucket := int64(1800000 * 100)
	bpm := 80
	rows := []statusBucketRow{{
		BucketStart: bucket, Day: "2026-12-24", Status: "operational", Observed: true,
		Bpm: &bpm, SleepState: "unknown", GeneratedAt: 100,
	}}
	if err := store.savePublicStatusRows(ctx, rows, nil); err != nil {
		t.Fatal(err)
	}
	rows[0].GeneratedAt = 200
	if err := store.savePublicStatusRows(ctx, rows, nil); err != nil {
		t.Fatal(err)
	}
	var generated int64
	if err := store.db.QueryRowContext(ctx,
		`SELECT generated_at FROM public_status_buckets WHERE bucket_start = ?`, bucket).Scan(&generated); err != nil {
		t.Fatal(err)
	}
	if generated != 100 {
		t.Fatalf("unchanged bucket generated_at = %d, want 100", generated)
	}
	rows[0].Status = "high_load"
	if err := store.savePublicStatusRows(ctx, rows, nil); err != nil {
		t.Fatal(err)
	}
	if err := store.db.QueryRowContext(ctx,
		`SELECT generated_at, status FROM public_status_buckets WHERE bucket_start = ?`, bucket).
		Scan(&generated, new(string)); err != nil {
		t.Fatal(err)
	}
	if generated != 200 {
		t.Fatalf("changed bucket generated_at = %d, want 200", generated)
	}
}
