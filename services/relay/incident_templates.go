package main

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"fmt"
	"hash/crc32"
	"io"
	"os"
	"strings"
	"unicode/utf8"
)

//go:embed incident-templates.json
var embeddedIncidentTemplateJSON []byte

type incidentCopyPool struct {
	Titles []string `json:"titles"`
	Bodies []string `json:"bodies"`
}

type incidentTemplates struct {
	SleepEnter        incidentCopyPool `json:"sleep_enter"`
	WakeHigh          incidentCopyPool `json:"wake_high"`
	WakeMedium        incidentCopyPool `json:"wake_medium"`
	WakeLow           incidentCopyPool `json:"wake_low"`
	WakeUnscored      incidentCopyPool `json:"wake_unscored"`
	HighLoad          incidentCopyPool `json:"high_load"`
	HighLoadRecovered incidentCopyPool `json:"high_load_recovered"`
	Disconnected      incidentCopyPool `json:"disconnected"`
	Reconnected       incidentCopyPool `json:"reconnected"`
	Unresponsive      incidentCopyPool `json:"unresponsive"`
}

var defaultIncidentTemplates = func() incidentTemplates {
	result, err := decodeIncidentTemplates(embeddedIncidentTemplateJSON, incidentTemplates{})
	if err != nil {
		panic(fmt.Sprintf("invalid embedded incident templates: %v", err))
	}
	return result
}()

func loadIncidentTemplates(path string) (incidentTemplates, error) {
	if path == "" {
		return defaultIncidentTemplates, nil
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return incidentTemplates{}, fmt.Errorf("read incident templates %q: %w", path, err)
	}
	// Decode the defaults again so replacing a list cannot mutate its backing array.
	defaults, err := decodeIncidentTemplates(embeddedIncidentTemplateJSON, incidentTemplates{})
	if err != nil {
		return incidentTemplates{}, err
	}
	templates, err := decodeIncidentTemplates(data, defaults)
	if err != nil {
		return incidentTemplates{}, fmt.Errorf("invalid incident templates %q: %w", path, err)
	}
	return templates, nil
}

func decodeIncidentTemplates(data []byte, templates incidentTemplates) (incidentTemplates, error) {
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&templates); err != nil {
		return templates, err
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return templates, fmt.Errorf("expected one JSON object")
	}
	for _, group := range []struct {
		name        string
		pool        incidentCopyPool
		placeholder string
	}{
		{"sleep_enter", templates.SleepEnter, ""},
		{"wake_high", templates.WakeHigh, "{score}"},
		{"wake_medium", templates.WakeMedium, "{score}"},
		{"wake_low", templates.WakeLow, "{score}"},
		{"wake_unscored", templates.WakeUnscored, ""},
		{"high_load", templates.HighLoad, "{hr}"},
		{"high_load_recovered", templates.HighLoadRecovered, ""},
		{"disconnected", templates.Disconnected, ""},
		{"reconnected", templates.Reconnected, "{hours}"},
		{"unresponsive", templates.Unresponsive, "{hours}"},
	} {
		if err := validateIncidentCopy(group.name+".titles", group.pool.Titles, group.placeholder, 80); err != nil {
			return templates, err
		}
		if err := validateIncidentCopy(group.name+".bodies", group.pool.Bodies, group.placeholder, 280); err != nil {
			return templates, err
		}
	}
	return templates, nil
}

func validateIncidentCopy(field string, entries []string, placeholder string, limit int) error {
	if len(entries) == 0 {
		return fmt.Errorf("%s must contain at least one entry", field)
	}
	for i, entry := range entries {
		entry = strings.TrimSpace(entry)
		if entry == "" || utf8.RuneCountInString(entry) > limit || strings.ContainsAny(entry, "\r\n") {
			return fmt.Errorf("%s[%d] must be 1–%d characters on one line", field, i, limit)
		}
		text := entry
		if placeholder != "" {
			text = strings.ReplaceAll(text, placeholder, "")
		}
		if strings.ContainsAny(text, "{}") {
			return fmt.Errorf("%s[%d] has an unsupported placeholder", field, i)
		}
	}
	return nil
}

func (pool incidentCopyPool) render(key, placeholder, value string) (title, body string) {
	pick := func(entries []string, suffix string) string {
		index := int(crc32.ChecksumIEEE([]byte(key+suffix)) % uint32(len(entries)))
		text := strings.TrimSpace(entries[index])
		if placeholder != "" {
			return strings.ReplaceAll(text, placeholder, value)
		}
		return text
	}
	return pick(pool.Titles, ":title"), pick(pool.Bodies, ":body")
}
