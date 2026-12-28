package main

import (
	"bytes"
	"database/sql"
	"encoding/json"
	"errors"
	"log"
	"net/http"
	"sort"
	"strings"
	"time"
)

func (s *Relay) handlePublicStatusPage(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	w.Header().Set("Cache-Control", "no-store, no-transform")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Access-Control-Allow-Origin", "*")
	data, err := s.cachedPublicPayload(r.Context(), true)
	if err != nil {
		if r.Context().Err() != nil {
			return
		}
		log.Printf("public status page failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to build public status")
		return
	}
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(data)
}

func (s *Relay) handlePublicStatusStream(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	flusher, ok := w.(http.Flusher)
	if !ok {
		writeAPIError(w, http.StatusInternalServerError, "streaming unsupported")
		return
	}
	w.Header().Set("Content-Type", "text/event-stream; charset=utf-8")
	w.Header().Set("Cache-Control", "no-transform, no-store")
	w.Header().Set("Connection", "keep-alive")
	w.Header().Set("X-Accel-Buffering", "no")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Access-Control-Allow-Origin", "*")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write([]byte("retry: 5000\n\n"))
	flusher.Flush()

	var last []byte
	writeUpdate := func(keepAliveWhenSame bool) bool {
		data, err := s.cachedPublicPayload(r.Context(), true)
		if err != nil {
			if r.Context().Err() != nil {
				return false
			}
			log.Printf("public status stream failed: %v", err)
			return true
		}
		if len(last) == 0 || !bytes.Equal(last, data) {
			last = append(last[:0], data...)
			if _, err := w.Write([]byte("event: status\ndata: " + string(data) + "\n\n")); err != nil {
				return false
			}
		} else if keepAliveWhenSame {
			if _, err := w.Write([]byte(": keep-alive\n\n")); err != nil {
				return false
			}
		}
		flusher.Flush()
		return true
	}

	wait := s.publicWaitChannel()
	if !writeUpdate(false) {
		return
	}
	ticker := time.NewTicker(5 * time.Second)
	defer ticker.Stop()
	for {
		select {
		case <-r.Context().Done():
			return
		case <-wait:
			wait = s.publicWaitChannel()
			if !writeUpdate(false) {
				return
			}
		case <-ticker.C:
			if !writeUpdate(true) {
				return
			}
		}
	}
}

type incidentCreateBody struct {
	Component  string `json:"component"`
	Kind       string `json:"kind"`
	Title      string `json:"title"`
	Summary    string `json:"summary"`
	StartedAt  int64  `json:"started_at"`
	ResolvedAt *int64 `json:"resolved_at"`
}

type incidentPatchBody struct {
	Component  *string `json:"component"`
	Kind       *string `json:"kind"`
	Title      *string `json:"title"`
	Summary    *string `json:"summary"`
	StartedAt  *int64  `json:"started_at"`
	ResolvedAt *int64  `json:"resolved_at"`
}

type incidentUpdateBody struct {
	At    int64  `json:"at"`
	Title string `json:"title"`
	Text  string `json:"text"`
}

func nullableTimestamp(ts *int64) any {
	if ts == nil {
		return nil
	}
	return *ts
}

func (s *Relay) handleIncidents(w http.ResponseWriter, r *http.Request) {
	path := strings.TrimPrefix(r.URL.Path, "/api/private/incidents")
	if path == "" || path == "/" {
		switch r.Method {
		case http.MethodGet:
			rows, err := s.store.queryPublicIncidents(r.Context(), s.now()-30*statusDayMS, 100)
			if err != nil {
				log.Printf("list incidents failed: %v", err)
				writeAPIError(w, http.StatusInternalServerError, "failed to list incidents")
				return
			}
			out := make([]PublicIncident, 0, len(rows))
			for _, row := range rows {
				out = append(out, publicIncidentFromRow(row))
			}
			writeJSON(w, http.StatusOK, map[string]any{"items": out})
		case http.MethodPost:
			s.handleCreateIncident(w, r)
		default:
			writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		}
		return
	}
	parts := strings.Split(strings.Trim(path, "/"), "/")
	if len(parts) == 0 || parts[0] == "" {
		writeAPIError(w, http.StatusNotFound, "incident not found")
		return
	}
	id := parts[0]
	if len(parts) == 2 && parts[1] == "updates" {
		if r.Method != http.MethodPost {
			writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
			return
		}
		s.handleAddIncidentUpdate(w, r, id)
		return
	}
	if len(parts) != 1 {
		writeAPIError(w, http.StatusNotFound, "incident not found")
		return
	}
	switch r.Method {
	case http.MethodPatch:
		s.handlePatchIncident(w, r, id)
	case http.MethodDelete:
		s.handleDeleteIncident(w, r, id)
	default:
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
	}
}

