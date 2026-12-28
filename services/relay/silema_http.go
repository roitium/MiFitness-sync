package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"time"
)

func (s *Relay) notifyPublic() {
	s.publicMu.Lock()
	close(s.publicNotify)
	s.publicNotify = make(chan struct{})
	s.publicMu.Unlock()
}

func (s *Relay) publicWaitChannel() <-chan struct{} {
	s.publicMu.Lock()
	defer s.publicMu.Unlock()
	return s.publicNotify
}

func (s *Relay) handleSilemaPage(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Cache-Control", "no-cache, no-store")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Referrer-Policy", "no-referrer")
	w.Header().Set("Content-Security-Policy", "default-src 'self'; script-src 'self' 'unsafe-inline' https://challenges.cloudflare.com; frame-src https://challenges.cloudflare.com; style-src 'self' 'unsafe-inline'; connect-src 'self' https://challenges.cloudflare.com; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'")
	w.WriteHeader(http.StatusOK)
	if r.Method == http.MethodGet {
		_, _ = w.Write(silemaHTML)
	}
}

var silemaAssetPaths = map[string]struct{ path, contentType string }{
	"/api/public/silema/assets/avatar.png":     {"web/assets/silema/avatar.png", "image/png"},
	"/api/public/silema/assets/interaction.js": {"web/assets/silema/interaction.js", "text/javascript; charset=utf-8"},
	"/api/public/silema/assets/sonner.js":      {"web/assets/sonner/sonner.js", "text/javascript; charset=utf-8"},
	"/api/public/silema/assets/sonner.css":     {"web/assets/sonner/sonner.css", "text/css; charset=utf-8"},
}

func (s *Relay) handlePublicSilemaAsset(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	embedded, ok := silemaAssetPaths[r.URL.Path]
	if !ok {
		http.NotFound(w, r)
		return
	}
	data, err := silemaAssetFS.ReadFile(embedded.path)
	if err != nil {
		log.Printf("read public silema asset failed: %v", err)
		http.Error(w, "asset unavailable", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", embedded.contentType)
	w.Header().Set("Content-Length", fmt.Sprintf("%d", len(data)))
	if embedded.contentType == "image/png" {
		w.Header().Set("Cache-Control", "public, max-age=86400")
	} else {
		w.Header().Set("Cache-Control", "no-cache")
	}
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.WriteHeader(http.StatusOK)
	if r.Method == http.MethodGet {
		_, _ = w.Write(data)
	}
}

func (s *Relay) handlePublicSilema(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	w.Header().Set("Cache-Control", "no-store, no-transform")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Access-Control-Allow-Origin", "*")
	data, err := s.cachedPublicPayload(r.Context(), false)
	if err != nil {
		if r.Context().Err() != nil {
			return
		}
		log.Printf("public silema status failed: %v", err)
		writeAPIError(w, http.StatusInternalServerError, "failed to build public status")
		return
	}
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(data)
}

func (s *Relay) handlePublicSilemaStream(w http.ResponseWriter, r *http.Request) {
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
	_, _ = fmt.Fprint(w, "retry: 5000\n\n")
	flusher.Flush()

	var last []byte
	writeUpdate := func(keepAliveWhenSame bool) bool {
		data, err := s.cachedPublicPayload(r.Context(), false)
		if err != nil {
			if r.Context().Err() != nil {
				return false
			}
			log.Printf("public silema stream status failed: %v", err)
			return true
		}
		if len(last) == 0 || !bytes.Equal(last, data) {
			last = append(last[:0], data...)
			if _, err := fmt.Fprintf(w, "event: status\ndata: %s\n\n", data); err != nil {
				return false
			}
		} else if keepAliveWhenSame {
			if _, err := fmt.Fprint(w, ": keep-alive\n\n"); err != nil {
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

func (s *Relay) handlePrivacy(w http.ResponseWriter, r *http.Request) {
	switch r.Method {
	case http.MethodGet:
		st, err := s.store.GetSilemaState(r.Context())
		if err != nil {
			log.Printf("read privacy failed: %v", err)
			writeAPIError(w, http.StatusInternalServerError, "failed to read privacy")
			return
		}
		writeJSON(w, http.StatusOK, st)
	case http.MethodPost:
		r.Body = http.MaxBytesReader(w, r.Body, 4096)
		var body struct {
			Private *bool `json:"private"`
		}
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Private == nil {
			writeAPIError(w, http.StatusBadRequest, "body must be {\"private\": true|false}")
			return
		}
		s.visitorSendMu.Lock()
		defer s.visitorSendMu.Unlock()
		st, err := s.store.SetSilemaPrivate(r.Context(), *body.Private, s.now())
		if err != nil {
			log.Printf("update privacy failed: %v", err)
			writeAPIError(w, http.StatusInternalServerError, "failed to update privacy")
			return
		}
		s.refreshPublicAfterMutation(r.Context())
		writeJSON(w, http.StatusOK, st)
	default:
		writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
	}
}
