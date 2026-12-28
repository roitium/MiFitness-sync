package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

type visitorTestTransport func(*http.Request) (*http.Response, error)

func (f visitorTestTransport) RoundTrip(r *http.Request) (*http.Response, error) {
	return f(r)
}

func TestPublicSilemaInteraction(t *testing.T) {
	ctx := context.Background()
	now := time.Date(2026, 12, 24, 14, 0, 0, 0, statusLocation).UnixMilli()
	var verifies int
	relay := NewRelay(Config{Token: testToken, Visitor: visitorConfig{
		origin: "https://silema.example", hostname: "silema.example", siteKey: "public-key", secret: "private-key",
		verifyClient: &http.Client{Transport: visitorTestTransport(func(r *http.Request) (*http.Response, error) {
			verifies++
			if r.URL.Path != "/turnstile/v0/siteverify" || r.Method != http.MethodPost {
				t.Fatalf("unexpected verification request: %s %s", r.Method, r.URL)
			}
			raw, err := io.ReadAll(r.Body)
			if err != nil || !strings.Contains(string(raw), "secret=private-key") {
				t.Fatalf("invalid verification request: %v", err)
			}
			action := "silema_poke"
			if strings.Contains(string(raw), "response=feed") {
				action = "silema_feed"
			}
			hostname := "silema.example"
			if strings.Contains(string(raw), "response=wrong-host") {
				hostname = "other.example"
			}
			data := fmt.Sprintf(`{"success":true,"hostname":%q,"action":%q}`, hostname, action)
			return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(data))}, nil
		})},
	}}, openTestStore(t))
	relay.now = func() int64 { return now }
	server := httptest.NewServer(relay.Handler())
	t.Cleanup(server.Close)

	endpoint := "/api/public/silema/interaction"
	admin := "/api/private/silema/interaction"
	send := func(origin, body string, wantCode int) visitorView {
		t.Helper()
		req, err := http.NewRequest(http.MethodPost, server.URL+endpoint, bytes.NewBufferString(body))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Origin", origin)
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		var view visitorView
		if err := json.NewDecoder(resp.Body).Decode(&view); err != nil {
			t.Fatal(err)
		}
		if resp.StatusCode != wantCode {
			t.Fatalf("response = %d (%+v), want %d", resp.StatusCode, view, wantCode)
		}
		if resp.StatusCode == 429 && resp.Header.Get("Retry-After") == "" {
			t.Fatal("429 response is missing Retry-After")
		}
		return view
	}
	const origin = "https://silema.example"
	const poke = `{"kind":"poke","token":"poke"}`
	if code, _ := httpJSON(t, http.MethodGet, server.URL+admin, "", nil); code != 401 {
		t.Fatalf("admin route accepted anonymous request: %d", code)
	}
	if code, _ := httpJSON(t, http.MethodPost, server.URL+admin, testToken,
		[]byte(`{"poke_enabled":true,"poke_vibrate":false,"feed_enabled":true,"feed_vibrate":true,"quiet_start":0,"quiet_end":540}`)); code != 200 {
		t.Fatalf("saving settings returned %d", code)
	}
	send("https://other.example", poke, 403)
	send(origin, poke, 409)
	if verifies != 0 {
		t.Fatal("rejected requests reached Turnstile")
	}
	const message = "你好 👀"
	applyTest(t, relay.store, &UplinkMessage{
		Type: "snapshot", SessionID: "phone", Seq: 1, SourceTS: now,
		State: map[string]FieldValue{"worn": {Value: true, SourceTS: now}, "sleep_state": {Value: "awake", SourceTS: now}},
	}, now)
	if _, err := relay.store.SetSilemaSleepState(ctx, "awake", now); err != nil {
		t.Fatal(err)
	}
	wsURL := "ws" + strings.TrimPrefix(server.URL, "http") + "/ws/device?token=" + testToken
	device := dialWS(t, wsURL, nil)
	wsReadJSON(t, device)
	send(origin, `{"kind":"feed","token":"poke","message":"action mismatch"}`, 403)
	send(origin, `{"kind":"poke","token":"wrong-host"}`, 403)
	checkFrame := func(title, body string, vibrate bool) {
		t.Helper()
		cmd := wsReadJSON(t, device)["command"].(map[string]any)
		action := cmd["action"].(map[string]any)
		deliveredBody, _ := action["body"].(string)
		if action["type"] != "notify" || action["title"] != "似了吗" || action["source"] != title || deliveredBody != body || action["vibrate"] != vibrate {
			t.Fatalf("unexpected notification: %+v", action)
		}
		id, _ := cmd["id"].(string)
		if _, err := relay.store.AckCommand(ctx, id, true, "", nil, now); err != nil {
			t.Fatalf("ack command %s: %v", id, err)
		}
	}
	checkUnlimited := func(label string, view visitorView) {
		t.Helper()
		if view.Poke.Remaining != visitorUnlimited || view.Poke.RetryAfter != 0 ||
			view.Feed.Remaining != visitorUnlimited || view.Feed.RetryAfter != 0 {
			t.Fatalf("unexpected quota %s: %+v", label, view)
		}
	}
	for i := 0; i < 7; i++ {
		view := send(origin, poke, 202)
		checkUnlimited(fmt.Sprintf("after poke %d", i+1), view)
		if view.Code != "sent" {
			t.Fatalf("online poke code = %q, want sent", view.Code)
		}
		checkFrame("有人戳了一下你！", "", false)
	}
	for i := 0; i < 4; i++ {
		view := send(origin, fmt.Sprintf(`{"kind":"feed","token":"feed","message":%q}`, message), 202)
		checkUnlimited(fmt.Sprintf("after feed %d", i+1), view)
		if view.Code != "sent" {
			t.Fatalf("online feed code = %q, want sent", view.Code)
		}
		checkFrame("有人投喂了你！", message, true)
	}
	rows, err := relay.store.DeliverableCommands(ctx, now)
	if err != nil || len(rows) != 0 {
		t.Fatalf("public commands eligible for replay: %v %v", rows, err)
	}
	history, err := relay.store.ListCommands(ctx, 20, now)
	if err != nil || len(history) != 11 {
		t.Fatalf("unexpected command history: %v %v", history, err)
	}
	feedRows, pokeRows := 0, 0
	for _, command := range history {
		var action struct {
			Type   string `json:"type"`
			Source string `json:"source"`
			Title  string `json:"title"`
			Body   string `json:"body"`
		}
		if err := json.Unmarshal(command.Action, &action); err != nil {
			t.Fatalf("invalid command history action %q: %v", command.Action, err)
		}
		if action.Type != "notify" || action.Title != "似了吗" {
			t.Fatalf("unexpected notification action in history: %+v", action)
		}
		switch action.Source {
		case "有人戳了一下你！":
			pokeRows++
		case "有人投喂了你！":
			if action.Body != message {
				t.Fatalf("feed message missing from command history: %+v", action)
			}
			feedRows++
		default:
			t.Fatalf("unexpected notification source in history: %+v", action)
		}
	}
	if pokeRows != 7 || feedRows != 4 {
		t.Fatalf("command history poke=%d feed=%d, want 7 and 4", pokeRows, feedRows)
	}
	if code, _ := httpJSON(t, http.MethodPost, server.URL+admin, testToken,
		[]byte(`{"poke_enabled":true,"poke_vibrate":false,"feed_enabled":true,"feed_vibrate":true,"quiet_start":840,"quiet_end":900}`)); code != 200 {
		t.Fatalf("saving quiet hours returned %d", code)
	}
	quietView := send(origin, poke, 409)
	if quietView.Code != "unavailable" || quietView.Poke.Available || quietView.Feed.Available {
		t.Fatalf("quiet hours did not block interaction: %+v", quietView)
	}
	if code, _ := httpJSON(t, http.MethodPost, server.URL+admin, testToken,
		[]byte(`{"poke_enabled":true,"poke_vibrate":false,"feed_enabled":true,"feed_vibrate":true,"quiet_start":0,"quiet_end":540}`)); code != 200 {
		t.Fatalf("restoring quiet hours returned %d", code)
	}
	if _, err := relay.store.SetSilemaPrivate(ctx, true, now); err != nil {
		t.Fatal(err)
	}
	send(origin, poke, 409)
}

