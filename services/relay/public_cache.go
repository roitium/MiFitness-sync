package main

import (
	"context"
	"encoding/json"
	"fmt"
	"log"
	"time"
)

// publicCache holds the exact JSON bytes last rendered by the background
// refresh worker. Public GET and SSE handlers only read this cache; they never
// run sleep resolution, incident rollups, or status row writes themselves.
type publicCache struct {
	valid       bool
	persisted   bool
	fingerprint string
	silemaJSON  []byte
	statusJSON  []byte
}

// publicCacheFingerprint is a cheap read-only invalidation key for data that
// can change public output. It lets cached reads refresh immediately after
// out-of-band database writes without recomputing on every unchanged request.
func (s *Relay) publicCacheFingerprint(ctx context.Context) (string, error) {
	var sampleMax, latestVersion, latestUpdated, latestSeen, latestSource int64
	var private, sleepUpdated, stateUpdated int64
	var sleepState string
	var incidentMaxRowID, incidentUpdated, incidentDeleted int64
	var snapshotMaxRowID int64
	var displayName string
	var infoSeen int64
	err := s.store.db.QueryRowContext(ctx, `
		SELECT
		  (SELECT COALESCE(MAX(id), 0) FROM samples),
		  (SELECT COALESCE(version, 0) FROM device_latest WHERE id = 1),
		  (SELECT COALESCE(updated_at, 0) FROM device_latest WHERE id = 1),
		  (SELECT COALESCE(last_seen_at, 0) FROM device_latest WHERE id = 1),
		  (SELECT COALESCE(last_source_ts, 0) FROM device_latest WHERE id = 1),
		  (SELECT COALESCE(private, 0) FROM silema_state WHERE id = 1),
		  (SELECT COALESCE(sleep_state, '') FROM silema_state WHERE id = 1),
		  (SELECT COALESCE(sleep_updated_at, 0) FROM silema_state WHERE id = 1),
		  (SELECT COALESCE(updated_at, 0) FROM silema_state WHERE id = 1),
		  (SELECT COALESCE(MAX(rowid), 0) FROM public_incidents),
		  (SELECT COALESCE(MAX(updated_at), 0) FROM public_incidents),
		  (SELECT COALESCE(MAX(deleted_at), 0) FROM public_incidents),
		  (SELECT COALESCE(MAX(rowid), 0) FROM daily_summary_snapshots),
		  (SELECT COALESCE(display_name, '') FROM device_info WHERE id = 1),
		  (SELECT COALESCE(last_seen_at, 0) FROM device_info WHERE id = 1)`).Scan(
		&sampleMax, &latestVersion, &latestUpdated, &latestSeen, &latestSource,
		&private, &sleepState, &sleepUpdated, &stateUpdated,
		&incidentMaxRowID, &incidentUpdated, &incidentDeleted,
		&snapshotMaxRowID, &displayName, &infoSeen,
	)
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%d|%d|%d:%d:%d:%d|%d:%s:%d:%d|%d:%d:%d|%d|%s:%d",
		roundToBucket(s.now()), sampleMax, latestVersion, latestUpdated, latestSeen, latestSource,
		private, sleepState, sleepUpdated, stateUpdated,
		incidentMaxRowID, incidentUpdated, incidentDeleted, snapshotMaxRowID, displayName, infoSeen), nil
}

func (s *Relay) refreshPublicCacheLocked(ctx context.Context, persist, force bool) (bool, error) {
	fingerprint, err := s.publicCacheFingerprint(ctx)
	if err != nil {
		return false, err
	}
	if persist && !force {
		s.publicCacheMu.RLock()
		unchanged := s.publicCache.valid && s.publicCache.persisted && s.publicCache.fingerprint == fingerprint
		s.publicCacheMu.RUnlock()
		if unchanged {
			return false, nil
		}
	}
	bucket := roundToBucket(s.now())
	legacy, err := s.publicStatusWithMode(ctx, persist)
	if err != nil {
		return false, err
	}
	page, err := s.buildPublicStatusPageWithMode(ctx, legacy, bucket, persist)
	if err != nil {
		return false, err
	}
	silemaJSON, err := json.Marshal(legacy)
	if err != nil {
		return false, err
	}
	statusJSON, err := json.Marshal(page)
	if err != nil {
		return false, err
	}
	s.publicCacheMu.Lock()
	s.publicCache = publicCache{
		valid: true, persisted: persist, fingerprint: fingerprint,
		silemaJSON: silemaJSON, statusJSON: statusJSON,
	}
	s.publicCacheMu.Unlock()
	return true, nil
}

func (s *Relay) refreshPublicCache(ctx context.Context, force bool) (bool, error) {
	s.publicRefreshMu.Lock()
	defer s.publicRefreshMu.Unlock()
	return s.refreshPublicCacheLocked(ctx, true, force)
}

func (s *Relay) cachedPublicPayload(ctx context.Context, statusPage bool) ([]byte, error) {
	read := func(fingerprint string) ([]byte, bool) {
		s.publicCacheMu.RLock()
		defer s.publicCacheMu.RUnlock()
		if !s.publicCache.valid || s.publicCache.fingerprint != fingerprint {
			return nil, false
		}
		if statusPage {
			return s.publicCache.statusJSON, true
		}
		return s.publicCache.silemaJSON, true
	}
	fingerprint, err := s.publicCacheFingerprint(ctx)
	if err != nil {
		return nil, err
	}
	if data, ok := read(fingerprint); ok {
		return data, nil
	}
	s.publicRefreshMu.Lock()
	defer s.publicRefreshMu.Unlock()
	fingerprint, err = s.publicCacheFingerprint(ctx)
	if err != nil {
		return nil, err
	}
	if data, ok := read(fingerprint); ok {
		return data, nil
	}
	// A public request may render a fresh read-only snapshot when inputs
	// changed, but it never writes status rows or auto incidents. The
	// background worker owns persistence and notification.
	if _, err := s.refreshPublicCacheLocked(ctx, false, true); err != nil {
		return nil, err
	}
	data, ok := read(s.publicCacheFingerprintValue())
	if !ok {
		return nil, fmt.Errorf("public cache unavailable after refresh")
	}
	return data, nil
}

func (s *Relay) publicCacheFingerprintValue() string {
	s.publicCacheMu.RLock()
	defer s.publicCacheMu.RUnlock()
	return s.publicCache.fingerprint
}

func (s *Relay) requestPublicRefresh() {
	select {
	case s.publicRefresh <- struct{}{}:
	default:
	}
}

func (s *Relay) refreshPublicCacheBackground() bool {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	changed, err := s.refreshPublicCache(ctx, false)
	if err != nil {
		log.Printf("public status refresh failed: %v", err)
		return false
	}
	return changed
}

func (s *Relay) publicRefreshLoop() {
	ticker := time.NewTicker(5 * time.Second)
	defer ticker.Stop()
	for {
		select {
		case <-s.publicRefresh:
			if s.refreshPublicCacheBackground() {
				s.notifyPublic()
			}
		case <-ticker.C:
			if s.refreshPublicCacheBackground() {
				s.notifyPublic()
			}
		}
	}
}

// refreshPublicAfterMutation keeps authenticated mutations deterministic for
// callers and SSE listeners while still doing no work in a public read handler.
func (s *Relay) refreshPublicAfterMutation(ctx context.Context) {
	changed, err := s.refreshPublicCache(ctx, true)
	if err != nil {
		log.Printf("public status mutation refresh failed: %v", err)
		return
	}
	if changed {
		s.notifyPublic()
	}
}
