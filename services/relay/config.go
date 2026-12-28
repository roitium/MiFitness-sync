package main

import (
	"context"
	"embed"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
)

//go:embed web/index.html
var webIndexHTML []byte

//go:embed web/silema.html
var silemaHTML []byte

//go:embed web/assets/silema/*.png web/assets/silema/*.js web/assets/sonner/*.js web/assets/sonner/*.css
var silemaAssetFS embed.FS

type Relay struct {
	cfg   Config
	store *Store
	hub   *Hub
	now   func() int64

	touchMu          sync.Mutex
	lastTouchPersist time.Time

	timingMu     sync.Mutex
	latestTiming Timing

	publicMu        sync.Mutex
	publicNotify    chan struct{}
	publicRefresh   chan struct{}
	publicRefreshMu sync.Mutex
	publicCacheMu   sync.RWMutex
	publicCache     publicCache
	visitorSendMu   sync.Mutex
	visitorIngress  visitorIngress
}

func NewRelay(cfg Config, store *Store) *Relay {
	if len(cfg.incidentCopy.SleepEnter.Titles) == 0 {
		cfg.incidentCopy = defaultIncidentTemplates
	}
	relay := &Relay{
		cfg:           cfg,
		store:         store,
		hub:           NewHub(),
		now:           nowMillis,
		publicNotify:  make(chan struct{}),
		publicRefresh: make(chan struct{}, 1),
		visitorIngress: visitorIngress{
			totalPerMinute:  visitorUnlimited,
			sourcePerMinute: visitorUnlimited,
		},
	}
	go relay.commandExpiryLoop()
	go relay.publicRefreshLoop()
	return relay
}

func (s *Relay) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/", s.handleWeb)
	mux.HandleFunc("/silema", s.handleSilemaPage)
	mux.HandleFunc("/healthz", s.handleHealth)

	public := func(next http.Handler) http.Handler {
		return s.requireSilemaProxy(next)
	}
	private := func(next http.Handler) http.Handler {
		return s.withCORS(s.requireAuth(next))
	}

	mux.Handle("/api/private/privacy", private(http.HandlerFunc(s.handlePrivacy)))
	mux.Handle("/api/private/incidents", private(http.HandlerFunc(s.handleIncidents)))
	mux.Handle("/api/private/incidents/", private(http.HandlerFunc(s.handleIncidents)))
	mux.Handle("/api/private/silema/interaction", private(http.HandlerFunc(s.handleVisitorSettings)))
	mux.Handle("/api/private/latest", private(http.HandlerFunc(s.handleLatest)))
	mux.Handle("/api/private/history", private(http.HandlerFunc(s.handleHistory)))
	mux.Handle("/api/private/daily", private(http.HandlerFunc(s.handleDaily)))
	mux.Handle("/api/private/commands", private(http.HandlerFunc(s.handleCommands)))
	mux.Handle("/api/private/commands/", private(http.HandlerFunc(s.handleCommands)))
	mux.Handle("/api/private/", private(http.NotFoundHandler()))
	mux.Handle("/api/private", private(http.NotFoundHandler()))

	mux.Handle("/api/public/silema", public(http.HandlerFunc(s.handlePublicSilema)))
	mux.Handle("/api/public/silema/stream", public(http.HandlerFunc(s.handlePublicSilemaStream)))
	mux.Handle("/api/public/silema/assets/", public(http.HandlerFunc(s.handlePublicSilemaAsset)))
	mux.Handle("/api/public/silema/interaction", public(http.HandlerFunc(s.handleVisitorInteraction)))
	mux.Handle("/api/public/status", public(http.HandlerFunc(s.handlePublicStatusPage)))
	mux.Handle("/api/public/status/stream", public(http.HandlerFunc(s.handlePublicStatusStream)))
	mux.Handle("/api/public/", public(http.NotFoundHandler()))
	mux.Handle("/api/public", public(http.NotFoundHandler()))

	mux.Handle("/ws/device", private(http.HandlerFunc(s.handleDeviceWS)))
	mux.Handle("/ws/client", private(http.HandlerFunc(s.handleClientWS)))
	return mux
}

func nowMillis() int64 {
	return time.Now().UnixMilli()
}

func (s *Relay) tokenFromRequest(r *http.Request) string {
	auth := r.Header.Get("Authorization")
	if len(auth) > 7 && strings.EqualFold(auth[:7], "Bearer ") {
		return strings.TrimSpace(auth[7:])
	}
	return r.URL.Query().Get("token")
}