func TestPublicSilemaInteractionQueuesWhileOffline(t *testing.T) {
	ctx := context.Background()
	now := time.Date(2026, 12, 24, 14, 0, 0, 0, statusLocation).UnixMilli()
	relay := NewRelay(Config{Token: testToken, Visitor: visitorConfig{
		origin: "https://silema.example", hostname: "silema.example", siteKey: "public-key", secret: "private-key",
		verifyClient: &http.Client{Transport: visitorTestTransport(func(r *http.Request) (*http.Response, error) {
			return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(`{"success":true,"hostname":"silema.example","action":"silema_poke"}`))}, nil
		})},
	}}, openTestStore(t))
	relay.now = func() int64 { return now }
	server := httptest.NewServer(relay.Handler())
	t.Cleanup(server.Close)
	admin := server.URL + "/api/private/silema/interaction"
	if status, _ := httpJSON(t, http.MethodPost, admin, testToken,
		[]byte(`{"poke_enabled":true,"poke_vibrate":false,"feed_enabled":true,"feed_vibrate":true,"quiet_start":0,"quiet_end":540}`)); status != 200 {
		t.Fatalf("saving settings returned %d", status)
	}
	applyTest(t, relay.store, &UplinkMessage{
		Type: "snapshot", SessionID: "phone", Seq: 1, SourceTS: now,
		State: map[string]FieldValue{"worn": {Value: true, SourceTS: now}, "sleep_state": {Value: "awake", SourceTS: now}},
	}, now)
	// No device WebSocket is connected: interaction must still be accepted and queued.
	req, _ := http.NewRequest(http.MethodGet, server.URL+"/api/public/silema/interaction", nil)
	req.Header.Set("Origin", "https://silema.example")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	var view visitorView
	if err := json.NewDecoder(resp.Body).Decode(&view); err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != 200 || !view.Poke.Available || !view.Feed.Available {
		t.Fatalf("offline interaction view status=%d view=%+v", resp.StatusCode, view)
	}
	post, _ := http.NewRequest(http.MethodPost, server.URL+"/api/public/silema/interaction", strings.NewReader(`{"kind":"poke","token":"poke"}`))
	post.Header.Set("Content-Type", "application/json")
	post.Header.Set("Origin", "https://silema.example")
	resp, err = http.DefaultClient.Do(post)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.NewDecoder(resp.Body).Decode(&view); err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != 202 || view.Code != "queued" {
		t.Fatalf("offline interaction response status=%d view=%+v", resp.StatusCode, view)
	}
	commands, err := relay.store.ListCommands(ctx, 10, now)
	if err != nil || len(commands) != 1 || commands[0].Status != "queued" {
		t.Fatalf("offline command queue = %+v, err=%v", commands, err)
	}
	if commands[0].ExpiresAt-commands[0].CreatedAt != visitorCommandTTL.Milliseconds() {
		t.Fatalf("offline command ttl = %d, want %d", commands[0].ExpiresAt-commands[0].CreatedAt, visitorCommandTTL.Milliseconds())
	}
	wsURL := "ws" + strings.TrimPrefix(server.URL, "http") + "/ws/device?token=" + testToken
	device := dialWS(t, wsURL, nil)
	wsReadJSON(t, device)
	delivered := wsReadJSON(t, device)["command"].(map[string]any)
	if delivered["id"] != commands[0].ID {
		t.Fatalf("queued command was not delivered after reconnect: %+v", delivered)
	}
	if _, err := relay.store.AckCommand(ctx, commands[0].ID, true, "", nil, now); err != nil {
		t.Fatal(err)
	}
}

