package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"reflect"
	"regexp"
	"time"
)

// FieldType is the storage type of a registered v0 field.
type FieldType string

const (
	FieldNum  FieldType = "num"
	FieldBool FieldType = "bool"
	FieldEnum FieldType = "enum"
	FieldText FieldType = "text"
	FieldJSON FieldType = "json"
)

type FieldSpec struct {
	Type        FieldType
	Allowed     []string // optional enum whitelist
	LatestOnly  bool
	CaptureOnly bool // Latest value is derived from health.capture records.
}

var stateFieldSpecs = map[string]FieldSpec{
	"worn":        {Type: FieldBool},
	"activity":    {Type: FieldEnum, Allowed: []string{"idle", "walking", "active"}},
	"cadence_spm": {Type: FieldNum},
	"sleep_state": {Type: FieldEnum, CaptureOnly: true},
	"sleep_stage": {Type: FieldJSON, CaptureOnly: true},
	"battery_pct": {Type: FieldNum},
	"charging":    {Type: FieldBool},
	"mode":        {Type: FieldEnum, Allowed: []string{"eco", "balanced", "workout", "gesture_high_res"}},
}

var metricFieldSpecs = map[string]FieldSpec{
	"hr_bpm":         {Type: FieldNum},
	"hr_zone":        {Type: FieldNum},
	"stress_score":   {Type: FieldNum},
	"stress_status":  {Type: FieldText},
	"vitality_score": {Type: FieldNum},
	"spo2_pct":       {Type: FieldNum},
	"hrv_ms":         {Type: FieldNum, CaptureOnly: true},
	"hrv_status":     {Type: FieldText, CaptureOnly: true},
	"hrv_night":      {Type: FieldJSON, CaptureOnly: true},
	"hrv_baseline":   {Type: FieldJSON, CaptureOnly: true},
	"sleep_report":   {Type: FieldJSON, CaptureOnly: true},
	"sleep_summary":  {Type: FieldJSON, CaptureOnly: true},
	"sleep_score":    {Type: FieldJSON, CaptureOnly: true},
	"temp_board_c":   {Type: FieldNum},
	"temp_bat_c":     {Type: FieldNum},
	"daily_summary":  {Type: FieldJSON, LatestOnly: true},
}

// FieldValue is both the latest-state entry shape and the accepted uplink field shape.
// A scalar JSON value is accepted as shorthand and filled with envelope metadata.
type FieldValue struct {
	Value            any    `json:"value"`
	Source           string `json:"source,omitempty"`
	SourceTS         int64  `json:"source_ts"`
	ClientObservedAt int64  `json:"client_observed_at,omitempty"`
	ObservedAt       int64  `json:"observed_at"`
	ChangedAt        int64  `json:"changed_at"`
	Stale            bool   `json:"stale"`
}

// Timing records the server-side stages of the latest uplink message. All
// values are Unix milliseconds except ApplyMS; ack_at and broadcast_at are
// filled in by the relay after the storage transaction commits.
type Timing struct {
	SourceTS         int64   `json:"source_ts,omitempty"`
	ClientObservedAt int64   `json:"client_observed_at,omitempty"`
	ReceivedAt       int64   `json:"received_at,omitempty"`
	StoredAt         int64   `json:"stored_at,omitempty"`
	AckAt            int64   `json:"ack_at,omitempty"`
	BroadcastAt      int64   `json:"broadcast_at,omitempty"`
	ApplyMS          float64 `json:"apply_ms,omitempty"`
}