func (s *Relay) handleDeleteIncident(w http.ResponseWriter, r *http.Request, id string) {
	// Keep the source key of a generated incident so the next rollup cannot recreate it.
	result, err := s.store.db.ExecContext(r.Context(), `UPDATE public_incidents
	  SET deleted_at = ?, title = '', summary = '', timeline_json = '[]' WHERE id = ? AND deleted_at = 0`, s.now(), id)
	if err == nil {
		var affected int64
		affected, err = result.RowsAffected()
		if err == nil && affected == 0 {
			writeAPIError(w, http.StatusNotFound, "incident not found")
			return
		}
	}
	if err != nil {
		log.Printf("delete incident failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to delete incident")
		return
	}
	s.refreshPublicAfterMutation(r.Context())
	w.WriteHeader(http.StatusNoContent)
}

func (s *Relay) handleCreateIncident(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, 16*1024)
	var body incidentCreateBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeAPIError(w, http.StatusBadRequest, "invalid json body")
		return
	}
	body.Component = strings.TrimSpace(body.Component)
	body.Kind = strings.TrimSpace(body.Kind)
	body.Title = strings.TrimSpace(body.Title)
	body.Summary = strings.TrimSpace(body.Summary)
	if err := validateIncidentFields(body.Component, body.Kind, body.Title, body.Summary); err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	if body.StartedAt <= 0 {
		writeAPIError(w, http.StatusBadRequest, "started_at is required")
		return
	}
	if body.ResolvedAt != nil && *body.ResolvedAt < body.StartedAt {
		writeAPIError(w, http.StatusBadRequest, "resolved_at must be after started_at")
		return
	}
	row, err := s.store.insertManualIncident(r.Context(), body.Component, body.Kind, body.Title, body.Summary,
		body.StartedAt, body.ResolvedAt, s.now())
	if err != nil {
		log.Printf("create incident failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to create incident")
		return
	}
	s.refreshPublicAfterMutation(r.Context())
	writeJSON(w, http.StatusCreated, publicIncidentFromRow(row))
}

