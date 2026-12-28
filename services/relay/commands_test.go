package main

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestCommandsAPIAuthValidationAndCancel(t *testing.T) {
	_, srv, _ := newTestRelay(t)

	status, _ := httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", "", []byte(`{"action":{"type":"ping"}}`))
	if status != http.StatusUnauthorized {
		t.Fatalf("unauthenticated create status = %d", status)
	}
	status, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken, []byte(`{"action":{"vibration":1}}`))
	if status != http.StatusBadRequest {
		t.Fatalf("missing action.type status = %d", status)
	}
	status, _ = httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken, []byte(`{"action":"nope"}`))
	if status != http.StatusBadRequest {
		t.Fatalf("non-object action status = %d", status)
	}

	status, created := httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken,
		[]byte(`{"action":{"type":"vibrate","pattern":"short"},"ttl_sec":120,"source":"test"}`))
	if status != http.StatusAccepted {
		t.Fatalf("create status = %d body=%v", status, created)
	}
	cmd, _ := created["command"].(map[string]any)
	id, _ := cmd["id"].(string)
	if id == "" || cmd["status"] != "queued" || cmd["source"] != "test" {
		t.Fatalf("unexpected created command: %v", created)
	}

	status, list := httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands", testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("list status = %d", status)
	}
	items, _ := list["commands"].([]any)
	if len(items) != 1 {
		t.Fatalf("expected 1 command, got %v", list)
	}

	status, got := httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/"+id, testToken, nil)
	if status != http.StatusOK || got["command"].(map[string]any)["id"] != id {
		t.Fatalf("get command status=%d body=%v", status, got)
	}
	status, canceled := httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands/"+id+"/cancel", testToken, nil)
	if status != http.StatusOK || canceled["command"].(map[string]any)["status"] != "canceled" {
		t.Fatalf("cancel status=%d body=%v", status, canceled)
	}
	status, got = httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/missing", testToken, nil)
	if status != http.StatusNotFound {
		t.Fatalf("missing command status = %d", status)
	}
}

func TestCommandDeliveryOnDeviceConnectAndAck(t *testing.T) {
	relay, srv, wsURL := newTestRelay(t)
	now := int64(1_800_000_000_000)
	relay.now = func() int64 { return now }

	// Queue while offline.
	status, created := httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken,
		[]byte(`{"action":{"type":"find_phone","timeout_ms":5000}}`))
	if status != http.StatusAccepted {
		t.Fatalf("create status = %d", status)
	}
	cmdID := created["command"].(map[string]any)["id"].(string)

	device := dialWS(t, wsURL+"/ws/device", &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + testToken}},
	})
	connected := wsReadJSON(t, device)
	if connected["type"] != "connected" {
		t.Fatalf("expected connected, got %v", connected)
	}
	delivered := wsReadJSON(t, device)
	if delivered["type"] != "command" {
		t.Fatalf("expected command, got %v", delivered)
	}
	command := delivered["command"].(map[string]any)
	if command["id"] != cmdID {
		t.Fatalf("delivered id = %v want %s", command["id"], cmdID)
	}
	action := command["action"].(map[string]any)
	if action["type"] != "find_phone" || action["timeout_ms"].(float64) != 5000 {
		t.Fatalf("unexpected action %v", action)
	}
	if command["expires_at"].(float64) <= command["created_at"].(float64) {
		t.Fatalf("invalid timestamps %v", command)
	}

	// Connect a client observer before acking and confirm initial commands frame.
	client := dialWS(t, wsURL+"/ws/client?token="+testToken, nil)
	first := wsReadJSON(t, client)
	if first["type"] != "snapshot" {
		t.Fatalf("expected snapshot first, got %v", first)
	}
	second := wsReadJSON(t, client)
	if second["type"] != "commands" {
		t.Fatalf("expected commands frame, got %v", second)
	}

	now += 250
	ack := map[string]any{
		"type": "cmd_ack", "cmd_id": cmdID, "ok": true, "rtt_ms": 42,
	}
	ackJSON, _ := json.Marshal(ack)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := device.Write(ctx, websocket.MessageText, ackJSON); err != nil {
		t.Fatal(err)
	}
	ackReply := wsReadJSON(t, device)
	if ackReply["type"] != "ack" || ackReply["cmd_id"] != cmdID {
		t.Fatalf("unexpected device ack reply %v", ackReply)
	}

	status, got := httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/"+cmdID, testToken, nil)
	if status != http.StatusOK {
		t.Fatalf("get status = %d", status)
	}
	entry := got["command"].(map[string]any)
	if entry["status"] != "succeeded" || entry["ok"] != true || entry["rtt_ms"].(float64) != 42 {
		t.Fatalf("unexpected command after ack %v", entry)
	}
	completedAt := entry["completed_at"].(float64)
	if int64(completedAt) != now {
		t.Fatalf("completed_at = %v want %d", completedAt, now)
	}

	// Late duplicate ack must not overwrite the final outcome.
	failJSON, _ := json.Marshal(map[string]any{"type": "cmd_ack", "cmd_id": cmdID, "ok": false, "error": "late"})
	if err := device.Write(ctx, websocket.MessageText, failJSON); err != nil {
		t.Fatal(err)
	}
	_, _ = wsReadJSON(t, device), wsReadJSON(t, client)
	_, got = httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/"+cmdID, testToken, nil)
	entry = got["command"].(map[string]any)
	if entry["status"] != "succeeded" {
		t.Fatalf("late ack overwrote status: %v", entry)
	}
}

