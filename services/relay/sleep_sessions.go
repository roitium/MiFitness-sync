package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"sort"
	"strings"
	"time"
)

const (
	sleepHistoryDays = 60
	sleepInputBefore = 6 * statusHourMS
	sleepInputAfter  = 12 * statusHourMS
)

type sqlQueryer interface {
	QueryContext(ctx context.Context, query string, args ...any) (*sql.Rows, error)
}

type resolvedSleep struct {
	summary sleepSummaryPayload
	fields  map[string]FieldValue
	day     string
	nap     bool
}

func (s resolvedSleep) score(prior []sleepSummaryPayload) (map[string]any, int64) {
	if _, ok := s.fields["sleep_summary"]; !ok {
		return nil, s.summary.EndUnixMs
	}
	return computeSleepScore(s.summary, s.fields, prior, s.nap)
}

func sleepGrade(duration int64) string {
	switch {
	case duration < 6*statusHourMS:
		return "short"
	case duration <= 8*statusHourMS:
		return "ok"
	default:
		return "good"
	}
}

func sleepData(valueText string) (map[string]any, bool) {
	var raw map[string]any
	if err := json.Unmarshal([]byte(valueText), &raw); err != nil || raw == nil {
		return nil, false
	}
	if data, ok := raw["data"].(map[string]any); ok {
		if _, wrapped := raw["kind"]; wrapped {
			return data, true
		}
	}
	return raw, true
}

func loadSleepOffsets(ctx context.Context, q sqlQueryer, from, until int64) (map[string]int64, error) {
	rows, err := q.QueryContext(ctx, `
		SELECT local_date, tz_offset_min FROM daily_summary_snapshots
		WHERE local_date BETWEEN ? AND ? AND source_ts <= ?
		ORDER BY local_date, source_ts`, statusDayKey(from-statusDayMS), statusDayKey(until+statusDayMS), until)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	offsets := make(map[string]int64)
	for rows.Next() {
		var day string
		var offset int64
		if err := rows.Scan(&day, &offset); err != nil {
			return nil, err
		}
		offsets[day] = offset
	}
	return offsets, rows.Err()
}

func classifyNap(s sleepSummaryPayload, offsets map[string]int64) bool {
	if s.SleepDurationMs < int64(sleepScoreMinMainMinutes)*60_000 {
		return true
	}
	// A snapshot from the session's own local date can classify daytime
	// sleep. Without one, only duration determines whether it was a nap.
	for _, dayDelta := range []int64{0, -statusDayMS, statusDayMS} {
		day := statusDayKey(s.EndUnixMs + dayDelta)
		offset, ok := offsets[day]
		if !ok || offset < -14*60 || offset > 14*60 {
			continue
		}
		zone := time.FixedZone("", int(offset)*60)
		if time.UnixMilli(s.EndUnixMs).In(zone).Format("2006-01-02") == day {
			hour := time.UnixMilli(s.StartUnixMs).In(zone).Hour()
			return hour >= 8 && hour < 18
		}
	}
	return false
}