func (s *Relay) handlePatchIncident(w http.ResponseWriter, r *http.Request, id string) {
	r.Body = http.MaxBytesReader(w, r.Body, 16*1024)
	var body incidentPatchBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeAPIError(w, http.StatusBadRequest, "invalid json body")
		return
	}
	if body.Component == nil && body.Kind == nil && body.Title == nil && body.Summary == nil &&
		body.StartedAt == nil && body.ResolvedAt == nil {
		writeAPIError(w, http.StatusBadRequest, "no fields to update")
		return
	}
	row, err := s.store.getPublicIncident(r.Context(), id)
	if errors.Is(err, sql.ErrNoRows) {
		writeAPIError(w, http.StatusNotFound, "incident not found")
		return
	}
	if err != nil {
		log.Printf("read incident failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to read incident")
		return
	}
	if row.Source != "manual" {
		writeAPIError(w, http.StatusBadRequest, "only manual incidents can be edited")
		return
	}
	if body.Component != nil {
		row.Component = strings.TrimSpace(*body.Component)
	}
	if body.Kind != nil {
		row.Kind = strings.TrimSpace(*body.Kind)
	}
	if body.Title != nil {
		row.Title = strings.TrimSpace(*body.Title)
	}
	if body.Summary != nil {
		row.Summary = strings.TrimSpace(*body.Summary)
	}
	if body.StartedAt != nil {
		row.StartedAt = *body.StartedAt
	}
	if body.ResolvedAt != nil {
		v := *body.ResolvedAt
		row.ResolvedAt = &v
	}
	if err := validateIncidentFields(row.Component, row.Kind, row.Title, row.Summary); err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	if row.StartedAt <= 0 {
		writeAPIError(w, http.StatusBadRequest, "started_at is required")
		return
	}
	if row.ResolvedAt != nil && *row.ResolvedAt < row.StartedAt {
		writeAPIError(w, http.StatusBadRequest, "resolved_at must be after started_at")
		return
	}
	status := "open"
	if row.ResolvedAt != nil {
		status = "resolved"
	}
	if _, err := s.store.db.ExecContext(r.Context(), `
		UPDATE public_incidents
		SET component = ?, kind = ?, title = ?, summary = ?, started_at = ?, resolved_at = ?, status = ?, updated_at = ?
		WHERE id = ? AND source = 'manual' AND deleted_at = 0`,
		row.Component, row.Kind, row.Title, row.Summary, row.StartedAt,
		nullableTimestamp(row.ResolvedAt), status, s.now(), id); err != nil {
		log.Printf("update incident failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to update incident")
		return
	}
	updated, err := s.store.getPublicIncident(r.Context(), id)
	if errors.Is(err, sql.ErrNoRows) {
		writeAPIError(w, http.StatusNotFound, "incident not found")
		return
	}
	if err != nil {
		writeAPIError(w, http.StatusInternalServerError, "failed to read incident")
		return
	}
	s.refreshPublicAfterMutation(r.Context())
	writeJSON(w, http.StatusOK, publicIncidentFromRow(updated))
}

func (s *Relay) handleAddIncidentUpdate(w http.ResponseWriter, r *http.Request, id string) {
	r.Body = http.MaxBytesReader(w, r.Body, 16*1024)
	var body incidentUpdateBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeAPIError(w, http.StatusBadRequest, "invalid json body")
		return
	}
	body.Title = strings.TrimSpace(body.Title)
	body.Text = strings.TrimSpace(body.Text)
	if err := validateIncidentUpdate(body.Title, body.Text); err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	if body.At < 0 {
		writeAPIError(w, http.StatusBadRequest, "at must not be negative")
		return
	}
	row, err := s.store.getPublicIncident(r.Context(), id)
	if errors.Is(err, sql.ErrNoRows) {
		writeAPIError(w, http.StatusNotFound, "incident not found")
		return
	}
	if err != nil {
		log.Printf("read incident failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to read incident")
		return
	}
	if row.Source != "manual" {
		writeAPIError(w, http.StatusBadRequest, "only manual incidents can be edited")
		return
	}
	if len(row.Timeline) >= 100 {
		writeAPIError(w, http.StatusBadRequest, "too many timeline updates")
		return
	}
	at := body.At
	if at == 0 {
		at = s.now()
	}
	if at < row.StartedAt {
		writeAPIError(w, http.StatusBadRequest, "at must not be before started_at")
		return
	}
	row.Timeline = append(row.Timeline, incidentUpdate{At: at, Title: body.Title, Text: body.Text})
	sort.SliceStable(row.Timeline, func(i, j int) bool {
		return row.Timeline[i].At < row.Timeline[j].At
	})
	timeline, err := json.Marshal(row.Timeline)
	if err != nil {
		log.Printf("encode incident timeline failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to update incident")
		return
	}
	if _, err := s.store.db.ExecContext(r.Context(), `
		UPDATE public_incidents
		SET timeline_json = ?, updated_at = ?
		WHERE id = ? AND source = 'manual' AND deleted_at = 0`,
		string(timeline), s.now(), id); err != nil {
		log.Printf("append incident update failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to update incident")
		return
	}
	updated, err := s.store.getPublicIncident(r.Context(), id)
	if errors.Is(err, sql.ErrNoRows) {
		writeAPIError(w, http.StatusNotFound, "incident not found")
		return
	}
	if err != nil {
		log.Printf("read incident failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to read incident")
		return
	}
	s.refreshPublicAfterMutation(r.Context())
	writeJSON(w, http.StatusCreated, publicIncidentFromRow(updated))
}