func (f *FieldValue) UnmarshalJSON(data []byte) error {
	trimmed := bytes.TrimSpace(data)
	if len(trimmed) == 0 || bytes.Equal(trimmed, []byte("null")) {
		f.Value = nil
		return nil
	}
	if trimmed[0] == '{' {
		var probe map[string]json.RawMessage
		if err := json.Unmarshal(trimmed, &probe); err == nil {
			if _, hasValue := probe["value"]; hasValue {
				var obj struct {
					Value            any    `json:"value"`
					Source           string `json:"source"`
					SourceTS         int64  `json:"source_ts"`
					ClientObservedAt int64  `json:"client_observed_at"`
					ObservedAt       int64  `json:"observed_at"`
					ChangedAt        int64  `json:"changed_at"`
					Stale            bool   `json:"stale"`
				}
				dec := json.NewDecoder(bytes.NewReader(trimmed))
				dec.UseNumber()
				if err := dec.Decode(&obj); err != nil {
					return err
				}
				*f = FieldValue{
					Value:            obj.Value,
					Source:           obj.Source,
					SourceTS:         obj.SourceTS,
					ClientObservedAt: obj.ClientObservedAt,
					ObservedAt:       obj.ObservedAt,
					ChangedAt:        obj.ChangedAt,
					Stale:            obj.Stale,
				}
				return nil
			}
		}
	}
	dec := json.NewDecoder(bytes.NewReader(trimmed))
	dec.UseNumber()
	var value any
	if err := dec.Decode(&value); err != nil {
		return err
	}
	f.Value = value
	return nil
}

type DeviceMeta struct {
	DisplayName string `json:"display_name,omitempty"`
	Model       string `json:"model,omitempty"`
	Firmware    string `json:"firmware,omitempty"`
}

// UplinkMessage is the JSON envelope sent by the phone over /ws/device.
type UplinkMessage struct {
	Type      string                `json:"type"`
	SessionID string                `json:"session_id,omitempty"`
	Seq       int64                 `json:"seq,omitempty"`
	SourceTS  int64                 `json:"source_ts,omitempty"`
	Stale     bool                  `json:"stale,omitempty"`
	Source    string                `json:"source,omitempty"`
	Device    *DeviceMeta           `json:"device,omitempty"`
	State     map[string]FieldValue `json:"state,omitempty"`
	Metrics   map[string]FieldValue `json:"metrics,omitempty"`
	Name      string                `json:"name,omitempty"`
	Data      json.RawMessage       `json:"data,omitempty"`
	CmdID     string                `json:"cmd_id,omitempty"`
	OK        *bool                 `json:"ok,omitempty"`
	Error     string                `json:"error,omitempty"`
	RTTMs     *int64                `json:"rtt_ms,omitempty"`
}

type DailySummaryData struct {
	LocalDate       string   `json:"local_date"`
	TZOffsetMin     *int64   `json:"tz_offset_min,omitempty"`
	Steps           *int64   `json:"steps,omitempty"`
	DistanceM       *float64 `json:"distance_m,omitempty"`
	CaloriesKcal    *float64 `json:"calories_kcal,omitempty"`
	ExerciseMinutes *int64   `json:"exercise_minutes,omitempty"`
	StandCount      *int64   `json:"stand_count,omitempty"`
	HRMaxToday      *int64   `json:"hr_max_today,omitempty"`
	HRMinToday      *int64   `json:"hr_min_today,omitempty"`
	HRRestingToday  *int64   `json:"hr_resting_today,omitempty"`
	SourceTS        int64    `json:"source_ts,omitempty"`
}

var datePattern = regexp.MustCompile(`^\d{4}-\d{2}-\d{2}$`)

// ParseDailySummary parses the JSON object carried by metrics.daily_summary.value.
func ParseDailySummary(value any) (*DailySummaryData, error) {
	raw, err := json.Marshal(value)
	if err != nil {
		return nil, fmt.Errorf("daily_summary is not JSON-serializable: %w", err)
	}
	var d DailySummaryData
	if err := json.Unmarshal(raw, &d); err != nil {
		return nil, fmt.Errorf("invalid daily_summary: %w", err)
	}
	if !datePattern.MatchString(d.LocalDate) {
		return nil, errors.New("daily_summary.local_date must be YYYY-MM-DD")
	}
	if _, err := time.Parse("2006-01-02", d.LocalDate); err != nil {
		return nil, errors.New("daily_summary.local_date is not a valid calendar date")
	}
	if d.SourceTS < 0 {
		return nil, errors.New("daily_summary.source_ts must be non-negative")
	}
	if d.TZOffsetMin != nil && (*d.TZOffsetMin < -14*60 || *d.TZOffsetMin > 14*60) {
		return nil, errors.New("daily_summary.tz_offset_min is out of range")
	}
	if d.Steps != nil && *d.Steps < 0 || d.DistanceM != nil && *d.DistanceM < 0 ||
		d.CaloriesKcal != nil && *d.CaloriesKcal < 0 || d.ExerciseMinutes != nil && *d.ExerciseMinutes < 0 ||
		d.StandCount != nil && *d.StandCount < 0 ||
		d.HRMaxToday != nil && *d.HRMaxToday < 0 || d.HRMinToday != nil && *d.HRMinToday < 0 ||
		d.HRRestingToday != nil && *d.HRRestingToday < 0 {
		return nil, errors.New("daily_summary cumulative values must be non-negative")
	}
	return &d, nil
}