// loadResolvedSleep assembles complete inputs once for both private latest and
// public history. Device capture records and legacy metric samples share the
// same identity and matching rules.
func loadResolvedSleep(ctx context.Context, q sqlQueryer, from, until int64) ([]resolvedSleep, error) {
	offsets, err := loadSleepOffsets(ctx, q, from, until)
	if err != nil {
		return nil, err
	}
	rows, err := q.QueryContext(ctx, `
		SELECT name, source_ts, value_text FROM samples
		WHERE kind IN ('event', 'metric') AND stale = 0 AND value_text IS NOT NULL
		  AND name IN ('sleep_summary', 'health.sleep_summary', 'sleep_report', 'health.sleep_report',
		               'hrv_night', 'health.hrv_night', 'hrv_baseline', 'health.hrv_baseline')
		  AND source_ts >= ? AND source_ts <= ?
		ORDER BY source_ts, id`, from-statusDayMS, until)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	summaries := make(map[string]resolvedSleep)
	var reports, nights, baselines []FieldValue
	for rows.Next() {
		var name, text string
		var ts int64
		if err := rows.Scan(&name, &ts, &text); err != nil {
			return nil, err
		}
		data, ok := sleepData(text)
		if !ok {
			continue
		}
		field := FieldValue{Value: data, SourceTS: ts}
		switch strings.TrimPrefix(name, "health.") {
		case "sleep_summary":
			summary, ok := parseSleepSummaryPayload(data)
			if !ok || summary.EndUnixMs < from || summary.EndUnixMs > until {
				continue
			}
			if existing, ok := summaries[summary.SessionID]; ok && existing.summary.Revision >= summary.Revision {
				continue
			}
			summaries[summary.SessionID] = resolvedSleep{
				summary: summary, fields: map[string]FieldValue{"sleep_summary": field},
				day: statusDayKey(summary.EndUnixMs), nap: classifyNap(summary, offsets),
			}
		case "sleep_report":
			reports = append(reports, field)
		case "hrv_night":
			nights = append(nights, field)
		case "hrv_baseline":
			baselines = append(baselines, field)
		}
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}

	sessions := make([]resolvedSleep, 0, len(summaries))
	for _, session := range summaries {
		sessions = append(sessions, session)
	}
	sort.Slice(sessions, func(i, j int) bool { return sessions[i].summary.SessionID < sessions[j].summary.SessionID })
	fallback := make(map[[2]int64]resolvedSleep)
	for _, field := range reports {
		report, ok := parseSleepReportPayload(field.Value)
		if !ok || report.SleepEndTs < from || report.SleepEndTs > until {
			continue
		}
		best := -1
		var distance int64
		for i, session := range sessions {
			if !sleepReportMatchesSummary(report, session.summary) {
				continue
			}
			delta := reportDistance(report, session.summary)
			if best < 0 || delta < distance {
				best, distance = i, delta
			}
		}
		if best >= 0 {
			session := sessions[best]
			existing, exists := session.fields["sleep_report"]
			previous, _ := parseSleepReportPayload(existing.Value)
			if !exists || distance <= reportDistance(previous, session.summary) {
				session.fields["sleep_report"] = field
			}
			continue
		}
		duration := int64FromAny(field.Value.(map[string]any)["sleepDurationSec"]) * 1000
		if duration > 0 {
			summary := sleepSummaryPayload{StartUnixMs: report.SleepStartTs, EndUnixMs: report.SleepEndTs, SleepDurationMs: duration}
			fallback[[2]int64{report.SleepStartTs, report.SleepEndTs}] = resolvedSleep{
				summary: summary, fields: map[string]FieldValue{"sleep_report": field},
				day: statusDayKey(summary.EndUnixMs), nap: classifyNap(summary, offsets),
			}
		}
	}

	assignSleepHRV(sessions, "hrv_night", nights)
	assignSleepHRV(sessions, "hrv_baseline", baselines)
	for _, session := range fallback {
		sessions = append(sessions, session)
	}
	sort.Slice(sessions, func(i, j int) bool {
		a, b := sessions[i].summary, sessions[j].summary
		if a.EndUnixMs != b.EndUnixMs {
			return a.EndUnixMs < b.EndUnixMs
		}
		if a.StartUnixMs != b.StartUnixMs {
			return a.StartUnixMs < b.StartUnixMs
		}
		return a.SessionID < b.SessionID
	})
	return sessions, nil
}

func reportDistance(report sleepReportPayload, summary sleepSummaryPayload) int64 {
	return absInt64(report.SleepStartTs-summary.StartUnixMs) + absInt64(report.SleepEndTs-summary.EndUnixMs)
}

func assignSleepHRV(sessions []resolvedSleep, kind string, samples []FieldValue) {
	for i := range sessions {
		session := &sessions[i]
		if session.nap {
			continue
		}
		start, end := session.summary.StartUnixMs, session.summary.EndUnixMs
		best := -1
		var distance int64
		for j, field := range samples {
			if !validSleepHRV(kind, field.Value) {
				continue
			}
			if field.SourceTS < start-sleepInputBefore || field.SourceTS > end+sleepInputAfter {
				continue
			}
			delta := absInt64(field.SourceTS - end)
			if best < 0 || delta < distance || (delta == distance && field.SourceTS >= samples[best].SourceTS) {
				best, distance = j, delta
			}
		}
		if best >= 0 {
			session.fields[kind] = samples[best]
		}
	}
}

func validSleepHRV(kind string, value any) bool {
	data, ok := value.(map[string]any)
	if !ok {
		return false
	}
	status, hasStatus := readInt64(data["status"])
	if kind == "hrv_night" {
		value, ok := toFloat(data["averageMs"])
		return (!hasStatus || status == 30) && ok && value > 0
	}
	lower, lowOK := toFloat(data["lowerMs"])
	upper, highOK := toFloat(data["upperMs"])
	return (!hasStatus || status == 50) && lowOK && highOK && lower > 0 && upper >= lower && upper <= 1000
}

func mainSleepByDay(sessions []resolvedSleep) map[string]resolvedSleep {
	result := make(map[string]resolvedSleep)
	for _, session := range sessions {
		if session.nap {
			continue
		}
		existing, ok := result[session.day]
		if !ok || session.summary.SleepDurationMs >= existing.summary.SleepDurationMs {
			result[session.day] = session
		}
	}
	return result
}

func sleepPriorNights(main map[string]resolvedSleep, current resolvedSleep) []sleepSummaryPayload {
	var prior []sleepSummaryPayload
	for _, night := range main {
		if _, hasSummary := night.fields["sleep_summary"]; hasSummary && night.day != current.day &&
			night.summary.EndUnixMs <= current.summary.StartUnixMs &&
			night.summary.EndUnixMs >= current.summary.StartUnixMs-sleepHistoryDays*statusDayMS {
			prior = append(prior, night.summary)
		}
	}
	sort.Slice(prior, func(i, j int) bool { return prior[i].StartUnixMs < prior[j].StartUnixMs })
	return prior
}

func latestMainSleep(main map[string]resolvedSleep) (resolvedSleep, bool) {
	var latest resolvedSleep
	for _, night := range main {
		if night.summary.EndUnixMs > latest.summary.EndUnixMs {
			latest = night
		}
	}
	return latest, latest.summary.EndUnixMs > 0
}

