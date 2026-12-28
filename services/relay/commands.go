package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"strconv"
	"strings"
	"time"
)

var ErrCommandNotFound = errors.New("command not found")

const (
	defaultCommandTTL = 60 * time.Second
	minCommandTTL     = 5 * time.Second
	maxCommandTTL     = 3600 * time.Second
	maxCommandBody    = 64 * 1024
	maxActiveDelivery = 50
)

// Command is a server-to-device action queued by an API client and delivered
// over /ws/device. The phone executes it against the watch and reports cmd_ack.
type Command struct {
	ID          string          `json:"id"`
	Action      json.RawMessage `json:"action"`
	Source      string          `json:"source"`
	Status      string          `json:"status"`
	CreatedAt   int64           `json:"created_at"`
	SentAt      int64           `json:"sent_at"`
	ExpiresAt   int64           `json:"expires_at"`
	CompletedAt int64           `json:"completed_at"`
	OK          *bool           `json:"ok,omitempty"`
	Error       string          `json:"error,omitempty"`
	RTTMs       *int64          `json:"rtt_ms,omitempty"`
	UpdatedAt   int64           `json:"updated_at"`
}

func newCommandID() string {
	buf := make([]byte, 8)
	if _, err := rand.Read(buf); err != nil {
		return fmt.Sprintf("cmd_%d", nowMillis())
	}
	return "cmd_" + hex.EncodeToString(buf)
}

func scanCommand(scan func(dest ...any) error) (*Command, error) {
	var c Command
	var action string
	var ok sql.NullInt64
	var errorText sql.NullString
	var rtt sql.NullInt64
	if err := scan(&c.ID, &action, &c.Source, &c.Status, &c.CreatedAt, &c.SentAt,
		&c.ExpiresAt, &c.CompletedAt, &ok, &errorText, &rtt, &c.UpdatedAt); err != nil {
		return nil, err
	}
	c.Action = json.RawMessage(action)
	if ok.Valid {
		v := ok.Int64 != 0
		c.OK = &v
	}
	c.Error = errorText.String
	if rtt.Valid {
		v := rtt.Int64
		c.RTTMs = &v
	}
	return &c, nil
}

func (s *Store) CreateCommand(ctx context.Context, id string, action json.RawMessage, source string, ttl time.Duration, now int64) (*Command, error) {
	expiresAt := now + ttl.Milliseconds()
	_, err := s.db.ExecContext(ctx, `INSERT INTO commands
  (id, action_json, source, status, created_at, sent_at, expires_at, completed_at, error, updated_at)
  VALUES (?, ?, ?, 'queued', ?, 0, ?, 0, '', ?)`,
		id, string(action), source, now, expiresAt, now)
	if err != nil {
		return nil, err
	}
	return s.GetCommand(ctx, id, now)
}

func (s *Store) GetCommand(ctx context.Context, id string, now int64) (*Command, error) {
	if _, err := s.ExpireCommands(ctx, now); err != nil {
		return nil, err
	}
	row := s.db.QueryRowContext(ctx, `SELECT id, action_json, source, status, created_at, sent_at,
  expires_at, completed_at, ok, error, rtt_ms, updated_at FROM commands WHERE id = ?`, id)
	c, err := scanCommand(row.Scan)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, ErrCommandNotFound
	}
	return c, err
}