func (s *Relay) tokenValid(got string) bool {
	if got == "" || s.cfg.Token == "" {
		return false
	}
	if len(got) != len(s.cfg.Token) {
		return false
	}
	var diff byte
	for i := 0; i < len(got); i++ {
		diff |= got[i] ^ s.cfg.Token[i]
	}
	return diff == 0
}

func (s *Relay) requireAuth(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !s.tokenValid(s.tokenFromRequest(r)) {
			writeAPIError(w, http.StatusUnauthorized, "unauthorized")
			return
		}
		next.ServeHTTP(w, r)
	})
}

func (s *Relay) requireSilemaProxy(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if s.cfg.Visitor.proxySecret != "" && !s.cfg.Visitor.proxySecretValid(r) {
			w.Header().Set("Cache-Control", "no-store")
			w.Header().Set("X-Content-Type-Options", "nosniff")
			writeAPIError(w, http.StatusUnauthorized, "unauthorized")
			return
		}
		next.ServeHTTP(w, r)
	})
}

func (s *Relay) originAllowed(r *http.Request) bool {
	origin := strings.TrimSpace(r.Header.Get("Origin"))
	if origin == "" {
		return true
	}
	for _, allowed := range s.cfg.AllowedOrigins {
		if allowed == "*" {
			return true
		}
		if strings.EqualFold(strings.TrimRight(origin, "/"), strings.TrimRight(allowed, "/")) {
			return true
		}
	}
	u, err := url.Parse(origin)
	if err == nil && strings.EqualFold(u.Host, r.Host) {
		return true
	}
	return false
}

func (s *Relay) withCORS(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		origin := strings.TrimSpace(r.Header.Get("Origin"))
		if origin != "" && s.originAllowed(r) {
			w.Header().Set("Access-Control-Allow-Origin", origin)
			w.Header().Set("Vary", "Origin")
			w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type")
			w.Header().Set("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS")
		}
		if r.Method == http.MethodOptions {
			if origin != "" && !s.originAllowed(r) {
				http.Error(w, "origin not allowed", http.StatusForbidden)
				return
			}
			w.WriteHeader(http.StatusNoContent)
			return
		}
		next.ServeHTTP(w, r)
	})
}

func writeJSON(w http.ResponseWriter, status int, value any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(value)
}

func writeAPIError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]any{"error": message})
}

func (s *Relay) handleWeb(w http.ResponseWriter, r *http.Request) {
	if r.URL.Path != "/" && r.URL.Path != "/index.html" {
		http.NotFound(w, r)
		return
	}
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.WriteHeader(http.StatusOK)
	if r.Method == http.MethodGet {
		_, _ = w.Write(webIndexHTML)
	}
}

func (s *Relay) handleHealth(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Relay) handleLatest(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	rec, err := s.store.GetLatest(r.Context())
	if err != nil {
		log.Printf("latest query failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to read latest snapshot")
		return
	}
	s.overlayTiming(rec)
	writeJSON(w, http.StatusOK, rec.Public(s.hub.Online(), s.now()))
}

func (s *Relay) overlayTiming(rec *LatestRecord) {
	if rec == nil {
		return
	}
	s.timingMu.Lock()
	t := s.latestTiming
	s.timingMu.Unlock()
	if t.ReceivedAt > 0 && t.ReceivedAt >= rec.Timing.ReceivedAt {
		rec.Timing = t
	}
}

func (s *Relay) setLatestTiming(t Timing) {
	s.timingMu.Lock()
	if t.ReceivedAt >= s.latestTiming.ReceivedAt {
		s.latestTiming = t
	}
	s.timingMu.Unlock()
}

func (s *Relay) persistTiming(ctx context.Context, t Timing) {
	s.timingMu.Lock()
	defer s.timingMu.Unlock()
	if t.ReceivedAt < s.latestTiming.ReceivedAt {
		return
	}
	s.latestTiming = t
	if err := s.store.SaveTiming(ctx, t); err != nil {
		log.Printf("timing persist failed: %v", err)
	}
}

func parseOptionalInt64(q url.Values, key string) (int64, bool, error) {
	raw := strings.TrimSpace(q.Get(key))
	if raw == "" {
		return 0, false, nil
	}
	n, err := strconv.ParseInt(raw, 10, 64)
	if err != nil {
		return 0, false, fmt.Errorf("%s must be an integer", key)
	}
	return n, true, nil
}

