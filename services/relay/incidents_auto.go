package main

import (
	"context"
	"fmt"
	"math"
	"sort"
	"strconv"
	"strings"
)

const (
	highLoadMS     = 15 * 60 * 1000
	hrRecoveryMS   = 5 * 60 * 1000
	hrSampleGapMS  = 5 * 60 * 1000
	signalLostMS   = statusHourMS
	unresponsiveMS = statusDayMS
)

func (s *Store) previousIncidentCutoff(ctx context.Context) (int64, error) {
	// Keep completed incidents from the previous detector without generating duplicates.
	var cutoff int64
	err := s.db.QueryRowContext(ctx, `SELECT COALESCE(MAX(updated_at), 0) FROM public_incidents
	  WHERE source = 'auto' AND source_key NOT LIKE 'auto:v2:%'`).Scan(&cutoff)
	return cutoff, err
}

func makeAutoIncident(kind, component string, start, identity int64, pool incidentCopyPool, placeholder, value string) autoIncidentInput {
	key := fmt.Sprintf("auto:v2:%s:%d", kind, identity)
	event := autoIncidentInput{Kind: kind, Component: component, StartedAt: start, SourceKey: key}
	event.addUpdate(start, pool, placeholder, value)
	return event
}

func (event *autoIncidentInput) addUpdate(at int64, pool incidentCopyPool, placeholder, value string) {
	title, text := pool.render(event.SourceKey, placeholder, value)
	if len(event.Timeline) == 0 {
		event.Title = title
	}
	event.Timeline = append(event.Timeline, incidentUpdate{At: at, Title: title, Text: text})
}

func incidentTimelineSummary(timeline []incidentUpdate) string {
	lines := make([]string, 0, len(timeline))
	for _, update := range timeline {
		if update.Text != "" {
			lines = append(lines, update.Text)
		}
	}
	return strings.Join(lines, " ")
}

func (event autoIncidentInput) timelineSummary() string {
	return incidentTimelineSummary(event.Timeline)
}

func (t incidentTemplates) wakeCopy(score float64, available bool) (incidentCopyPool, string) {
	if !available {
		return t.WakeUnscored, ""
	}
	rounded := int(math.Round(score))
	value := strconv.Itoa(rounded)
	switch {
	case rounded >= 85:
		return t.WakeHigh, value
	case rounded >= 70:
		return t.WakeMedium, value
	default:
		return t.WakeLow, value
	}
}

func (t incidentTemplates) cardiacEvents(samples []publicHRSample, cutoff int64) []autoIncidentInput {
	var events []autoIncidentInput
	var firstHigh, firstLow, last int64
	var peak float64
	active := false
	emit := func(end *int64) {
		// Use the first sustained high reading as the stable identity of the episode.
		rounded := int(math.Round(peak/5) * 5)
		event := makeAutoIncident("high_load", "cardiac_pump", firstHigh, firstHigh,
			t.HighLoad, "{hr}", strconv.Itoa(min(240, rounded)))
		if end != nil {
			event.ResolvedAt = end
			event.addUpdate(*end, t.HighLoadRecovered, "", "")
		}
		events = append(events, event)
	}

	for _, sample := range samples {
		if last != 0 && sample.TS-last > hrSampleGapMS {
			firstLow = 0
			if !active {
				firstHigh = 0
				peak = 0
			}
		}
		last = sample.TS

		if sample.BPM >= 100 {
			firstLow = 0
			if firstHigh == 0 {
				firstHigh = sample.TS
			}
			peak = max(peak, sample.BPM)
			active = active || sample.TS-firstHigh >= highLoadMS
			continue
		}
		if !active {
			firstHigh = 0
			peak = 0
			continue
		}
		if firstLow == 0 {
			firstLow = sample.TS
		}
		if sample.TS-firstLow >= hrRecoveryMS {
			end := firstLow
			if sample.TS > cutoff {
				emit(&end)
			}
			firstHigh, firstLow, peak, active = 0, 0, 0, false
		}
	}
	if active && last > cutoff {
		emit(nil)
	}
	return events
}

type observedStatusBucket struct {
	First int64
	Last  int64
}

func (t incidentTemplates) signalEvents(observed map[int64]observedStatusBucket, now, cutoff int64) []autoIncidentInput {
	since := now - 3*statusDayMS
	var points []int64
	var previous int64
	for _, slot := range observed {
		if slot.Last < since {
			previous = max(previous, slot.Last)
			continue
		}
		points = append(points, slot.First, slot.Last)
	}
	sort.Slice(points, func(i, j int) bool { return points[i] < points[j] })
	var events []autoIncidentInput
	emitGap := func(last, next int64, end *int64) {
		gap := next - last
		if last == 0 || gap <= signalLostMS || next <= cutoff {
			return
		}
		event := makeAutoIncident("disconnected", "kairo_telemetry", last+signalLostMS, last,
			t.Disconnected, "", "")
		if gap > unresponsiveMS {
			event.Kind = "unresponsive"
			hours := strconv.FormatInt(unresponsiveMS/statusHourMS, 10)
			event.addUpdate(last+unresponsiveMS, t.Unresponsive, "{hours}", hours)
		}
		if end != nil {
			event.Kind = "reconnected"
			event.ResolvedAt = end
			hours := fmt.Sprintf("%.1f", float64(gap)/float64(statusHourMS))
			event.addUpdate(next, t.Reconnected, "{hours}", hours)
		}
		prependLastSignal(last, &event.Timeline)
		events = append(events, event)
	}
	for _, sample := range points {
		end := sample
		emitGap(previous, sample, &end)
		previous = sample
	}
	emitGap(previous, now, nil)
	return events
}

// The loss threshold is measured from the last observed signal.
func lastSignalUpdate(at int64) incidentUpdate {
	return incidentUpdate{At: at, Title: "最后收到信号"}
}

func prependLastSignal(at int64, timeline *[]incidentUpdate) {
	(*timeline)[0].Title = "失联告警"
	*timeline = append([]incidentUpdate{lastSignalUpdate(at)}, (*timeline)...)
}
