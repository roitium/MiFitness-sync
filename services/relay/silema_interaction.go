package main

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"mime"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"
	"unicode/utf8"
)

const migrationV8 = `
ALTER TABLE commands ADD COLUMN delivery_once INTEGER NOT NULL DEFAULT 0;
CREATE TABLE silema_interaction_settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  poke_enabled INTEGER NOT NULL DEFAULT 0,
  poke_vibrate INTEGER NOT NULL DEFAULT 0,
  feed_enabled INTEGER NOT NULL DEFAULT 0,
  feed_vibrate INTEGER NOT NULL DEFAULT 0,
  quiet_start INTEGER NOT NULL DEFAULT 0 CHECK (quiet_start BETWEEN 0 AND 1439),
  quiet_end INTEGER NOT NULL DEFAULT 540 CHECK (quiet_end BETWEEN 0 AND 1439)
);
INSERT INTO silema_interaction_settings (id) VALUES (1);
CREATE TABLE silema_interaction_attempts (
  kind TEXT NOT NULL,
  source_key TEXT NOT NULL,
  attempted_at INTEGER NOT NULL
);
CREATE INDEX idx_silema_interaction_time ON silema_interaction_attempts (attempted_at);
`

const visitorWindow = 24 * time.Hour
const visitorCommandTTL = time.Hour
const visitorMessageLimit = 60

// visitorUnlimited is the sentinel for a disabled limit or cooldown. Any
// non-negative value keeps the corresponding constraint active.
const visitorUnlimited = -1

type visitorConfig struct {
	origin, hostname, siteKey, secret string
	proxySecret                       string
	trustedProxies                    []netip.Prefix
	verifyClient                      *http.Client
}

func loadVisitorConfig() (visitorConfig, error) {
	cfg := visitorConfig{
		origin:      strings.TrimRight(strings.TrimSpace(os.Getenv("RELAY_SILEMA_ORIGIN")), "/"),
		siteKey:     strings.TrimSpace(os.Getenv("RELAY_TURNSTILE_SITE_KEY")),
		secret:      strings.TrimSpace(os.Getenv("RELAY_TURNSTILE_SECRET_KEY")),
		proxySecret: strings.TrimSpace(os.Getenv("RELAY_SILEMA_PROXY_SECRET")),
	}
	if cfg.origin != "" || cfg.siteKey != "" || cfg.secret != "" {
		u, err := url.Parse(cfg.origin)
		if err != nil || u.Scheme != "https" || u.Hostname() == "" || cfg.origin != "https://"+u.Host ||
			cfg.siteKey == "" || cfg.secret == "" {
			return cfg, errors.New("configure an HTTPS RELAY_SILEMA_ORIGIN and both RELAY_TURNSTILE keys together")
		}
		cfg.hostname = u.Hostname()
	}
	for _, value := range strings.FieldsFunc(os.Getenv("RELAY_SILEMA_TRUSTED_PROXIES"), func(r rune) bool {
		return r == ',' || unicode.IsSpace(r)
	}) {
		prefix, err := netip.ParsePrefix(value)
		if err != nil || prefix.Bits() == 0 {
			return cfg, fmt.Errorf("invalid trusted proxy CIDR %q", value)
		}
		cfg.trustedProxies = append(cfg.trustedProxies, prefix)
	}
	return cfg, nil
}

func (cfg visitorConfig) configured() bool {
	return cfg.origin != "" && cfg.hostname != "" && cfg.siteKey != "" && cfg.secret != ""
}

func (cfg visitorConfig) proxySecretValid(r *http.Request) bool {
	if cfg.proxySecret == "" {
		return false
	}
	values := r.Header.Values("X-Silema-Proxy-Secret")
	if len(values) != 1 {
		return false
	}
	return subtle.ConstantTimeCompare([]byte(values[0]), []byte(cfg.proxySecret)) == 1
}

func forwardedClientIP(r *http.Request, header string) (netip.Addr, bool) {
	values := r.Header.Values(header)
	if len(values) != 1 {
		return netip.Addr{}, false
	}
	client, err := netip.ParseAddr(values[0])
	if err != nil || client.Zone() != "" {
		return netip.Addr{}, false
	}
	return client.Unmap(), true
}

