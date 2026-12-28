package main

import (
	"context"
	"encoding/json"
	"fmt"
	"regexp"
	"strconv"
	"strings"
)

var incidentHeartRate = regexp.MustCompile(`([0-9]+)\s*bpm\b`)

// backfillIncidentTitles upgrades existing structured timelines before serving
// them. The old card title was the last phase title; the other phase titles
// can be selected from the configured pools using the same incident key.
func (s *Store) backfillIncidentTitles(ctx context.Context, templates incidentTemplates) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()

	rows, err := tx.QueryContext(ctx, `
		SELECT id, source_key, kind, title, timeline_json
		FROM public_incidents
		WHERE source = 'auto' AND deleted_at = 0 AND json_array_length(timeline_json) > 0
		  AND (json_extract(timeline_json, '$[0].title') IS NULL
		       OR (source_key LIKE 'auto:v2:disconnected:%' AND json_extract(timeline_json, '$[0].at') >= started_at))`)
	if err != nil {
		return err
	}

	type titleUpdate struct{ id, title, timeline string }
	var updates []titleUpdate
	defer rows.Close()
	for rows.Next() {
		var id, key, kind, title, encoded string
		if err := rows.Scan(&id, &key, &kind, &title, &encoded); err != nil {
			return err
		}
		var timeline []incidentUpdate
		if err := json.Unmarshal([]byte(encoded), &timeline); err != nil {
			return fmt.Errorf("decode incident %s timeline: %w", id, err)
		}
		if timeline[0].Title == "" {
			title = templates.restoreIncidentTitles(key, kind, title, timeline)
		}
		if raw, ok := strings.CutPrefix(key, "auto:v2:disconnected:"); ok {
			if last, err := strconv.ParseInt(raw, 10, 64); err == nil && last > 0 && last < timeline[0].At {
				prependLastSignal(last, &timeline)
			}
		}
		data, err := json.Marshal(timeline)
		if err != nil {
			return err
		}
		updates = append(updates, titleUpdate{id: id, title: title, timeline: string(data)})
	}
	if err := rows.Err(); err != nil {
		return err
	}
	for _, update := range updates {
		if _, err := tx.ExecContext(ctx, `UPDATE public_incidents SET title = ?, timeline_json = ? WHERE id = ?`,
			update.title, update.timeline, update.id); err != nil {
			return err
		}
	}
	return tx.Commit()
}

func (t incidentTemplates) restoreIncidentTitles(key, kind, latestTitle string, timeline []incidentUpdate) string {
	last := len(timeline) - 1
	timeline[last].Title = latestTitle
	if last == 0 {
		return latestTitle
	}

	var opening string
	switch kind {
	case "wake":
		opening, _ = t.SleepEnter.render(key, "", "")
	case "high_load":
		opening, _ = t.HighLoad.render(key, "", "")
		if strings.Contains(opening, "{hr}") {
			if match := incidentHeartRate.FindStringSubmatch(timeline[0].Text); len(match) > 0 {
				opening = strings.ReplaceAll(opening, "{hr}", match[1])
			} else {
				opening = "高负载"
			}
		}
	case "reconnected", "unresponsive":
		opening, _ = t.Disconnected.render(key, "", "")
		if kind == "reconnected" && last == 2 {
			hours := strconv.FormatInt(unresponsiveMS/statusHourMS, 10)
			timeline[1].Title, _ = t.Unresponsive.render(key, "{hours}", hours)
		}
	default:
		return latestTitle
	}
	timeline[0].Title = opening
	return opening
}