func toFloat(value any) (float64, bool) {
	switch v := value.(type) {
	case json.Number:
		f, err := v.Float64()
		return f, err == nil
	case float64:
		return v, true
	case float32:
		return float64(v), true
	case int:
		return float64(v), true
	case int64:
		return float64(v), true
	case int32:
		return float64(v), true
	case uint64:
		return float64(v), true
	case uint32:
		return float64(v), true
	default:
		return 0, false
	}
}

func normalizeFieldValue(value any, spec FieldSpec) (any, error) {
	if value == nil {
		return nil, errors.New("value is required")
	}
	switch spec.Type {
	case FieldNum:
		f, ok := toFloat(value)
		if !ok || math.IsNaN(f) || math.IsInf(f, 0) {
			return nil, errors.New("must be a finite number")
		}
		return f, nil
	case FieldBool:
		b, ok := value.(bool)
		if !ok {
			return nil, errors.New("must be a boolean")
		}
		return b, nil
	case FieldEnum, FieldText:
		s, ok := value.(string)
		if !ok {
			return nil, errors.New("must be a string")
		}
		if spec.Type == FieldEnum && len(spec.Allowed) > 0 {
			ok := false
			for _, allowed := range spec.Allowed {
				if s == allowed {
					ok = true
					break
				}
			}
			if !ok {
				return nil, fmt.Errorf("must be one of %v", spec.Allowed)
			}
		}
		return s, nil
	case FieldJSON:
		if spec.LatestOnly {
			// daily_summary has a fixed object shape.
			return value, nil
		}
		// Make sure arbitrary JSON values are serializable.
		if _, err := json.Marshal(value); err != nil {
			return nil, fmt.Errorf("invalid JSON value: %w", err)
		}
		return value, nil
	default:
		return nil, fmt.Errorf("unsupported field type %q", spec.Type)
	}
}

func validateFieldMap(group string, fields map[string]FieldValue, specs map[string]FieldSpec, msg *UplinkMessage) error {
	for name, fv := range fields {
		spec, ok := specs[name]
		if !ok {
			return fmt.Errorf("unknown %s field %q", group, name)
		}
		if _, err := normalizeFieldValue(fv.Value, spec); err != nil {
			return fmt.Errorf("%s.%s: %w", group, name, err)
		}
		if spec.Type == FieldJSON && name == "daily_summary" {
			if _, err := ParseDailySummary(fv.Value); err != nil {
				return err
			}
		}
		if fv.SourceTS < 0 {
			return fmt.Errorf("%s.%s.source_ts must be non-negative", group, name)
		}
		if fv.ObservedAt < 0 || fv.ClientObservedAt < 0 {
			return fmt.Errorf("%s.%s.observed_at must be non-negative", group, name)
		}
		if fv.SourceTS == 0 && msg.SourceTS <= 0 {
			if name != "daily_summary" {
				return fmt.Errorf("%s.%s: source_ts is required", group, name)
			}
			// A daily summary may carry its own source_ts inside the object.
			d, _ := ParseDailySummary(fv.Value)
			if d == nil || d.SourceTS <= 0 {
				return fmt.Errorf("%s.%s: source_ts is required", group, name)
			}
		}
	}
	return nil
}