func (cfg visitorConfig) source(r *http.Request) (netip.Addr, bool) {
	if cfg.proxySecret != "" {
		if !cfg.proxySecretValid(r) {
			return netip.Addr{}, false
		}
		// Cloudflare may rewrite CF-Connecting-IP on Worker-to-origin subrequests
		// to a Cloudflare address. The Worker carries the real visitor IP in a
		// dedicated header instead, protected by the proxy secret.
		return forwardedClientIP(r, "X-Silema-Client-IP")
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return netip.Addr{}, false
	}
	peer, err := netip.ParseAddr(host)
	if err != nil {
		return netip.Addr{}, false
	}
	peer = peer.Unmap()
	for _, prefix := range cfg.trustedProxies {
		if prefix.Contains(peer) {
			return forwardedClientIP(r, "CF-Connecting-IP")
		}
	}
	return peer, peer.Zone() == ""
}

func visitorSourceKey(ip netip.Addr, secret string) string {
	if ip.Is6() {
		ip = netip.PrefixFrom(ip, 64).Masked().Addr()
	}
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte("silema-interaction:" + ip.String()))
	return hex.EncodeToString(mac.Sum(nil))
}

type visitorIngress struct {
	mu              sync.Mutex
	minute          int64
	total           int
	counts          map[string]int
	totalPerMinute  int
	sourcePerMinute int
}

func (g *visitorIngress) allow(source string, now int64) int {
	g.mu.Lock()
	defer g.mu.Unlock()
	minute := now / 60000
	if minute != g.minute || g.counts == nil {
		g.minute, g.total, g.counts = minute, 0, make(map[string]int)
	}
	if (g.totalPerMinute >= 0 && g.total >= g.totalPerMinute) ||
		(g.sourcePerMinute >= 0 && g.counts[source] >= g.sourcePerMinute) {
		return int(60 - now/1000%60)
	}
	g.total++
	g.counts[source]++
	return 0
}

type visitorSettings struct {
	PokeEnabled bool `json:"poke_enabled"`
	PokeVibrate bool `json:"poke_vibrate"`
	FeedEnabled bool `json:"feed_enabled"`
	FeedVibrate bool `json:"feed_vibrate"`
	QuietStart  int  `json:"quiet_start"`
	QuietEnd    int  `json:"quiet_end"`
}

func (s *Store) visitorSettings(ctx context.Context) (visitorSettings, error) {
	var v visitorSettings
	err := s.db.QueryRowContext(ctx, `SELECT poke_enabled, poke_vibrate, feed_enabled, feed_vibrate, quiet_start, quiet_end
	  FROM silema_interaction_settings WHERE id = 1`).Scan(&v.PokeEnabled, &v.PokeVibrate, &v.FeedEnabled, &v.FeedVibrate,
		&v.QuietStart, &v.QuietEnd)
	return v, err
}

func (s *Relay) handleVisitorSettings(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	ctx := r.Context()
	if r.Method == http.MethodPost {
		var v struct {
			PokeEnabled *bool `json:"poke_enabled"`
			PokeVibrate *bool `json:"poke_vibrate"`
			FeedEnabled *bool `json:"feed_enabled"`
			FeedVibrate *bool `json:"feed_vibrate"`
			QuietStart  *int  `json:"quiet_start"`
			QuietEnd    *int  `json:"quiet_end"`
		}
		if decodeVisitorJSON(w, r, &v) != nil || v.PokeEnabled == nil || v.PokeVibrate == nil ||
			v.FeedEnabled == nil || v.FeedVibrate == nil || !validVisitorMinute(v.QuietStart) || !validVisitorMinute(v.QuietEnd) {
			writeAPIError(w, http.StatusBadRequest, "invalid settings")
			return
		}
		s.visitorSendMu.Lock()
		defer s.visitorSendMu.Unlock()
		if _, err := s.store.db.ExecContext(ctx, `UPDATE silema_interaction_settings
		  SET poke_enabled = ?, poke_vibrate = ?, feed_enabled = ?, feed_vibrate = ?, quiet_start = ?, quiet_end = ? WHERE id = 1`,
			*v.PokeEnabled, *v.PokeVibrate, *v.FeedEnabled, *v.FeedVibrate, *v.QuietStart, *v.QuietEnd); err != nil {
			s.visitorError(w, err)
			return
		}
	} else if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	settings, err := s.store.visitorSettings(ctx)
	if err != nil {
		s.visitorError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, struct {
		visitorSettings
		Configured bool `json:"configured"`
	}{settings, s.cfg.Visitor.configured()})
}

func validVisitorMinute(minute *int) bool {
	return minute != nil && *minute >= 0 && *minute < 24*60
}

func (v visitorSettings) quietAt(now int64) bool {
	local := time.UnixMilli(now).In(statusLocation)
	minute := local.Hour()*60 + local.Minute()
	if v.QuietStart <= v.QuietEnd {
		return minute >= v.QuietStart && minute < v.QuietEnd
	}
	return minute >= v.QuietStart || minute < v.QuietEnd
}

