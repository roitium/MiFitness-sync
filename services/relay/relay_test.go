package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

const testToken = "relay-test-token"

func newTestRelay(t *testing.T) (*Relay, *httptest.Server, string) {
	t.Helper()
	store := openTestStore(t)
	relay := NewRelay(Config{
		Addr: ":0", Token: testToken, DBPath: "unused",
		AllowedOrigins: []string{"https://app.example"},
	}, store)
	srv := httptest.NewServer(relay.Handler())
	t.Cleanup(srv.Close)
	wsURL := "ws" + strings.TrimPrefix(srv.URL, "http")
	return relay, srv, wsURL
}

func httpJSON(t *testing.T, method, url, token string, body []byte) (int, map[string]any) {
	t.Helper()
	req, err := http.NewRequest(method, url, bytes.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var out map[string]any
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &out); err != nil {
			t.Fatalf("response %d not JSON (%s): %v", resp.StatusCode, string(raw), err)
		}
	}
	return resp.StatusCode, out
}

func dialWS(t *testing.T, url string, opts *websocket.DialOptions) *websocket.Conn {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, url, opts)
	if err != nil {
		t.Fatalf("websocket dial %s: %v", url, err)
	}
	t.Cleanup(func() { _ = conn.CloseNow() })
	return conn
}

func wsReadJSON(t *testing.T, conn *websocket.Conn) map[string]any {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	typ, data, err := conn.Read(ctx)
	if err != nil {
		t.Fatalf("ws read: %v", err)
	}
	if typ != websocket.MessageText {
		t.Fatalf("ws read type = %v", typ)
	}
	var out map[string]any
	if err := json.Unmarshal(data, &out); err != nil {
		t.Fatalf("ws frame not JSON: %s (%v)", data, err)
	}
	return out
}

func wsWriteJSON(t *testing.T, conn *websocket.Conn, value any) {
	t.Helper()
	data, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := conn.Write(ctx, websocket.MessageText, data); err != nil {
		t.Fatalf("ws write: %v", err)
	}
}

func readFrameMatching(t *testing.T, conn *websocket.Conn, desc string, match func(map[string]any) bool) map[string]any {
	t.Helper()
	for i := 0; i < 12; i++ {
		frame := wsReadJSON(t, conn)
		if match(frame) {
			return frame
		}
	}
	t.Fatalf("no frame matched %s", desc)
	return nil
}