func TestVisitorReservationConcurrentAndPersistent(t *testing.T) {
	originalPolicies := visitorPolicies
	visitorPolicies = map[string]visitorPolicy{
		"poke": {maximum: 6, sourceCooldownMinutes: 30},
		"feed": {maximum: 3, sourceCooldownMinutes: 30},
	}
	t.Cleanup(func() { visitorPolicies = originalPolicies })
	ctx := context.Background()
	path := filepath.Join(t.TempDir(), "test.db")
	store, err := OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().UnixMilli()
	var wait sync.WaitGroup
	success := make(chan bool, 12)
	for i := 0; i < cap(success); i++ {
		wait.Go(func() {
			command, _, err := store.reserveVisitorCommand(ctx, "poke", "hash", []byte(`{"type":"notify"}`), now)
			if err != nil {
				t.Error(err)
			}
			success <- command != nil
		})
	}
	wait.Wait()
	close(success)
	count := 0
	for reserved := range success {
		if reserved {
			count++
		}
	}
	if count != 1 {
		t.Fatalf("reserved %d commands", count)
	}
	if err := store.Close(); err != nil {
		t.Fatal(err)
	}
	store, err = OpenStore(path)
	if err != nil {
		t.Fatal(err)
	}
	defer store.Close()
	view, err := visitorQuotas(ctx, store.db, "different-source", now)
	if err != nil || view.Poke.Remaining != 5 || view.Poke.RetryAfter != 0 || view.Feed.Remaining != 3 {
		t.Fatalf("quota after reopening: %+v %v", view, err)
	}
	view, err = visitorQuotas(ctx, store.db, "hash", now)
	if err != nil || view.Poke.Remaining != 5 || view.Poke.RetryAfter != 1800 {
		t.Fatalf("source cooldown after reopening: %+v %v", view, err)
	}
	for i := 1; i <= 5; i++ {
		at := now + int64(i)*time.Minute.Milliseconds()
		if result, _, err := store.reserveVisitorCommand(ctx, "poke", fmt.Sprint(i), []byte(`{"type":"notify"}`), at); err != nil || result == nil {
			t.Fatalf("reservation %d: %v %v", i, result, err)
		}
	}
	view, err = visitorQuotas(ctx, store.db, "new-source", now+time.Hour.Milliseconds())
	if err != nil || view.Poke.Remaining != 0 || view.Poke.RetryAfter != 23*3600 || view.Feed.Remaining != 3 {
		t.Fatalf("quota after using daily limit: %+v %v", view, err)
	}
	view, err = visitorQuotas(ctx, store.db, "new-source", now+visitorWindow.Milliseconds())
	if err != nil || view.Poke.Remaining != 1 || view.Poke.RetryAfter != 0 {
		t.Fatalf("quota at rolling window boundary: %+v %v", view, err)
	}
}