type visitorPolicy struct {
	maximum               int
	sourceCooldownMinutes int
}

func (p visitorPolicy) maxLimited() bool {
	return p.maximum >= 0
}

func (p visitorPolicy) sourceCooldown() time.Duration {
	if p.sourceCooldownMinutes <= 0 {
		return 0
	}
	return time.Duration(p.sourceCooldownMinutes) * time.Minute
}

// maximum is the shared rolling 24-hour site-wide action count. Cooldowns are
// isolated per source; there is no shared cross-visitor cooldown. A negative
// value (visitorUnlimited) disables the corresponding constraint.
var visitorPolicies = map[string]visitorPolicy{
	"poke": {maximum: visitorUnlimited, sourceCooldownMinutes: visitorUnlimited},
	"feed": {maximum: visitorUnlimited, sourceCooldownMinutes: visitorUnlimited},
}

type visitorQuota struct {
	Remaining  int   `json:"remaining"`
	RetryAfter int64 `json:"retry_after"`
	Available  bool  `json:"available"`
}

type visitorView struct {
	Poke    visitorQuota `json:"poke"`
	Feed    visitorQuota `json:"feed"`
	SiteKey string       `json:"site_key,omitempty"`
	Code    string       `json:"code,omitempty"`
}

func (v visitorView) quota(kind string) visitorQuota {
	if kind == "poke" {
		return v.Poke
	}
	return v.Feed
}

type visitorQuotaReader interface {
	QueryContext(context.Context, string, ...any) (*sql.Rows, error)
}

func visitorQuotas(ctx context.Context, db visitorQuotaReader, source string, now int64) (visitorView, error) {
	rows, err := db.QueryContext(ctx, `SELECT kind, source_key, attempted_at FROM silema_interaction_attempts
	  WHERE attempted_at > ? ORDER BY attempted_at DESC`, now-visitorWindow.Milliseconds())
	if err != nil {
		return visitorView{}, err
	}
	defer rows.Close()
	counts := map[string]int{}
	until := map[string]int64{}
	for rows.Next() {
		var kind, key string
		var attempted int64
		if err := rows.Scan(&kind, &key, &attempted); err != nil {
			return visitorView{}, err
		}
		p := visitorPolicies[kind]
		counts[kind]++
		var end int64
		if cooldown := p.sourceCooldown(); cooldown > 0 && key == source {
			end = attempted + cooldown.Milliseconds()
		}
		if p.maxLimited() && counts[kind] == p.maximum {
			end = max(end, attempted+visitorWindow.Milliseconds())
		}
		until[kind] = max(until[kind], end)
	}
	quota := func(kind string) visitorQuota {
		p := visitorPolicies[kind]
		remaining := p.maximum
		if p.maxLimited() {
			remaining = max(0, p.maximum-counts[kind])
		}
		return visitorQuota{
			Remaining:  remaining,
			RetryAfter: (max(0, until[kind]-now) + 999) / 1000,
		}
	}
	return visitorView{Poke: quota("poke"), Feed: quota("feed")}, rows.Err()
}

func (s *Relay) visitorAvailable(ctx context.Context, settings visitorSettings, now int64) (bool, error) {
	if !s.cfg.Visitor.configured() || settings.quietAt(now) || (!settings.PokeEnabled && !settings.FeedEnabled) {
		return false, nil
	}
	state, err := s.store.GetSilemaState(ctx)
	if err != nil || state.Private || state.SleepState == "sleeping" {
		return false, err
	}
	latest, err := s.store.GetLatest(ctx)
	if err != nil {
		return false, err
	}
	if latestValidFieldTS(latest) <= 0 {
		return false, nil
	}
	if field, ok := latest.State["sleep_state"]; ok && !field.Stale {
		if field.Value == "sleeping" || field.Value == "asleep" {
			return false, nil
		}
	}
	// Interactions are queued persistently, so being offline or unworn must not
	// disable them; only privacy, quiet hours, sleep, and settings apply here.
	return true, nil
}

func (s *Relay) visitorView(ctx context.Context, source string, now int64) (visitorView, visitorSettings, error) {
	settings, err := s.store.visitorSettings(ctx)
	if err != nil {
		return visitorView{}, settings, err
	}
	available, err := s.visitorAvailable(ctx, settings, now)
	if err != nil {
		return visitorView{}, settings, err
	}
	view, err := visitorQuotas(ctx, s.store.db, source, now)
	s.setVisitorAvailability(&view, settings, available)
	return view, settings, err
}

