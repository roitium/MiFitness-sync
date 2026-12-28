package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"math"
)

// Health records keep their original capture identity across offline downloads,
// phone restarts and relay reconnects. The existing samples table archives each
// observation independently of the outbox's transport sequence.
type CaptureHealthRecord struct {
	CaptureID   uint32         `json:"captureId"`
	FrameSeq    uint32         `json:"frameSeq"`
	RecordIndex uint8          `json:"recordIndex"`
	Kind        string         `json:"kind"`
	SourceTS    *int64         `json:"sourceTs"`
	Data        map[string]any `json:"data"`
}

func parseHealthRecords(raw json.RawMessage) ([]CaptureHealthRecord, error) {
	var batch struct {
		Records []CaptureHealthRecord `json:"records"`
	}
	if err := json.Unmarshal(raw, &batch); err != nil {
		return nil, err
	}
	if len(batch.Records) == 0 || len(batch.Records) > 128 {
		return nil, fmt.Errorf("health batch must contain 1–128 records")
	}
	for _, record := range batch.Records {
		if record.RecordIndex >= 16 || record.Data == nil || (record.SourceTS != nil && *record.SourceTS <= 0) {
			return nil, fmt.Errorf("invalid health record identity or data")
		}
		switch record.Kind {
		case "sleep_state", "sleep_stage", "sleep_report", "sleep_summary", "hrv_cycle", "hrv_night", "hrv_baseline":
		default:
			return nil, fmt.Errorf("unknown health record kind %q", record.Kind)
		}
	}
	return batch.Records, nil
}

func sleepSummaryIdentity(data map[string]any) (string, int64, bool) {
	sessionID, ok := data["sessionId"].(string)
	if !ok || sessionID == "" {
		return "", 0, false
	}
	revision, ok := toFloat(data["revision"])
	if !ok || revision < 1 || revision != math.Trunc(revision) {
		return "", 0, false
	}
	return sessionID, int64(revision), true
}

func sleepSummaryExistsTx(ctx context.Context, tx *sql.Tx, sessionID string, revision int64) (bool, error) {
	var exists int
	err := tx.QueryRowContext(ctx, `SELECT EXISTS(
  SELECT 1 FROM samples
  WHERE kind = 'event' AND name = 'health.sleep_summary'
    AND json_extract(value_text, '$.data.sessionId') = ?
    AND json_extract(value_text, '$.data.revision') = ?
)`, sessionID, revision).Scan(&exists)
	return exists != 0, err
}

func applyCaptureHealthTx(ctx context.Context, tx *sql.Tx, msg *UplinkMessage, latest *LatestRecord, now int64) ([]CaptureHealthRecord, bool, error) {
	records, err := parseHealthRecords(msg.Data)
	if err != nil {
		return nil, false, err
	}
	insertedRecords := make([]CaptureHealthRecord, 0, len(records))
	var changedAny bool
	scoreTouched := false
	for _, record := range records {
		sessionID := fmt.Sprintf("health:%08x", record.CaptureID)
		seq := int64(record.FrameSeq)*16 + int64(record.RecordIndex) + 1
		sourceTS := msg.SourceTS
		if record.SourceTS != nil {
			sourceTS = *record.SourceTS
		}
		// A sleep session can be re-emitted by the band after every capture
		// restart under a new capture ID. The committed final summary is
		// immutable for a given (sessionId, revision), so keep one history row
		// and one broadcast record regardless of how many captures replay it.
		if record.Kind == "sleep_summary" {
			if summarySessionID, revision, ok := sleepSummaryIdentity(record.Data); ok {
				exists, err := sleepSummaryExistsTx(ctx, tx, summarySessionID, revision)
				if err != nil {
					return nil, false, err
				}
				if exists {
					continue
				}
			}
		}
		_, inserted, err := insertSampleTx(ctx, tx, sessionID, seq, "event", "health."+record.Kind,
			FieldJSON, record, msg.Source, sourceTS, msg.SourceTS, now, false)
		if err != nil {
			return nil, false, err
		}
		if !inserted {
			continue
		}
		insertedRecords = append(insertedRecords, record)
		switch record.Kind {
		case "sleep_summary", "sleep_report", "hrv_night", "hrv_baseline":
			scoreTouched = true
		}
		state, metrics := map[string]FieldValue{}, map[string]FieldValue{}
		field := func(value any) FieldValue {
			return FieldValue{Value: value, Source: msg.Source, SourceTS: sourceTS, ObservedAt: msg.SourceTS}
		}
		switch record.Kind {
		case "sleep_state":
			if value, ok := record.Data["state"].(string); ok && (value == "asleep" || value == "awake") {
				state["sleep_state"] = field(value)
			}
		case "sleep_stage":
			// An old slot can be revised after a newer slot has appeared. Keep
			// its history, but do not move the current stage clock backwards.
			previous, _ := latest.State["sleep_stage"].Value.(map[string]any)
			oldSession, _ := previous["sessionId"].(string)
			newSession, _ := record.Data["sessionId"].(string)
			oldSlot, oldOK := toFloat(previous["slotStartTs"])
			newSlot, newOK := toFloat(record.Data["slotStartTs"])
			if newSession != "" && (oldSession != newSession || !oldOK || !newOK || newSlot >= oldSlot) {
				state["sleep_stage"] = field(record.Data)
			}
		case "sleep_summary":
			previous, _ := latest.Metrics["sleep_summary"].Value.(map[string]any)
			oldSession, _ := previous["sessionId"].(string)
			newSession, _ := record.Data["sessionId"].(string)
			oldRevision, oldOK := toFloat(previous["revision"])
			newRevision, newOK := toFloat(record.Data["revision"])
			if newSession != "" && (oldSession != newSession || !oldOK || !newOK || newRevision >= oldRevision) {
				metrics["sleep_summary"] = field(record.Data)
			}
		case "hrv_cycle":
			if previous, ok := latest.Metrics["hrv_status"]; ok && sourceTS < previous.SourceTS && !sourceTSInFuture(previous.SourceTS, now) {
				continue
			}
			status, _ := toFloat(record.Data["status"])
			if status == 10 {
				if rmssd, ok := toFloat(record.Data["rmssdMs"]); ok && rmssd >= 3 && rmssd <= 300 {
					metrics["hrv_ms"] = field(rmssd)
					metrics["hrv_status"] = field("valid")
				}
			} else if status == 100 {
				metrics["hrv_status"] = field("no_data")
			}
		case "sleep_report", "hrv_night", "hrv_baseline":
			metrics[record.Kind] = field(record.Data)
		}
		// Use the capture identity for sample deduplication and the original
		// measurement timestamp for latest-field ordering.
		synthetic := &UplinkMessage{Type: "event", Name: "health.capture", SessionID: sessionID, Seq: seq, SourceTS: sourceTS}
		stateChanged, _, err := applyFieldGroupTx(ctx, tx, synthetic, "state", state, latest.State, stateFieldSpecs, now)
		if err != nil {
			return nil, false, err
		}
		metricChanged, _, err := applyFieldGroupTx(ctx, tx, synthetic, "metric", metrics, latest.Metrics, metricFieldSpecs, now)
		if err != nil {
			return nil, false, err
		}
		changedAny = changedAny || stateChanged || metricChanged
	}
	if scoreTouched {
		changed, err := refreshLatestSleepTx(ctx, tx, latest, now)
		if err != nil {
			return nil, false, err
		}
		changedAny = changedAny || changed
	}
	return insertedRecords, changedAny, nil
}