func (s *Store) ListCommands(ctx context.Context, limit int, now int64) ([]Command, error) {
	if limit <= 0 {
		limit = 50
	}
	if limit > 200 {
		limit = 200
	}
	if _, err := s.ExpireCommands(ctx, now); err != nil {
		return nil, err
	}
	rows, err := s.db.QueryContext(ctx, `SELECT id, action_json, source, status, created_at, sent_at,
  expires_at, completed_at, ok, error, rtt_ms, updated_at FROM commands
  ORDER BY created_at DESC, rowid DESC LIMIT ?`, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	items := make([]Command, 0, limit)
	for rows.Next() {
		c, err := scanCommand(rows.Scan)
		if err != nil {
			return nil, err
		}
		items = append(items, *c)
	}
	return items, rows.Err()
}

func (s *Store) ExpireCommands(ctx context.Context, now int64) (int64, error) {
	res, err := s.db.ExecContext(ctx, `UPDATE commands SET status = 'expired', completed_at = ?,
  error = CASE WHEN error = '' THEN 'expired' ELSE error END, updated_at = ?
  WHERE status IN ('queued', 'sent') AND expires_at <= ?`, now, now, now)
	if err != nil {
		return 0, err
	}
	return res.RowsAffected()
}

// DeliverableCommands expires overdue rows, marks queued rows as sent and
// returns commands that should be (re)delivered to the connected device.
func (s *Store) DeliverableCommands(ctx context.Context, now int64) ([]Command, error) {
	if _, err := s.ExpireCommands(ctx, now); err != nil {
		return nil, err
	}
	rows, err := s.db.QueryContext(ctx, `SELECT id, action_json, source, status, created_at, sent_at,
  expires_at, completed_at, ok, error, rtt_ms, updated_at FROM commands
  WHERE status IN ('queued', 'sent') AND expires_at > ? AND delivery_once = 0
  ORDER BY created_at ASC, rowid ASC LIMIT ?`, now, maxActiveDelivery)
	if err != nil {
		return nil, err
	}
	items := make([]Command, 0)
	for rows.Next() {
		c, err := scanCommand(rows.Scan)
		if err != nil {
			rows.Close()
			return nil, err
		}
		items = append(items, *c)
	}
	if err := rows.Err(); err != nil {
		rows.Close()
		return nil, err
	}
	rows.Close()
	for i := range items {
		if items[i].Status != "queued" {
			continue
		}
		if _, err := s.db.ExecContext(ctx, `UPDATE commands SET status = 'sent', sent_at = ?, updated_at = ?
  WHERE id = ? AND status = 'queued'`, now, now, items[i].ID); err != nil {
			return nil, err
		}
		items[i].Status = "sent"
		items[i].SentAt = now
		items[i].UpdatedAt = now
	}
	return items, nil
}

func (s *Store) AckCommand(ctx context.Context, id string, ok bool, errMsg string, rttMs *int64, now int64) (*Command, error) {
	if len(errMsg) > 256 {
		errMsg = errMsg[:256]
	}
	status := "failed"
	if ok {
		status = "succeeded"
		errMsg = ""
	} else if strings.TrimSpace(errMsg) == "" {
		errMsg = "command failed"
	}
	var rtt any
	if rttMs != nil && *rttMs >= 0 {
		rtt = *rttMs
	}
	var okVal any = 0
	if ok {
		okVal = 1
	}
	res, err := s.db.ExecContext(ctx, `UPDATE commands SET status = ?, ok = ?, error = ?, rtt_ms = ?,
  completed_at = ?, updated_at = ? WHERE id = ? AND status IN ('queued', 'sent')`,
		status, okVal, errMsg, rtt, now, now, id)
	if err != nil {
		return nil, err
	}
	affected, _ := res.RowsAffected()
	if affected == 0 {
		// Unknown or already finalized (including expired/canceled) commands
		// are acknowledged idempotently without overwriting their outcome.
		return s.GetCommand(ctx, id, now)
	}
	return s.GetCommand(ctx, id, now)
}

func (s *Store) CancelCommand(ctx context.Context, id string, now int64) (*Command, error) {
	if _, err := s.db.ExecContext(ctx, `UPDATE commands SET status = 'canceled', completed_at = ?,
  error = CASE WHEN error = '' THEN 'canceled' ELSE error END, updated_at = ?
  WHERE id = ? AND status IN ('queued', 'sent')`, now, now, id); err != nil {
		return nil, err
	}
	return s.GetCommand(ctx, id, now)
}

type createCommandRequest struct {
	Action     json.RawMessage `json:"action"`
	TTLSeconds *int            `json:"ttl_sec"`
	Source     string          `json:"source"`
}

func normalizeCommandAction(raw json.RawMessage) (json.RawMessage, error) {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 || bytes.Equal(trimmed, []byte("null")) {
		return nil, errors.New("action is required")
	}
	var obj map[string]json.RawMessage
	if err := json.Unmarshal(trimmed, &obj); err != nil || obj == nil {
		return nil, errors.New("action must be a JSON object")
	}
	actionType := ""
	if rawType, ok := obj["type"]; ok {
		if err := json.Unmarshal(rawType, &actionType); err != nil {
			return nil, errors.New("action.type must be a string")
		}
	}
	if strings.TrimSpace(actionType) == "" {
		return nil, errors.New("action.type is required")
	}
	var compact bytes.Buffer
	if err := json.Compact(&compact, trimmed); err != nil {
		return nil, errors.New("action is not valid JSON")
	}
	return json.RawMessage(compact.Bytes()), nil
}

func (s *Relay) broadcastCommands() {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	frame := s.commandsFrame(ctx)
	if frame == nil {
		return
	}
	s.hub.Broadcast(frame)
}

func (s *Relay) commandsFrame(ctx context.Context) []byte {
	commands, err := s.store.ListCommands(ctx, 50, s.now())
	if err != nil {
		log.Printf("commands list failed: %v", err)
		return nil
	}
	data, err := json.Marshal(map[string]any{"type": "commands", "commands": commands})
	if err != nil {
		return nil
	}
	return data
}

func (s *Relay) deliverQueuedCommands(ctx context.Context, dc *deviceConn) error {
	if dc == nil {
		return nil
	}
	commands, err := s.store.DeliverableCommands(ctx, s.now())
	if err != nil {
		log.Printf("command delivery query failed: %v", err)
		return err
	}
	for _, command := range commands {
		if err := s.sendDeviceCommand(ctx, dc, command); err != nil {
			log.Printf("command %s delivery failed: %v", command.ID, err)
			return err
		}
	}
	if len(commands) > 0 {
		s.broadcastCommands()
	}
	return nil
}

func (s *Relay) sendDeviceCommand(ctx context.Context, dc *deviceConn, command Command) error {
	frame, err := json.Marshal(map[string]any{
		"type": "command",
		"command": map[string]any{
			"id": command.ID, "action": command.Action,
			"created_at": command.CreatedAt, "expires_at": command.ExpiresAt,
		},
	})
	if err != nil {
		return err
	}
	return s.hub.SendToDevice(ctx, dc, frame)
}

func (s *Relay) commandExpiryLoop() {
	ticker := time.NewTicker(5 * time.Second)
	defer ticker.Stop()
	for range ticker.C {
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		expired, err := s.store.ExpireCommands(ctx, s.now())
		if err != nil {
			log.Printf("command expiry sweep failed: %v", err)
		} else if expired > 0 {
			s.broadcastCommands()
		}
		cancel()
	}
}

func (s *Relay) handleCommands(w http.ResponseWriter, r *http.Request) {
	path := strings.TrimPrefix(r.URL.Path, "/api/private/commands")
	if path == "" || path == "/" {
		switch r.Method {
		case http.MethodGet:
			limit := 50
			if raw := r.URL.Query().Get("limit"); raw != "" {
				if parsed, err := strconv.Atoi(raw); err == nil {
					limit = parsed
				}
			}
			commands, err := s.store.ListCommands(r.Context(), limit, s.now())
			if err != nil {
				writeAPIError(w, http.StatusInternalServerError, err.Error())
				return
			}
			writeJSON(w, http.StatusOK, map[string]any{"commands": commands})
		case http.MethodPost:
			r.Body = http.MaxBytesReader(w, r.Body, maxCommandBody)
			var req createCommandRequest
			dec := json.NewDecoder(r.Body)
			if err := dec.Decode(&req); err != nil {
				writeAPIError(w, http.StatusBadRequest, "invalid JSON body: "+err.Error())
				return
			}
			action, err := normalizeCommandAction(req.Action)
			if err != nil {
				writeAPIError(w, http.StatusBadRequest, err.Error())
				return
			}
			ttl := defaultCommandTTL
			if req.TTLSeconds != nil {
				ttl = time.Duration(*req.TTLSeconds) * time.Second
				if ttl < minCommandTTL {
					ttl = minCommandTTL
				}
				if ttl > maxCommandTTL {
					ttl = maxCommandTTL
				}
			}
			source := strings.TrimSpace(req.Source)
			if source == "" {
				source = "api"
			}
			if len(source) > 64 {
				source = source[:64]
			}
			now := s.now()
			command, err := s.store.CreateCommand(r.Context(), newCommandID(), action, source, ttl, now)
			if err != nil {
				writeAPIError(w, http.StatusInternalServerError, err.Error())
				return
			}
			s.broadcastCommands()
			if dc := s.hub.Device(); dc != nil {
				s.deliverQueuedCommands(r.Context(), dc)
			}
			writeJSON(w, http.StatusAccepted, map[string]any{"command": command})
		default:
			writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		}
		return
	}

	rest := strings.TrimPrefix(path, "/")
	parts := strings.Split(strings.Trim(rest, "/"), "/")
	if len(parts) == 0 || strings.TrimSpace(parts[0]) == "" || len(parts) > 2 {
		writeAPIError(w, http.StatusNotFound, "not found")
		return
	}
	id := parts[0]
	cancel := len(parts) == 2 && parts[1] == "cancel"
	if len(parts) == 2 && !cancel {
		writeAPIError(w, http.StatusNotFound, "not found")
		return
	}
	now := s.now()
	if cancel {
		if r.Method != http.MethodPost {
			writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
			return
		}
		command, err := s.store.CancelCommand(r.Context(), id, now)
		if errors.Is(err, ErrCommandNotFound) {
			writeAPIError(w, http.StatusNotFound, "command not found")
			return
		}
		if err != nil {
			writeAPIError(w, http.StatusInternalServerError, err.Error())
			return
		}
		s.broadcastCommands()
		writeJSON(w, http.StatusOK, map[string]any{"command": command})
		return
	}
	switch r.Method {
	case http.MethodGet:
		command, err := s.store.GetCommand(r.Context(), id, now)
		if errors.Is(err, ErrCommandNotFound) {
			writeAPIError(w, http.StatusNotFound, "command not found")
			return
		}
		if err != nil {
			writeAPIError(w, http.StatusInternalServerError, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"command": command})
	case http.MethodDelete:
		command, err := s.store.CancelCommand(r.Context(), id, now)
		if errors.Is(err, ErrCommandNotFound) {
			writeAPIError(w, http.StatusNotFound, "command not found")
			return
		}
		if err != nil {
			writeAPIError(w, http.StatusInternalServerError, err.Error())
			return
		}
		s.broadcastCommands()
		writeJSON(w, http.StatusOK, map[string]any{"command": command})
	default:
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
	}
}