func refreshLatestSleepTx(ctx context.Context, tx *sql.Tx, latest *LatestRecord, now int64) (bool, error) {
	anchor := max(int64FromAny(sleepMetric(latest, "sleep_summary")["endUnixMs"]),
		int64FromAny(sleepMetric(latest, "sleep_report")["sleepEndTs"]))
	if anchor <= 0 {
		return false, nil
	}
	sessions, err := loadResolvedSleep(ctx, tx, min(anchor, now)-sleepHistoryDays*statusDayMS, now)
	if err != nil {
		return false, err
	}
	if len(sessions) == 0 {
		return false, nil
	}
	main := mainSleepByDay(sessions)
	newest := sessions[len(sessions)-1]
	night, ok := latestMainSleep(main)
	if !ok {
		night = newest
	}
	score, scoreTS := night.score(sleepPriorNights(main, night))
	var nap any
	for _, session := range sessions {
		if !session.nap {
			continue
		}
		nap = map[string]any{
			"day":     session.day,
			"summary": session.fields["sleep_summary"].Value,
			"report":  session.fields["sleep_report"].Value,
		}
	}
	projection := map[string]any{
		"day": night.day, "nap": night.nap,
		"summary": night.fields["sleep_summary"].Value, "report": night.fields["sleep_report"].Value,
		"latestNap": nap, "latestIsNap": newest.nap, "latestEndTs": newest.summary.EndUnixMs,
	}
	setMetric := func(name string, value any, sourceTS int64) bool {
		previous, ok := latest.Metrics[name]
		if value == nil {
			delete(latest.Metrics, name)
			return ok
		}
		if ok && previous.Source == "relay" && previous.SourceTS == sourceTS && valuesEqual(previous.Value, value) {
			return false
		}
		latest.Metrics[name] = FieldValue{Value: value, Source: "relay", SourceTS: sourceTS, ObservedAt: now, ChangedAt: now}
		return true
	}
	changed := setMetric("sleep_session", projection, night.summary.EndUnixMs)
	// Pass a nil interface for report-only sessions.
	var scoreValue any
	if score != nil {
		scoreValue = score
	}
	scoreChanged := setMetric("sleep_score", scoreValue, scoreTS)
	return changed || scoreChanged, nil
}

type publicSleepResolution struct {
	grades  map[string]string
	scores  map[string]float64
	reports []incidentSleepReport
	main    map[string]resolvedSleep
}

// resolvePublicSleep is the single read-only source for public sleep grades,
// scores, last-night copy, and report matching. It never advances state.
func (s *Store) resolvePublicSleep(ctx context.Context, from, until int64) (publicSleepResolution, error) {
	sessions, err := loadResolvedSleep(ctx, s.db, from-sleepHistoryDays*statusDayMS, until)
	if err != nil {
		return publicSleepResolution{}, err
	}
	main := mainSleepByDay(sessions)
	resolution := publicSleepResolution{
		grades: make(map[string]string),
		scores: make(map[string]float64),
		main:   main,
	}
	for day, night := range main {
		if duration := night.summary.SleepDurationMs; duration > 0 {
			resolution.grades[day] = sleepGrade(duration)
		}
	}
	// Sessions are sorted chronologically; score each day's main sleep against
	// the main sleeps that ended before it.
	for _, session := range sessions {
		night, isMain := main[session.day]
		if isMain && night.summary.SessionID == session.summary.SessionID &&
			night.summary.EndUnixMs == session.summary.EndUnixMs {
			prior := sleepPriorNights(main, night)
			if score, _ := night.score(prior); score != nil {
				if value, ok := toFloat(score["score"]); ok && value > 0 {
					resolution.scores[night.day] = value
				}
			}
		}
		if session.summary.EndUnixMs < from-statusDayMS {
			continue
		}
		report := incidentSleepReport{Start: session.summary.StartUnixMs, End: session.summary.EndUnixMs}
		if _, hasSummary := session.fields["sleep_summary"]; hasSummary {
			prior := sleepPriorNights(main, session)
			if score, _ := session.score(prior); score != nil {
				if value, ok := toFloat(score["score"]); ok && value > 0 {
					report.Score = &value
				}
			}
		}
		resolution.reports = append(resolution.reports, report)
	}
	return resolution, nil
}

func (r publicSleepResolution) lastNightText(day string) *string {
	night, ok := r.main[day]
	if !ok || night.summary.EndUnixMs <= 0 {
		return nil
	}
	hours := float64(night.summary.SleepDurationMs) / float64(statusHourMS)
	var text string
	switch {
	case hours < 6:
		text = "昨晚睡得有点少"
	case hours <= 8:
		text = "昨晚睡得还行"
	default:
		text = "昨晚睡得挺香"
	}
	return &text
}

func sleepMetric(latest *LatestRecord, name string) map[string]any {
	field := latest.Metrics[name]
	if field.Stale {
		return nil
	}
	data, _ := field.Value.(map[string]any)
	return data
}