func parseLimit(q url.Values, def int) (int, error) {
	raw := strings.TrimSpace(q.Get("limit"))
	if raw == "" {
		return def, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n <= 0 {
		return 0, fmt.Errorf("limit must be a positive integer")
	}
	if n > 1000 {
		n = 1000
	}
	return n, nil
}

func parseDate(q url.Values, key string) (string, error) {
	raw := strings.TrimSpace(q.Get(key))
	if raw == "" {
		return "", nil
	}
	if _, err := time.Parse("2006-01-02", raw); err != nil {
		return "", fmt.Errorf("%s must be YYYY-MM-DD", key)
	}
	return raw, nil
}

func (s *Relay) handleHistory(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	q := r.URL.Query()
	filter := HistoryFilter{Kind: strings.TrimSpace(q.Get("kind")), Name: strings.TrimSpace(q.Get("name"))}
	if filter.Kind != "" && filter.Kind != "metric" && filter.Kind != "state" && filter.Kind != "event" {
		writeAPIError(w, http.StatusBadRequest, "kind must be metric, state, or event")
		return
	}
	if len(filter.Name) > 128 {
		writeAPIError(w, http.StatusBadRequest, "name is too long")
		return
	}
	var err error
	if filter.From, _, err = parseOptionalInt64(q, "from"); err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	if filter.To, _, err = parseOptionalInt64(q, "to"); err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	if filter.From > 0 && filter.To > 0 && filter.From > filter.To {
		writeAPIError(w, http.StatusBadRequest, "from must not exceed to")
		return
	}
	if filter.Limit, err = parseLimit(q, 200); err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	cursor := strings.TrimSpace(q.Get("cursor"))
	if cursor != "" {
		parts := strings.SplitN(cursor, ":", 2)
		if len(parts) != 2 {
			writeAPIError(w, http.StatusBadRequest, "cursor must be <source_ts>:<id>")
			return
		}
		ts, err1 := strconv.ParseInt(parts[0], 10, 64)
		id, err2 := strconv.ParseInt(parts[1], 10, 64)
		if err1 != nil || err2 != nil || id <= 0 {
			writeAPIError(w, http.StatusBadRequest, "invalid cursor")
			return
		}
		filter.HasCursor = true
		filter.CursorTS = ts
		filter.CursorID = id
	}
	page, err := s.store.QueryHistory(r.Context(), filter)
	if err != nil {
		log.Printf("history query failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to query history")
		return
	}
	writeJSON(w, http.StatusOK, page)
}

func (s *Relay) handleDaily(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	q := r.URL.Query()
	localDate := q.Get("local_date")
	if localDate == "" {
		localDate = q.Get("date")
	}
	if localDate != "" {
		if _, err := time.Parse("2006-01-02", localDate); err != nil {
			writeAPIError(w, http.StatusBadRequest, "local_date must be YYYY-MM-DD")
			return
		}
	}
	fromKey := "from"
	if q.Get(fromKey) == "" && q.Get("from_date") != "" {
		fromKey = "from_date"
	}
	toKey := "to"
	if q.Get(toKey) == "" && q.Get("to_date") != "" {
		toKey = "to_date"
	}
	from, err := parseDate(q, fromKey)
	if err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	to, err := parseDate(q, toKey)
	if err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	if from != "" && to != "" && from > to {
		writeAPIError(w, http.StatusBadRequest, "from must not exceed to")
		return
	}
	latestOnly, err := parseBoolQuery(q.Get("latest"))
	if err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	limit, err := parseLimit(q, 200)
	if err != nil {
		writeAPIError(w, http.StatusBadRequest, err.Error())
		return
	}
	items, err := s.store.QueryDaily(r.Context(), DailyFilter{
		LocalDate: localDate, FromDate: from, ToDate: to,
		LatestOnly: latestOnly, Limit: limit,
	})
	if err != nil {
		log.Printf("daily query failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to query daily summary")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": items})
}

func parseBoolQuery(raw string) (bool, error) {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "", "0", "false", "no":
		return false, nil
	case "1", "true", "yes":
		return true, nil
	default:
		return false, fmt.Errorf("boolean parameter must be true/false or 1/0")
	}
}

func acceptWS(w http.ResponseWriter, r *http.Request, allowed bool) (*websocket.Conn, error) {
	if !allowed {
		http.Error(w, "origin not allowed", http.StatusForbidden)
		return nil, errors.New("origin not allowed")
	}
	return websocket.Accept(w, r, &websocket.AcceptOptions{InsecureSkipVerify: true})
}

func writeWSJSON(ctx context.Context, conn *websocket.Conn, value any) error {
	data, err := json.Marshal(value)
	if err != nil {
		return err
	}
	writeCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	return conn.Write(writeCtx, websocket.MessageText, data)
}

func (s *Relay) snapshotPayload(ctx context.Context) ([]byte, PublicLatest, error) {
	rec, err := s.store.GetLatest(ctx)
	if err != nil {
		return nil, PublicLatest{}, err
	}
	s.overlayTiming(rec)
	pub := rec.Public(s.hub.Online(), s.now())
	data, err := json.Marshal(pub)
	return data, pub, err
}

func (s *Relay) broadcastSnapshot(ctx context.Context) {
	data, _, err := s.snapshotPayload(ctx)
	if err != nil {
		log.Printf("snapshot build failed: %v", err)
		return
	}
	s.hub.Broadcast(data)
}

func (s *Relay) broadcastRecord(rec *LatestRecord) {
	if rec == nil {
		s.broadcastSnapshotBackground()
		return
	}
	s.overlayTiming(rec)
	data, err := json.Marshal(rec.Public(s.hub.Online(), s.now()))
	if err != nil {
		log.Printf("snapshot marshal failed: %v", err)
		return
	}
	s.hub.Broadcast(data)
	s.requestPublicRefresh()
}

func (s *Relay) broadcastSnapshotBackground() {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	rec, err := s.store.GetLatest(ctx)
	if err != nil {
		log.Printf("snapshot load failed: %v", err)
		return
	}
	s.broadcastRecord(rec)
}

func (s *Relay) sendDeviceError(ctx context.Context, dc *deviceConn, seq int64, err error) {
	_ = dc.writeFrame(ctx, map[string]any{
		"type": "error", "seq": seq, "ok": false, "error": err.Error(),
	})
}

func (s *Relay) writeDeviceAck(ctx context.Context, dc *deviceConn, msg *UplinkMessage, out *ApplyOutcome) {
	frame := map[string]any{
		"type": "ack", "seq": msg.Seq, "ok": true, "server_time": s.now(),
	}
	if out != nil {
		frame["timing"] = out.Timing
		if out.Latest != nil {
			frame["session_id"] = out.Latest.SessionID
			frame["version"] = out.Latest.Version
			frame["changed"] = out.Changed
		}
	}
	if msg.Type == "cmd_ack" {
		frame["cmd_id"] = msg.CmdID
	}
	_ = dc.writeFrame(ctx, frame)
}

func (s *Relay) handleDeviceWS(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	conn, err := acceptWS(w, r, s.originAllowed(r))
	if err != nil {
		return
	}
	conn.SetReadLimit(1 << 20)
	ctx := r.Context()
	dc := &deviceConn{conn: conn, connectedAt: s.now()}
	old := s.hub.SetDevice(dc)
	if old != nil {
		go func() {
			_ = old.conn.Close(websocket.StatusPolicyViolation, "replaced by newer device connection")
		}()
	}
	defer func() {
		if s.hub.ClearDevice(dc) {
			s.broadcastSnapshotBackground()
		}
		_ = conn.Close(websocket.StatusNormalClosure, "")
	}()

	_ = dc.writeFrame(ctx, map[string]any{
		"type": "connected", "ok": true, "online": true, "server_time": s.now(),
	})
	s.broadcastSnapshotBackground()
	s.deliverQueuedCommands(ctx, dc)

	for {
		typ, data, err := conn.Read(ctx)
		if err != nil {
			return
		}
		if typ != websocket.MessageText {
			continue
		}
		var msg UplinkMessage
		if err := json.Unmarshal(data, &msg); err != nil {
			s.sendDeviceError(ctx, dc, 0, fmt.Errorf("invalid json: %w", err))
			continue
		}
		if err := msg.Validate(); err != nil {
			s.sendDeviceError(ctx, dc, msg.Seq, err)
			continue
		}
		now := s.now()
		switch msg.Type {
		case "ping":
			needPersist := false
			s.touchMu.Lock()
			if s.lastTouchPersist.IsZero() || time.Since(s.lastTouchPersist) >= 30*time.Second {
				s.lastTouchPersist = time.Now()
				needPersist = true
			}
			s.touchMu.Unlock()
			if needPersist {
				if err := s.store.TouchSeen(ctx, now); err != nil {
					log.Printf("ping touch failed: %v", err)
				}
			}
			_ = dc.writeFrame(ctx, map[string]any{
				"type": "pong", "seq": msg.Seq, "server_time": now,
			})
		case "cmd_ack":
			out, err := s.store.Apply(ctx, &msg, now)
			if err != nil {
				s.sendDeviceError(ctx, dc, msg.Seq, err)
				continue
			}
			s.writeDeviceAck(ctx, dc, &msg, out)
			ok := msg.OK != nil && *msg.OK
			if _, err := s.store.AckCommand(ctx, msg.CmdID, ok, msg.Error, msg.RTTMs, now); err != nil && !errors.Is(err, ErrCommandNotFound) {
				log.Printf("command ack update failed: %v", err)
			} else if err == nil {
				s.broadcastCommands()
			}
		case "event":
			out, err := s.store.Apply(ctx, &msg, now)
			if err != nil {
				s.sendDeviceError(ctx, dc, msg.Seq, err)
				continue
			}
			timing := out.Timing
			timing.AckAt = s.now()
			out.Timing = timing
			s.writeDeviceAck(ctx, dc, &msg, out)
			timing.BroadcastAt = s.now()
			if out.Event != nil {
				eventData := msg.Data
				if len(out.EventData) > 0 {
					eventData = out.EventData
				}
				frame, err := json.Marshal(map[string]any{
					"type": "event", "name": msg.Name, "source_ts": msg.SourceTS,
					"source": msg.Source, "received_at": now, "data": json.RawMessage(eventData),
					"timing": timing,
				})
				if err == nil {
					s.hub.Broadcast(frame)
				}
			}
			s.broadcastRecord(out.Latest)
		case "snapshot", "update":
			out, err := s.store.Apply(ctx, &msg, now)
			if err != nil {
				s.sendDeviceError(ctx, dc, msg.Seq, err)
				continue
			}
			timing := out.Timing
			timing.AckAt = s.now()
			out.Timing = timing
			s.writeDeviceAck(ctx, dc, &msg, out)
			timing.BroadcastAt = s.now()
			out.Latest.Timing = timing
			s.setLatestTiming(timing)
			s.broadcastRecord(out.Latest)
			s.persistTiming(ctx, timing)
		case "keepalive":
			out, err := s.store.Apply(ctx, &msg, now)
			if err != nil {
				s.sendDeviceError(ctx, dc, msg.Seq, err)
				continue
			}
			s.writeDeviceAck(ctx, dc, &msg, out)
			s.broadcastRecord(out.Latest)
		}
	}
}

func (s *Relay) handleClientWS(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	conn, err := acceptWS(w, r, s.originAllowed(r))
	if err != nil {
		return
	}
	conn.SetReadLimit(1 << 20)
	ctx, cancel := context.WithCancel(r.Context())
	defer cancel()

	initial, _, err := s.snapshotPayload(ctx)
	if err != nil {
		log.Printf("client snapshot failed: %v", err)
		_ = conn.Close(websocket.StatusInternalError, "snapshot failed")
		return
	}
	c := newClientConn(conn)
	initialFrames := [][]byte{initial}
	if commandsFrame := s.commandsFrame(ctx); commandsFrame != nil {
		initialFrames = append(initialFrames, commandsFrame)
	}
	if !s.hub.AddClient(c, initialFrames...) {
		_ = conn.Close(websocket.StatusTryAgainLater, "client queue full")
		return
	}
	defer func() {
		s.hub.RemoveClient(c)
		_ = conn.Close(websocket.StatusNormalClosure, "")
	}()

	go s.clientWriter(ctx, c)

	for {
		typ, data, err := conn.Read(ctx)
		if err != nil {
			return
		}
		if typ != websocket.MessageText {
			continue
		}
		var probe struct {
			Type string `json:"type"`
			Seq  int64  `json:"seq,omitempty"`
		}
		if json.Unmarshal(data, &probe) == nil && probe.Type == "ping" {
			frame := map[string]any{"type": "pong", "server_time": s.now()}
			if probe.Seq > 0 {
				frame["seq"] = probe.Seq
			}
			pong, err := json.Marshal(frame)
			if err == nil {
				select {
				case c.send <- pong:
				default:
				}
			}
		}
	}
}

func (s *Relay) clientWriter(ctx context.Context, c *clientConn) {
	for {
		select {
		case <-ctx.Done():
			return
		case <-c.done:
			return
		case msg := <-c.send:
			writeCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
			err := c.conn.Write(writeCtx, websocket.MessageText, msg)
			cancel()
			if err != nil {
				c.stop()
				_ = c.conn.CloseNow()
				return
			}
		}
	}
}