func TestHTTPAuthAndLatestHistoryDaily(t *testing.T) {
	_, srv, _ := newTestRelay(t)

	resp, err := http.Get(srv.URL + "/")
	if err != nil {
		t.Fatalf("web index: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !strings.Contains(resp.Header.Get("Content-Type"), "text/html") || !strings.Contains(string(body), "Kairo Live") {
		t.Fatalf("web index status=%d content-type=%q len=%d", resp.StatusCode, resp.Header.Get("Content-Type"), len(body))
	}
	if resp, err := http.Get(srv.URL + "/missing"); err != nil || resp.StatusCode != http.StatusNotFound {
		t.Fatalf("missing route: err=%v resp=%v", err, resp)
	} else {
		_ = resp.Body.Close()
	}

	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/healthz", "", nil); status != http.StatusOK {
		t.Fatalf("health status = %d", status)
	}
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest", "", nil); status != http.StatusUnauthorized {
		t.Fatalf("latest without token = %d", status)
	}
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest", "wrong", nil); status != http.StatusUnauthorized {
		t.Fatalf("latest wrong token = %d", status)
	}
	status, latest := httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest", testToken, nil)
	if status != http.StatusOK || latest["type"] != "snapshot" || latest["online"] != false {
		t.Fatalf("latest initial: status=%d body=%v", status, latest)
	}
	if _, ok := latest["state"].(map[string]any); !ok {
		t.Fatalf("latest state missing: %v", latest)
	}
	if v, ok := latest["version"].(float64); !ok || v != 0 {
		t.Fatalf("latest version = %v", latest["version"])
	}

	// Query-token auth works too.
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest?token="+testToken, "", nil); status != http.StatusOK {
		t.Fatalf("query token latest = %d", status)
	}

	// Validation and empty-but-valid responses.
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/history?kind=bogus", testToken, nil); status != http.StatusBadRequest {
		t.Fatalf("bad kind status = %d", status)
	}
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/history?limit=0", testToken, nil); status != http.StatusBadRequest {
		t.Fatalf("bad limit status = %d", status)
	}
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/history?cursor=abc", testToken, nil); status != http.StatusBadRequest {
		t.Fatalf("bad cursor status = %d", status)
	}
	status, hist := httpJSON(t, http.MethodGet, srv.URL+"/api/private/history?kind=metric&name=hr_bpm", testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("history status = %d", status)
	}
	if items, ok := hist["items"].([]any); !ok || len(items) != 0 {
		t.Fatalf("history empty items = %#v", hist["items"])
	}
	if status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/daily?local_date=bad", testToken, nil); status != http.StatusBadRequest {
		t.Fatalf("bad date status = %d", status)
	}
	status, daily := httpJSON(t, http.MethodGet, srv.URL+"/api/private/daily?latest=true", testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("daily status = %d", status)
	}
	if items, ok := daily["items"].([]any); !ok || len(items) != 0 {
		t.Fatalf("daily empty items = %#v", daily["items"])
	}

	// CORS allowed origin and rejected origin.
	req, _ := http.NewRequest(http.MethodOptions, srv.URL+"/api/private/latest", nil)
	req.Header.Set("Origin", "https://app.example")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	if resp.StatusCode != http.StatusNoContent || resp.Header.Get("Access-Control-Allow-Origin") != "https://app.example" {
		t.Fatalf("allowed CORS: status=%d header=%q", resp.StatusCode, resp.Header.Get("Access-Control-Allow-Origin"))
	}
	resp.Body.Close()
	req, _ = http.NewRequest(http.MethodGet, srv.URL+"/api/private/latest", nil)
	req.Header.Set("Origin", "https://evil.example")
	req.Header.Set("Authorization", "Bearer "+testToken)
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	if resp.Header.Get("Access-Control-Allow-Origin") != "" || resp.StatusCode != http.StatusOK {
		t.Fatalf("rejected origin got allow-origin=%q status=%d", resp.Header.Get("Access-Control-Allow-Origin"), resp.StatusCode)
	}
	resp.Body.Close()
}

