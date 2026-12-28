package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"sort"
)

type incidentSleepReport struct {
	Start, End int64
	Score      *float64
}

type incidentSleepSession struct {
	slots map[int64]publicSleepSlot
	end   int64
}

func (t incidentTemplates) sleepSessionEvents(samples []publicSleepStageSample, reports []incidentSleepReport, now, cutoff int64) []autoIncidentInput {
	sessions := make(map[string]*incidentSleepSession)
	for _, sample := range samples {
		id, active, at, stage, observed, seq, ok := decodeSleepStageRecord([]byte(sample.ValueText), sample.SourceTS, sample.ID)
		if !ok || id == "" || observed > now {
			continue
		}
		session := sessions[id]
		if session == nil {
			session = &incidentSleepSession{slots: make(map[int64]publicSleepSlot)}
			sessions[id] = session
		}
		if active != nil && !*active {
			session.end = max(session.end, observed)
			continue
		}
		if at <= 0 || at > now || !(sleepStageIsAwake(stage) || sleepStageIsAsleep(stage)) {
			continue
		}
		slot := publicSleepSlot{SlotStartTS: at, ObservedTS: observed, ID: sample.ID, Sequence: seq, Stage: stage}
		old, exists := session.slots[at]
		if !exists || seq > old.Sequence || seq == old.Sequence &&
			(observed > old.ObservedTS || observed == old.ObservedTS && sample.ID > old.ID) {
			session.slots[at] = slot
		}
	}

	var events []autoIncidentInput
	for id, session := range sessions {
		slots := make([]publicSleepSlot, 0, len(session.slots))
		for _, slot := range session.slots {
			slots = append(slots, slot)
		}
		sort.Slice(slots, func(i, j int) bool { return slots[i].SlotStartTS < slots[j].SlotStartTS })
		var first, last int64
		for _, slot := range slots {
			if sleepStageIsAsleep(slot.Stage) {
				if first == 0 {
					first = slot.SlotStartTS
				}
				last = slot.SlotStartTS
			}
		}
		if first == 0 {
			continue
		}
		transitions := sessionSleepTransitions(slots, session.end)
		onset := int64(0)
		for _, transition := range transitions {
			if transition.State == "sleeping" {
				onset = transition.At
				break
			}
		}
		if onset <= 0 || publicSlotPhase(statusBucketStart(onset), now) != publicSlotFinal {
			continue
		}
		through := slots[len(slots)-1].SlotStartTS
		rawEnd := session.end
		if rawEnd <= first || rawEnd < through {
			rawEnd = 0
		}
		report := matchIncidentSleepReport(reports, first, last, through, rawEnd, now)
		if report != nil {
			rawEnd = report.End
		}
		if max(through, rawEnd) <= cutoff {
			continue
		}
		event := autoIncidentInput{
			Kind: "sleep_enter", Component: "consciousness", StartedAt: onset,
			SourceKey: "auto:v2:sleep_session:" + id, SleepThrough: max(through, rawEnd),
		}
		event.addUpdate(onset, t.SleepEnter, "", "")
		wakeAt := int64(0)
		if rawEnd > 0 {
			wakeAt = rawEnd + publicWakeDelayMS
		}
		if wakeAt > 0 && wakeAt <= now {
			event.Kind = "wake"
			event.ResolvedAt = &wakeAt
			var score float64
			hasScore := report != nil && report.Score != nil
			if hasScore {
				score = *report.Score
			}
			pool, value := t.wakeCopy(score, hasScore)
			event.addUpdate(wakeAt, pool, "{score}", value)
		}
		events = append(events, event)
	}
	sort.Slice(events, func(i, j int) bool { return events[i].StartedAt < events[j].StartedAt })
	return events
}