func TestVisitorIngressUnlimitedAndFinite(t *testing.T) {
	now := int64(1766556000000)
	unlimited := visitorIngress{totalPerMinute: visitorUnlimited, sourcePerMinute: visitorUnlimited}
	for i := 0; i < 200; i++ {
		if retry := unlimited.allow("same", now); retry != 0 {
			t.Fatalf("unlimited ingress rejected request %d: retry=%d", i+1, retry)
		}
	}
	finite := visitorIngress{totalPerMinute: 2, sourcePerMinute: 1}
	if retry := finite.allow("a", now); retry != 0 {
		t.Fatalf("first request rejected: %d", retry)
	}
	if retry := finite.allow("a", now); retry <= 0 {
		t.Fatal("per-source ingress limit did not trigger")
	}
	if retry := finite.allow("b", now); retry != 0 {
		t.Fatalf("second source rejected before total limit: %d", retry)
	}
	if retry := finite.allow("c", now); retry <= 0 {
		t.Fatal("global ingress limit did not trigger")
	}
}

func TestVisitorSourceAndMessageValidation(t *testing.T) {
	cfg := visitorConfig{trustedProxies: []netip.Prefix{netip.MustParsePrefix("10.0.0.0/24")}}
	r := httptest.NewRequest("GET", "/", nil)
	r.Header.Set("CF-Connecting-IP", "2001:db8::1")
	got, ok := cfg.source(r)
	if !ok || got.String() != "192.0.2.1" {
		t.Fatalf("trusted a spoofed header: %v %v", got, ok)
	}
	r.RemoteAddr = "10.0.0.2:1234"
	got, ok = cfg.source(r)
	if !ok || got.String() != "2001:db8::1" ||
		visitorSourceKey(got, "secret") != visitorSourceKey(netip.MustParseAddr("2001:db8::2"), "secret") {
		t.Fatalf("bad proxy or IPv6 grouping: %v %v", got, ok)
	}

	cfg = visitorConfig{
		proxySecret:    "proxy-secret",
		trustedProxies: []netip.Prefix{netip.MustParsePrefix("10.0.0.0/24")},
	}
	r = httptest.NewRequest("GET", "/", nil)
	r.RemoteAddr = "10.0.0.2:1234"
	r.Header.Set("CF-Connecting-IP", "2001:db8::1")
	if _, ok := cfg.source(r); ok {
		t.Fatal("trusted forwarded header without proxy secret")
	}
	r.Header.Set("X-Silema-Proxy-Secret", "wrong-secret")
	if _, ok := cfg.source(r); ok {
		t.Fatal("trusted forwarded header with wrong proxy secret")
	}
	r.Header.Set("X-Silema-Proxy-Secret", "proxy-secret")
	if _, ok := cfg.source(r); ok {
		t.Fatal("accepted CF-Connecting-IP for worker proxy")
	}
	r.Header.Set("X-Silema-Client-IP", "2001:db8::1")
	got, ok = cfg.source(r)
	if !ok || got.String() != "2001:db8::1" {
		t.Fatalf("valid proxy request rejected: %v %v", got, ok)
	}
	r.RemoteAddr = "192.0.2.50:1234"
	got, ok = cfg.source(r)
	if !ok || got.String() != "2001:db8::1" {
		t.Fatalf("proxy secret should not depend on peer CIDR: %v %v", got, ok)
	}

	r.Header.Set("X-Silema-Client-IP", "203.0.113.9")
	r.Header.Add("X-Silema-Client-IP", "203.0.113.10")
	if _, ok := cfg.source(r); ok {
		t.Fatal("accepted multiple X-Silema-Client-IP headers")
	}
	r.Header.Set("X-Silema-Client-IP", "203.0.113.9")
	r.Header.Add("X-Silema-Proxy-Secret", "proxy-secret")
	if _, ok := cfg.source(r); ok {
		t.Fatal("accepted duplicate proxy secret headers")
	}

	if !validateVisitorMessage("feed", strings.Repeat("👀", 60)) ||
		validateVisitorMessage("feed", strings.Repeat("👀", 61)) || validateVisitorMessage("feed", "A\x00") ||
		validateVisitorMessage("poke", "unexpected") {
		t.Fatal("invalid text accepted or valid text rejected")
	}
}