func TestWebSocketDeviceClientFlowAndSingleDeviceReplacement(t *testing.T) {
	_, srv, wsURL := newTestRelay(t)
	ctx := context.Background()

	// WS endpoints require auth.
	if _, resp, err := websocket.Dial(ctx, wsURL+"/ws/client", nil); err == nil || resp == nil || resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("unauthenticated ws client should be 401: resp=%v err=%v", resp, err)
	}
	if _, resp, err := websocket.Dial(ctx, wsURL+"/ws/device?token=wrong", nil); err == nil || resp == nil || resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("wrong-token ws device should be 401: resp=%v err=%v", resp, err)
	}

	// Client connects with query token and receives initial offline snapshot.
	client := dialWS(t, wsURL+"/ws/client?token="+testToken, nil)
	initial := readFrameMatching(t, client, "initial snapshot", func(f map[string]any) bool { return f["type"] == "snapshot" })
	if initial["online"] != false {
		t.Fatalf("initial client snapshot should be offline: %v", initial)
	}

	// Device connects with bearer token.
	device := dialWS(t, wsURL+"/ws/device", &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": {"Bearer " + testToken}},
	})
	connected := readFrameMatching(t, device, "connected", func(f map[string]any) bool { return f["type"] == "connected" })
	if connected["ok"] != true {
		t.Fatalf("connected frame: %v", connected)
	}
	onlineSnap := readFrameMatching(t, client, "online snapshot", func(f map[string]any) bool {
		return f["type"] == "snapshot" && f["online"] == true
	})
	if v, _ := onlineSnap["version"].(float64); v != 0 {
		t.Fatalf("online snap version = %v", onlineSnap["version"])
	}

	// Invalid JSON and validation failures return error frames without dropping the connection.
	ctxWrite, cancelWrite := context.WithTimeout(context.Background(), 5*time.Second)
	_ = device.Write(ctxWrite, websocket.MessageText, []byte("{not-json"))
	cancelWrite()
	errFrame := readFrameMatching(t, device, "json error", func(f map[string]any) bool { return f["type"] == "error" })
	if errFrame["error"] == nil {
		t.Fatalf("error frame: %v", errFrame)
	}
	wsWriteJSON(t, device, map[string]any{"type": "snapshot", "session_id": "s", "seq": 1}) // missing fields
	errFrame = readFrameMatching(t, device, "validation error", func(f map[string]any) bool { return f["type"] == "error" })
	if !strings.Contains(errFrame["error"].(string), "must include state or metrics") {
		t.Fatalf("unexpected validation error: %v", errFrame)
	}

	// Valid snapshot -> ack(version 1) + broadcast to client.
	deviceMsg := map[string]any{
		"type": "snapshot", "session_id": "sess-ws", "seq": 1, "source_ts": 1000,
		"device": map[string]any{"display_name": "WS Band", "model": "C905"},
		"state":  map[string]any{"worn": map[string]any{"value": true, "source_ts": 1000}},
		"metrics": map[string]any{
			"hr_bpm": map[string]any{"value": 72, "source_ts": 1000},
			"daily_summary": map[string]any{"value": map[string]any{
				"local_date": "2026-12-21", "steps": 1234, "source_ts": 1000,
			}},
		},
	}
	wsWriteJSON(t, device, deviceMsg)
	ack := readFrameMatching(t, device, "ack", func(f map[string]any) bool { return f["type"] == "ack" && f["seq"] == float64(1) })
	if ack["ok"] != true || ack["version"] != float64(1) || ack["session_id"] != "sess-ws" || ack["changed"] != true {
		t.Fatalf("snapshot ack: %v", ack)
	}
	snap := readFrameMatching(t, client, "version 1 snapshot", func(f map[string]any) bool {
		v, _ := f["version"].(float64)
		return f["type"] == "snapshot" && v == 1
	})
	metrics := snap["metrics"].(map[string]any)
	hr := metrics["hr_bpm"].(map[string]any)
	if hr["value"] != float64(72) || snap["online"] != true {
		t.Fatalf("broadcast snapshot: %v", snap)
	}
	deviceInfo := snap["device"].(map[string]any)
	if deviceInfo["display_name"] != "WS Band" || snap["session_id"] != "sess-ws" {
		t.Fatalf("snapshot device/session: %v", snap)
	}

	// Duplicate exact message: idempotent ack with unchanged version/changed=false.
	wsWriteJSON(t, device, deviceMsg)
	dupAck := readFrameMatching(t, device, "dup ack", func(f map[string]any) bool { return f["type"] == "ack" && f["seq"] == float64(1) })
	if dupAck["version"] != float64(1) || dupAck["changed"] != false {
		t.Fatalf("duplicate ack: %v", dupAck)
	}

	// Event -> ack + event frame to client.
	eventMsg := map[string]any{
		"type": "event", "session_id": "sess-ws", "seq": 2, "source_ts": 1500,
		"name": "record_progress", "source": "kairo_probe",
		"data": map[string]any{"state": "capturing", "bytes": 42},
	}
	wsWriteJSON(t, device, eventMsg)
	evAck := readFrameMatching(t, device, "event ack", func(f map[string]any) bool { return f["type"] == "ack" && f["seq"] == float64(2) })
	if evAck["ok"] != true {
		t.Fatalf("event ack: %v", evAck)
	}
	eventFrame := readFrameMatching(t, client, "event", func(f map[string]any) bool { return f["type"] == "event" })
	data := eventFrame["data"].(map[string]any)
	if eventFrame["name"] != "record_progress" || eventFrame["source"] != "kairo_probe" || data["state"] != "capturing" {
		t.Fatalf("event frame: %v", eventFrame)
	}

	// Ping -> pong and last_seen_at persisted without a version bump.
	wsWriteJSON(t, device, map[string]any{"type": "ping"})
	pong := readFrameMatching(t, device, "pong", func(f map[string]any) bool { return f["type"] == "pong" })
	if _, ok := pong["server_time"].(float64); !ok {
		t.Fatalf("pong frame: %v", pong)
	}
	_, latest := httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest", testToken, nil)
	if latest["online"] != true || latest["version"] != float64(1) {
		t.Fatalf("latest after ping: %v", latest)
	}
	if seen, _ := latest["last_seen_at"].(float64); seen <= 0 {
		t.Fatalf("last_seen_at not updated by ping: %v", latest)
	}

	// REST reflects latest, history and daily summary.
	status, hist := httpJSON(t, http.MethodGet, srv.URL+"/api/private/history?kind=metric&name=hr_bpm&limit=10", testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("history status = %d", status)
	}
	if items := hist["items"].([]any); len(items) != 1 {
		t.Fatalf("history items = %v", items)
	}
	status, daily := httpJSON(t, http.MethodGet, srv.URL+"/api/private/daily?local_date=2026-12-21&latest=true", testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("daily status = %d", status)
	}
	dailyItems := daily["items"].([]any)
	if len(dailyItems) != 1 || dailyItems[0].(map[string]any)["steps"] != float64(1234) {
		t.Fatalf("daily items = %v", dailyItems)
	}

	// A second device connection replaces the first (single-device policy).
	device2 := dialWS(t, wsURL+"/ws/device?token="+testToken, nil)
	_ = readFrameMatching(t, device2, "device2 connected", func(f map[string]any) bool { return f["type"] == "connected" })
	readCtx, cancelRead := context.WithTimeout(context.Background(), 3*time.Second)
	_, _, err := device.Read(readCtx)
	cancelRead()
	if err == nil {
		t.Fatal("old device connection should be closed after replacement")
	}
	// New device works.
	wsWriteJSON(t, device2, map[string]any{"type": "ping"})
	_ = readFrameMatching(t, device2, "device2 pong", func(f map[string]any) bool { return f["type"] == "pong" })

	// Closing the active device broadcasts offline to clients.
	_ = device2.Close(websocket.StatusNormalClosure, "bye")
	offline := readFrameMatching(t, client, "offline snapshot", func(f map[string]any) bool {
		return f["type"] == "snapshot" && f["online"] == false
	})
	if offline["version"] != float64(1) {
		t.Fatalf("offline snapshot version changed: %v", offline)
	}
}