func TestCommandsExpireAndSurviveRedelivery(t *testing.T) {
	relay, srv, wsURL := newTestRelay(t)
	now := int64(1_800_000_000_000)
	relay.now = func() int64 { return now }

	// Create a command with the minimum TTL while offline.
	status, created := httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken,
		[]byte(`{"action":{"type":"ping"},"ttl_sec":1}`))
	if status != http.StatusAccepted {
		t.Fatalf("create status = %d", status)
	}
	cmdID := created["command"].(map[string]any)["id"].(string)
	entry := created["command"].(map[string]any)
	if entry["expires_at"].(float64)-entry["created_at"].(float64) != 5000 {
		t.Fatalf("ttl should clamp to minimum 5s: %v", entry)
	}

	now += 5001
	_, got := httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/"+cmdID, testToken, nil)
	if got["command"].(map[string]any)["status"] != "expired" {
		t.Fatalf("expected expired command, got %v", got)
	}

	// Queue a fresh one and connect twice: sent-but-unacked commands are
	// redelivered on reconnect for at-least-once delivery.
	_, created = httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken,
		[]byte(`{"action":{"type":"notify","title":"Hi","body":"There"}}`))
	cmdID = created["command"].(map[string]any)["id"].(string)
	device := dialWS(t, wsURL+"/ws/device", &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + testToken}},
	})
	if wsReadJSON(t, device)["type"] != "connected" {
		t.Fatal("missing connected frame")
	}
	first := wsReadJSON(t, device)
	if first["type"] != "command" || first["command"].(map[string]any)["id"] != cmdID {
		t.Fatalf("first delivery = %v", first)
	}
	_, got = httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/"+cmdID, testToken, nil)
	if got["command"].(map[string]any)["status"] != "sent" {
		t.Fatalf("expected sent status, got %v", got)
	}
	_ = device.Close(websocket.StatusNormalClosure, "")
	time.Sleep(50 * time.Millisecond)

	// Reconnect while still within TTL.
	device2 := dialWS(t, wsURL+"/ws/device", &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + testToken}},
	})
	if wsReadJSON(t, device2)["type"] != "connected" {
		t.Fatal("missing connected frame on reconnect")
	}
	second := wsReadJSON(t, device2)
	if second["type"] != "command" || second["command"].(map[string]any)["id"] != cmdID {
		t.Fatalf("redelivery = %v", second)
	}

	ackJSON, _ := json.Marshal(map[string]any{
		"type": "cmd_ack", "cmd_id": cmdID, "ok": false, "error": "unsupported action type",
	})
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := device2.Write(ctx, websocket.MessageText, ackJSON); err != nil {
		t.Fatal(err)
	}
	_ = wsReadJSON(t, device2)
	_, got = httpJSON(t, http.MethodGet, srv.URL+"/api/private/commands/"+cmdID, testToken, nil)
	entry = got["command"].(map[string]any)
	if entry["status"] != "failed" || entry["ok"] != false || entry["error"] != "unsupported action type" {
		t.Fatalf("unexpected failed command %v", entry)
	}
}

func TestCommandCreateDeliversImmediatelyWhenDeviceOnline(t *testing.T) {
	_, srv, wsURL := newTestRelay(t)
	device := dialWS(t, wsURL+"/ws/device", &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + testToken}},
	})
	if wsReadJSON(t, device)["type"] != "connected" {
		t.Fatal("missing connected frame")
	}
	body := bytes.NewBufferString(`{"action":{"type":"vibrate","pattern":{"steps":[{"on_ms":100}]}}}`)
	status, created := httpJSON(t, http.MethodPost, srv.URL+"/api/private/commands", testToken, body.Bytes())
	if status != http.StatusAccepted {
		t.Fatalf("create status=%d body=%v", status, created)
	}
	frame := wsReadJSON(t, device)
	if frame["type"] != "command" {
		t.Fatalf("expected immediate command frame, got %v", frame)
	}
}