// Validate checks the envelope and registered field constraints.
func (m *UplinkMessage) Validate() error {
	if m == nil {
		return errors.New("message is required")
	}
	if len(m.SessionID) > 128 {
		return errors.New("session_id is too long")
	}
	if len(m.Source) > 128 || len(m.Name) > 128 || len(m.CmdID) > 128 {
		return errors.New("string field is too long")
	}
	if m.SourceTS < 0 {
		return errors.New("source_ts must be non-negative")
	}
	if m.Seq < 0 {
		return errors.New("seq must be non-negative")
	}
	switch m.Type {
	case "snapshot", "update":
		if m.SessionID == "" {
			return errors.New("session_id is required")
		}
		if m.Seq <= 0 {
			return errors.New("seq must be positive")
		}
		if len(m.State) == 0 && len(m.Metrics) == 0 {
			return errors.New("snapshot/update must include state or metrics fields")
		}
		if err := validateFieldMap("state", m.State, stateFieldSpecs, m); err != nil {
			return err
		}
		if err := validateFieldMap("metrics", m.Metrics, metricFieldSpecs, m); err != nil {
			return err
		}
	case "keepalive":
		if m.SessionID == "" {
			return errors.New("session_id is required")
		}
		if m.Stale {
			return errors.New("keepalive must not be stale")
		}
		for name, fv := range m.State {
			if _, ok := stateFieldSpecs[name]; !ok {
				return fmt.Errorf("unknown state field %q", name)
			}
			if fv.Stale {
				return fmt.Errorf("state.%s: keepalive field must not be stale", name)
			}
			if fv.Value != nil {
				if _, err := normalizeFieldValue(fv.Value, stateFieldSpecs[name]); err != nil {
					return fmt.Errorf("state.%s: %w", name, err)
				}
			}
		}
		for name, fv := range m.Metrics {
			if _, ok := metricFieldSpecs[name]; !ok {
				return fmt.Errorf("unknown metrics field %q", name)
			}
			if fv.Stale {
				return fmt.Errorf("metrics.%s: keepalive field must not be stale", name)
			}
			if fv.Value != nil {
				if _, err := normalizeFieldValue(fv.Value, metricFieldSpecs[name]); err != nil {
					return fmt.Errorf("metrics.%s: %w", name, err)
				}
			}
		}
	case "event":
		if m.SessionID == "" {
			return errors.New("session_id is required")
		}
		if m.Seq <= 0 {
			return errors.New("seq must be positive")
		}
		if m.SourceTS <= 0 {
			return errors.New("source_ts is required")
		}
		if m.Name == "" {
			return errors.New("name is required for event")
		}
		if len(m.Data) == 0 || !json.Valid(m.Data) {
			return errors.New("data must be valid JSON for event")
		}
	case "ping":
		// Ping may be empty.
	case "cmd_ack":
		if m.CmdID == "" {
			return errors.New("cmd_id is required for cmd_ack")
		}
	default:
		return fmt.Errorf("unsupported message type %q", m.Type)
	}
	return nil
}

func canonicalJSON(v any) string {
	b, err := json.Marshal(v)
	if err != nil {
		return fmt.Sprintf("%#v", v)
	}
	return string(b)
}

func valuesEqual(a, b any) bool {
	return reflect.DeepEqual(a, b) || canonicalJSON(a) == canonicalJSON(b)
}

func fieldsEqual(a, b FieldValue) bool {
	return a.Source == b.Source &&
		a.SourceTS == b.SourceTS &&
		a.ClientObservedAt == b.ClientObservedAt &&
		a.ObservedAt == b.ObservedAt &&
		a.ChangedAt == b.ChangedAt &&
		a.Stale == b.Stale &&
		valuesEqual(a.Value, b.Value)
}

func incomingClientObservedAt(fv FieldValue) int64 {
	if fv.ClientObservedAt > 0 {
		return fv.ClientObservedAt
	}
	if fv.ObservedAt > 0 {
		return fv.ObservedAt
	}
	return 0
}