func TestRelayTimingMetadataAndClientPingSequence(t *testing.T) {
	_, srv, wsURL := newTestRelay(t)

	device := dialWS(t, wsURL+"/ws/device?token="+testToken, nil)
	_ = readFrameMatching(t, device, "connected", func(f map[string]any) bool { return f["type"] == "connected" })
	wsWriteJSON(t, device, map[string]any{
		"type": "update", "session_id": "timing-ws", "seq": 1, "source_ts": 100500,
		"metrics": map[string]any{
			"spo2_pct": map[string]any{
				"value": 98, "source": "watch", "source_ts": 100000,
				"observed_at": 100500,
			},
		},
	})
	ack := readFrameMatching(t, device, "timing ack", func(f map[string]any) bool {
		return f["type"] == "ack" && f["seq"] == float64(1)
	})
	if _, ok := ack["server_time"].(float64); !ok {
		t.Fatalf("ack missing server_time: %v", ack)
	}
	ackTiming, ok := ack["timing"].(map[string]any)
	if !ok || ackTiming["source_ts"] != float64(100000) || ackTiming["client_observed_at"] != float64(100500) || ackTiming["received_at"] == nil {
		t.Fatalf("ack timing = %v", ack["timing"])
	}

	status, latest := httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest", testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("latest status = %d", status)
	}
	timing, ok := latest["timing"].(map[string]any)
	if !ok {
		t.Fatalf("latest timing missing: %v", latest)
	}
	for _, key := range []string{"received_at", "stored_at", "ack_at", "broadcast_at"} {
		if v, ok := timing[key].(float64); !ok || v <= 0 {
			t.Fatalf("latest timing %s = %v (%v)", key, timing[key], timing)
		}
	}
	if timing["stored_at"].(float64) < timing["received_at"].(float64) ||
		timing["ack_at"].(float64) < timing["stored_at"].(float64) ||
		timing["broadcast_at"].(float64) < timing["ack_at"].(float64) {
		t.Fatalf("timing order invalid: %v", timing)
	}
	if timing["source_ts"] != float64(100000) || timing["client_observed_at"] != float64(100500) {
		t.Fatalf("timing inputs = %v", timing)
	}
	if _, ok := timing["apply_ms"].(float64); !ok {
		t.Fatalf("timing apply_ms missing: %v", timing)
	}
	spo2 := latest["metrics"].(map[string]any)["spo2_pct"].(map[string]any)
	if spo2["client_observed_at"] != float64(100500) || spo2["source_ts"] != float64(100000) {
		t.Fatalf("latest spo2 timestamps = %v", spo2)
	}
	if observed, _ := spo2["observed_at"].(float64); observed <= 100500 {
		t.Fatalf("server observed_at should be server receipt time: %v", spo2)
	}

	_, hist := httpJSON(t, http.MethodGet, srv.URL+"/api/private/history?kind=metric&name=spo2_pct&limit=5", testToken, nil)
	items := hist["items"].([]any)
	if len(items) != 1 {
		t.Fatalf("history items = %v", items)
	}
	item := items[0].(map[string]any)
	if item["client_observed_at"] != float64(100500) || item["source_ts"] != float64(100000) || item["received_at"] == nil {
		t.Fatalf("history timing = %v", item)
	}

	// Events carry their own timing in the ack, but must not replace telemetry timing.
	wsWriteJSON(t, device, map[string]any{
		"type": "event", "session_id": "timing-ws", "seq": 2, "source_ts": 200000,
		"name": "record_progress", "source": "probe", "data": map[string]any{"state": "capturing"},
	})
	evAck := readFrameMatching(t, device, "event timing ack", func(f map[string]any) bool {
		return f["type"] == "ack" && f["seq"] == float64(2)
	})
	evTiming, ok := evAck["timing"].(map[string]any)
	if !ok || evTiming["source_ts"] != float64(200000) || evTiming["client_observed_at"] != float64(200000) || evTiming["ack_at"] == nil {
		t.Fatalf("event ack timing = %v", evAck["timing"])
	}
	_, latest = httpJSON(t, http.MethodGet, srv.URL+"/api/private/latest", testToken, nil)
	timing = latest["timing"].(map[string]any)
	if timing["source_ts"] != float64(100000) || timing["client_observed_at"] != float64(100500) {
		t.Fatalf("event replaced latest timing = %v", timing)
	}

	// Client snapshot carries the full timing object and pong echoes the ping seq.
	client := dialWS(t, wsURL+"/ws/client?token="+testToken, nil)
	snap := readFrameMatching(t, client, "client snapshot with timing", func(f map[string]any) bool {
		return f["type"] == "snapshot"
	})
	snapTiming, ok := snap["timing"].(map[string]any)
	if !ok || snapTiming["ack_at"] == nil || snapTiming["broadcast_at"] == nil {
		t.Fatalf("client snapshot timing = %v", snap["timing"])
	}
	wsWriteJSON(t, client, map[string]any{"type": "ping", "seq": 42})
	pong := readFrameMatching(t, client, "seq pong", func(f map[string]any) bool {
		return f["type"] == "pong"
	})
	if pong["seq"] != float64(42) {
		t.Fatalf("pong seq = %v (%v)", pong["seq"], pong)
	}
	if _, ok := pong["server_time"].(float64); !ok {
		t.Fatalf("pong server_time = %v", pong)
	}
}