// Live stage sessions and final reports can use different IDs. Require their
// boundaries to agree, and leave the score unset when two reports both fit.
func matchIncidentSleepReport(reports []incidentSleepReport, first, last, through, closed, now int64) *incidentSleepReport {
	var matched *incidentSleepReport
	end := through
	if closed > 0 {
		end = closed
	}
	for i := range reports {
		report := &reports[i]
		if report.End > now || report.End <= first || last > report.End+60_000 ||
			absInt64(report.Start-first) > statusBucketMS || absInt64(report.End-end) > statusBucketMS {
			continue
		}
		if matched != nil {
			return nil
		}
		matched = report
	}
	return matched
}

func cleanupSleepIncidentAwakenings(ctx context.Context, tx *sql.Tx) error {
	rows, err := tx.QueryContext(ctx, `
		SELECT id, timeline_json FROM public_incidents
		WHERE source = 'auto' AND kind IN ('sleep_enter', 'wake') AND source_key LIKE 'auto:v2:sleep_%'`)
	if err != nil {
		return err
	}
	type change struct {
		id, summary, timeline string
	}
	var changes []change
	for rows.Next() {
		var id, raw string
		if err := rows.Scan(&id, &raw); err != nil {
			rows.Close()
			return err
		}
		var timeline []incidentUpdate
		if err := json.Unmarshal([]byte(raw), &timeline); err != nil {
			rows.Close()
			return fmt.Errorf("decode incident %s timeline: %w", id, err)
		}
		filtered := make([]incidentUpdate, 0, len(timeline))
		changed := false
		for _, update := range timeline {
			if update.Title == "中途清醒" || update.Text == "曾短暂清醒，随后继续睡眠。" {
				changed = true
				continue
			}
			filtered = append(filtered, update)
		}
		if !changed {
			continue
		}
		data, err := json.Marshal(filtered)
		if err != nil {
			rows.Close()
			return err
		}
		changes = append(changes, change{id: id, summary: incidentTimelineSummary(filtered), timeline: string(data)})
	}
	if err := rows.Close(); err != nil {
		return err
	}
	if err := rows.Err(); err != nil {
		return err
	}
	for _, c := range changes {
		if _, err := tx.ExecContext(ctx,
			`UPDATE public_incidents SET summary = ?, timeline_json = ? WHERE id = ?`,
			c.summary, c.timeline, c.id); err != nil {
			return err
		}
	}
	return nil
}

// Reuse the old card that covered the end of the sleep session and retire its
// fragments. The key change and timeline replacement commit together.
func reconcileLegacySleepIncidents(ctx context.Context, tx *sql.Tx, event autoIncidentInput, now int64) error {
	const legacyWindow = `source = 'auto' AND source_key LIKE 'auto:v2:sleep_enter:%'
		AND started_at BETWEEN ? AND ? AND (resolved_at IS NULL OR resolved_at <= ?)`
	from := event.StartedAt - statusBucketMS
	to := event.SleepThrough
	var id string
	err := tx.QueryRowContext(ctx, `
		SELECT id FROM public_incidents WHERE `+legacyWindow+`
		ORDER BY deleted_at = 0 DESC, resolved_at DESC, started_at DESC LIMIT 1`, from, to, to+statusBucketMS).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return nil
	}
	if err != nil {
		return err
	}
	// Clear the obsolete timeline on adoption so old bucket transitions
	// cannot overwrite the rebuilt session timeline.
	_, err = tx.ExecContext(ctx, `UPDATE public_incidents
		SET source_key = ?, title = ?, timeline_json = '[]', resolved_at = NULL, status = 'open'
		WHERE id = ? AND NOT EXISTS (SELECT 1 FROM public_incidents WHERE source_key = ?)`,
		event.SourceKey, event.Title, id, event.SourceKey)
	if err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, `UPDATE public_incidents
		SET deleted_at = ?, title = '', summary = '', timeline_json = '[]'
		WHERE deleted_at = 0 AND `+legacyWindow, now, from, to, to+statusBucketMS)
	return err
}