func (s *Relay) setVisitorAvailability(view *visitorView, settings visitorSettings, available bool) {
	view.Poke.Available = available && settings.PokeEnabled
	view.Feed.Available = available && settings.FeedEnabled
	if view.Poke.Available || view.Feed.Available {
		view.SiteKey = s.cfg.Visitor.siteKey
	}
}

func decodeVisitorJSON(w http.ResponseWriter, r *http.Request, value any) error {
	media, _, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
	if err != nil || media != "application/json" {
		return errors.New("expected JSON")
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 4096))
	if err != nil || !utf8.Valid(body) {
		return errors.New("invalid body")
	}
	dec := json.NewDecoder(strings.NewReader(string(body)))
	dec.DisallowUnknownFields()
	if err := dec.Decode(value); err != nil {
		return err
	}
	if err := dec.Decode(new(any)); err != io.EOF {
		return errors.New("unexpected data after JSON")
	}
	return nil
}

func validateVisitorMessage(kind, message string) bool {
	if kind == "poke" {
		return message == ""
	}
	return message != "" && utf8.RuneCountInString(message) <= visitorMessageLimit &&
		!strings.ContainsFunc(message, func(r rune) bool { return unicode.IsControl(r) && r != '\n' })
}

func (s *Relay) visitorError(w http.ResponseWriter, err error) {
	log.Printf("public interaction: %v", err)
	writeJSON(w, http.StatusServiceUnavailable, visitorView{Code: "unavailable"})
}

func writeVisitorResult(w http.ResponseWriter, status int, view visitorView, code string, retry int64) {
	if retry > 0 {
		w.Header().Set("Retry-After", strconv.FormatInt(retry, 10))
	}
	view.Code = code
	writeJSON(w, status, view)
}

