package main

import (
	"context"
	"net/http"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestProtectedEndpointsRequireAuth(t *testing.T) {
	_, srv, wsURL := newTestRelay(t)

	cases := []struct {
		method string
		path   string
		body   []byte
	}{
		{http.MethodGet, "/api/private/latest", nil},
		{http.MethodGet, "/api/private/history?kind=metric&name=hr_bpm", nil},
		{http.MethodGet, "/api/private/daily?latest=true", nil},
		{http.MethodGet, "/api/private/commands", nil},
		{http.MethodPost, "/api/private/commands", []byte(`{"action":{"type":"ping"}}`)},
		{http.MethodGet, "/api/private/commands/cmd_test", nil},
		{http.MethodPost, "/api/private/commands/cmd_test/cancel", nil},
		{http.MethodGet, "/api/private/privacy", nil},
		{http.MethodPost, "/api/private/privacy", []byte(`{"private":true}`)},
		{http.MethodGet, "/api/private/incidents", nil},
		{http.MethodPost, "/api/private/incidents", []byte(`{"component":"kairo_telemetry","kind":"info","title":"test","summary":"test","started_at":1}`)},
		{http.MethodPatch, "/api/private/incidents/inc_test", []byte(`{"title":"test"}`)},
	}
	for _, tc := range cases {
		for _, variant := range []string{"no_token", "wrong_header", "wrong_query"} {
			url := srv.URL + tc.path
			token := ""
			if variant == "wrong_header" {
				token = "wrong-token"
			}
			if variant == "wrong_query" {
				sep := "?"
				for _, c := range tc.path {
					if c == '?' {
						sep = "&"
						break
					}
				}
				url += sep + "token=wrong-token"
			}
			status, _ := httpJSON(t, tc.method, url, token, tc.body)
			if status != http.StatusUnauthorized {
				t.Errorf("%s %s (%s) status = %d, want 401", tc.method, tc.path, variant, status)
			}
		}
	}

	for _, endpoint := range []string{"/ws/client", "/ws/device"} {
		for _, variant := range []string{"no_token", "wrong_query", "wrong_header"} {
			url := wsURL + endpoint
			opts := &websocket.DialOptions{}
			if variant == "wrong_query" {
				url += "?token=wrong-token"
			}
			if variant == "wrong_header" {
				opts.HTTPHeader = http.Header{"Authorization": {"Bearer wrong-token"}}
			}
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			conn, resp, err := websocket.Dial(ctx, url, opts)
			cancel()
			if err == nil || resp == nil || resp.StatusCode != http.StatusUnauthorized {
				if conn != nil {
					_ = conn.CloseNow()
				}
				t.Errorf("%s (%s) should be 401: resp=%v err=%v", endpoint, variant, resp, err)
			}
		}
	}
}

func TestPublicEndpointsRemainUnauthenticated(t *testing.T) {
	_, srv, _ := newTestRelay(t)

	for _, path := range []string{"/", "/healthz", "/silema", "/api/public/silema", "/api/public/status"} {
		resp, err := http.Get(srv.URL + path)
		if err != nil {
			t.Fatalf("public GET %s: %v", path, err)
		}
		_ = resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Errorf("public GET %s status = %d, want 200", path, resp.StatusCode)
		}
	}

	status, health := httpJSON(t, http.MethodGet, srv.URL+"/healthz", "", nil)
	if status != http.StatusOK || len(health) != 1 || health["ok"] != true {
		t.Errorf("healthz = %d %v, want 200 {\"ok\":true}", status, health)
	}

	// Unknown paths must stay closed by the fallback handler.
	resp, err := http.Get(srv.URL + "/api/unknown")
	if err != nil {
		t.Fatalf("unknown API path: %v", err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Errorf("unknown API path status = %d, want 404", resp.StatusCode)
	}
}

func TestApiNamespaceBoundaries(t *testing.T) {
	_, srv, _ := newTestRelay(t)

	for _, path := range []string{"/api/latest", "/api/history", "/api/daily", "/api/commands", "/api/privacy", "/api/incidents", "/api/silema/interaction"} {
		for _, token := range []string{"", testToken} {
			req, err := http.NewRequest(http.MethodGet, srv.URL+path, nil)
			if err != nil {
				t.Fatal(err)
			}
			if token != "" {
				req.Header.Set("Authorization", "Bearer "+token)
			}
			resp, err := http.DefaultClient.Do(req)
			if err != nil {
				t.Fatal(err)
			}
			_ = resp.Body.Close()
			if resp.StatusCode != http.StatusNotFound {
				t.Errorf("legacy path %s (token=%t) status = %d, want 404", path, token != "", resp.StatusCode)
			}
		}
	}

	status, _ := httpJSON(t, http.MethodGet, srv.URL+"/api/private/unknown", "", nil)
	if status != http.StatusUnauthorized {
		t.Errorf("unknown private path without token status = %d, want 401", status)
	}
	req, err := http.NewRequest(http.MethodGet, srv.URL+"/api/private/unknown", nil)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Authorization", "Bearer "+testToken)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Errorf("unknown private path with token status = %d, want 404", resp.StatusCode)
	}
}