func TestLoadVisitorProxySecret(t *testing.T) {
	t.Setenv("RELAY_SILEMA_ORIGIN", "https://silema.example")
	t.Setenv("RELAY_TURNSTILE_SITE_KEY", "public-key")
	t.Setenv("RELAY_TURNSTILE_SECRET_KEY", "private-key")
	t.Setenv("RELAY_SILEMA_PROXY_SECRET", " proxy-secret ")
	t.Setenv("RELAY_SILEMA_TRUSTED_PROXIES", "")
	cfg, err := loadVisitorConfig()
	if err != nil {
		t.Fatal(err)
	}
	r := httptest.NewRequest(http.MethodGet, "/", nil)
	r.Header.Set("X-Silema-Proxy-Secret", "proxy-secret")
	if cfg.proxySecret != "proxy-secret" || !cfg.proxySecretValid(r) {
		t.Fatalf("proxy secret was not loaded: %+v", cfg)
	}
}

func TestPublicRoutesRequireSilemaProxySecret(t *testing.T) {
	relay := NewRelay(Config{Token: testToken, Visitor: visitorConfig{
		origin: "https://silema.example", hostname: "silema.example", siteKey: "public-key", secret: "private-key",
		proxySecret: "proxy-secret",
	}}, openTestStore(t))
	server := httptest.NewServer(relay.Handler())
	t.Cleanup(server.Close)

	publicPaths := []string{
		"/api/public/silema",
		"/api/public/silema/stream",
		"/api/public/silema/assets/avatar.png",
		"/api/public/silema/interaction",
		"/api/public/status",
		"/api/public/status/stream",
	}
	for _, path := range append(publicPaths, "/api/public/unknown") {
		for _, variant := range []string{"missing", "wrong", "duplicate"} {
			req, err := http.NewRequest(http.MethodGet, server.URL+path, nil)
			if err != nil {
				t.Fatal(err)
			}
			if variant == "wrong" {
				req.Header.Set("X-Silema-Proxy-Secret", "wrong-secret")
			}
			if variant == "duplicate" {
				req.Header.Add("X-Silema-Proxy-Secret", "proxy-secret")
				req.Header.Add("X-Silema-Proxy-Secret", "proxy-secret")
			}
			resp, err := http.DefaultClient.Do(req)
			if err != nil {
				t.Fatalf("GET %s (%s): %v", path, variant, err)
			}
			_ = resp.Body.Close()
			if resp.StatusCode != http.StatusUnauthorized {
				t.Errorf("GET %s (%s) status = %d, want 401", path, variant, resp.StatusCode)
			}
			if resp.Header.Get("Cache-Control") != "no-store" {
				t.Errorf("GET %s (%s) Cache-Control = %q, want no-store", path, variant, resp.Header.Get("Cache-Control"))
			}
		}
	}

	for _, path := range publicPaths {
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		req, err := http.NewRequestWithContext(ctx, http.MethodGet, server.URL+path, nil)
		if err != nil {
			cancel()
			t.Fatal(err)
		}
		req.Header.Set("X-Silema-Proxy-Secret", "proxy-secret")
		req.Header.Set("X-Silema-Client-IP", "203.0.113.9")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			cancel()
			t.Fatalf("authorized GET %s: %v", path, err)
		}
		_ = resp.Body.Close()
		cancel()
		if resp.StatusCode != http.StatusOK {
			t.Errorf("authorized GET %s status = %d, want 200", path, resp.StatusCode)
		}
	}

	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	req, _ := http.NewRequestWithContext(ctx, http.MethodGet, server.URL+"/api/public/silema/interaction", nil)
	req.Header.Set("X-Silema-Proxy-Secret", "proxy-secret")
	req.Header.Set("CF-Connecting-IP", "203.0.113.9")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusServiceUnavailable {
		t.Errorf("interaction without forwarded IP status = %d, want 503", resp.StatusCode)
	}

	req, _ = http.NewRequestWithContext(ctx, http.MethodGet, server.URL+"/api/public/unknown", nil)
	req.Header.Set("X-Silema-Proxy-Secret", "proxy-secret")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Errorf("authorized unknown public path status = %d, want 404", resp.StatusCode)
	}

	resp, err = http.Get(server.URL + "/healthz")
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Errorf("healthz status = %d, want 200", resp.StatusCode)
	}
}