func (s *Relay) handleVisitorInteraction(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	ctx := r.Context()
	now := s.now()
	if r.Method != http.MethodGet && r.Method != http.MethodPost {
		w.Header().Set("Allow", "GET, POST")
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	ip, validIP := s.cfg.Visitor.source(r)
	if !validIP {
		writeVisitorResult(w, http.StatusServiceUnavailable, visitorView{}, "unavailable", 0)
		return
	}
	source := visitorSourceKey(ip, s.cfg.Token)
	if r.Method == http.MethodGet {
		view, _, err := s.visitorView(ctx, source, now)
		if err != nil {
			s.visitorError(w, err)
			return
		}
		writeJSON(w, http.StatusOK, view)
		return
	}
	if !s.cfg.Visitor.configured() {
		writeVisitorResult(w, http.StatusConflict, visitorView{}, "unavailable", 0)
		return
	}
	if r.Header.Get("Origin") != s.cfg.Visitor.origin {
		writeAPIError(w, http.StatusForbidden, "invalid origin")
		return
	}
	if retry := s.visitorIngress.allow(source, now); retry > 0 {
		w.Header().Set("Retry-After", strconv.Itoa(retry))
		writeAPIError(w, http.StatusTooManyRequests, "rate limited")
		return
	}
	var request struct {
		Kind    string `json:"kind"`
		Message string `json:"message"`
		Token   string `json:"token"`
	}
	if err := decodeVisitorJSON(w, r, &request); err != nil {
		writeAPIError(w, http.StatusBadRequest, "invalid body")
		return
	}
	request.Message = strings.TrimSpace(request.Message)
	if _, valid := visitorPolicies[request.Kind]; !valid || !validateVisitorMessage(request.Kind, request.Message) ||
		request.Token == "" || len(request.Token) > 2048 {
		writeAPIError(w, http.StatusBadRequest, "invalid interaction")
		return
	}
	view, _, err := s.visitorView(ctx, source, now)
	if err != nil {
		s.visitorError(w, err)
		return
	}
	if writeVisitorBlock(w, view, request.Kind) {
		return
	}
	verified, err := s.cfg.Visitor.verify(ctx, ip, request.Kind, request.Token)
	if err != nil {
		s.visitorError(w, err)
		return
	}
	if !verified {
		writeVisitorResult(w, http.StatusForbidden, view, "verification_failed", 0)
		return
	}

	s.visitorSendMu.Lock()
	defer s.visitorSendMu.Unlock()
	now = s.now()
	dc := s.hub.Device()
	view, settings, err := s.visitorView(ctx, source, now)
	if err != nil {
		s.visitorError(w, err)
		return
	}
	if writeVisitorBlock(w, view, request.Kind) {
		return
	}
	action := visitorAction(request.Kind, request.Message, settings)
	command, view, err := s.store.reserveVisitorCommand(ctx, request.Kind, source, action, now)
	if err != nil {
		s.visitorError(w, err)
		return
	}
	s.setVisitorAvailability(&view, settings, true)
	if command == nil {
		writeVisitorBlock(w, view, request.Kind)
		return
	}
	code := "queued"
	if dc != nil {
		sendCtx, cancel := context.WithTimeout(ctx, 2*time.Second)
		if err := s.deliverQueuedCommands(sendCtx, dc); err != nil {
			log.Printf("public interaction delivery: %v", err)
		}
		cancel()
		if current, err := s.store.GetCommand(ctx, command.ID, now); err == nil && current.Status != "queued" {
			code = "sent"
		}
	}
	writeVisitorResult(w, http.StatusAccepted, view, code, 0)
}

func writeVisitorBlock(w http.ResponseWriter, view visitorView, kind string) bool {
	quota := view.quota(kind)
	switch {
	case !quota.Available:
		writeVisitorResult(w, http.StatusConflict, view, "unavailable", 0)
	case quota.RetryAfter > 0:
		writeVisitorResult(w, http.StatusTooManyRequests, view, "rate_limited", quota.RetryAfter)
	default:
		return false
	}
	return true
}

func visitorAction(kind, message string, settings visitorSettings) json.RawMessage {
	title, body, vibrate := "有人戳了一下你！", "", settings.PokeVibrate
	if kind == "feed" {
		title, body, vibrate = "有人投喂了你！", message, settings.FeedVibrate
	}
	action, _ := json.Marshal(struct {
		Type    string `json:"type"`
		Source  string `json:"source"`
		Title   string `json:"title"`
		Body    string `json:"body,omitempty"`
		Vibrate bool   `json:"vibrate"`
	}{"notify", title, "似了吗", body, vibrate})
	return action
}

func (s *Store) reserveVisitorCommand(ctx context.Context, kind, source string, action json.RawMessage, now int64) (*Command, visitorView, error) {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return nil, visitorView{}, err
	}
	defer tx.Rollback()
	// Take the write lock before reading quotas so the reservation is atomic across connections.
	if _, err := tx.ExecContext(ctx, `DELETE FROM silema_interaction_attempts WHERE attempted_at <= ?`,
		now-visitorWindow.Milliseconds()); err != nil {
		return nil, visitorView{}, err
	}
	view, err := visitorQuotas(ctx, tx, source, now)
	if err != nil || view.quota(kind).RetryAfter > 0 {
		return nil, view, err
	}
	command := &Command{
		ID: newCommandID(), Action: action, CreatedAt: now,
		ExpiresAt: now + visitorCommandTTL.Milliseconds(),
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO silema_interaction_attempts (kind, source_key, attempted_at)
	  VALUES (?, ?, ?)`, kind, source, now); err != nil {
		return nil, visitorView{}, err
	}
	// Store the full notification and enqueue it like any other command so an
	// offline device receives it after reconnecting, while retaining the history.
	if _, err := tx.ExecContext(ctx, `INSERT INTO commands
	  (id, action_json, source, status, created_at, sent_at, expires_at, completed_at, error, updated_at)
	  VALUES (?, ?, ?, 'queued', ?, 0, ?, 0, '', ?)`,
		command.ID, string(action), "silema-"+kind, now, command.ExpiresAt, now); err != nil {
		return nil, visitorView{}, err
	}
	view, err = visitorQuotas(ctx, tx, source, now)
	if err != nil {
		return nil, visitorView{}, err
	}
	if err := tx.Commit(); err != nil {
		return nil, visitorView{}, err
	}
	return command, view, nil
}

var visitorVerifyClient = &http.Client{
	Timeout:       5 * time.Second,
	CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
}

func (cfg visitorConfig) verify(ctx context.Context, ip netip.Addr, kind, token string) (bool, error) {
	form := url.Values{"secret": {cfg.secret}, "response": {token}, "remoteip": {ip.String()}}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost,
		"https://challenges.cloudflare.com/turnstile/v0/siteverify", strings.NewReader(form.Encode()))
	if err != nil {
		return false, err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	client := cfg.verifyClient
	if client == nil {
		client = visitorVerifyClient
	}
	res, err := client.Do(req)
	if err != nil {
		return false, err
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		return false, fmt.Errorf("Turnstile returned HTTP %d", res.StatusCode)
	}
	var result struct {
		Success  bool   `json:"success"`
		Hostname string `json:"hostname"`
		Action   string `json:"action"`
	}
	if err := json.NewDecoder(io.LimitReader(res.Body, 8192)).Decode(&result); err != nil {
		return false, err
	}
	return result.Success && strings.EqualFold(result.Hostname, cfg.hostname) && result.Action == "silema_"+kind, nil
}
