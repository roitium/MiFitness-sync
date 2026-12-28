package main

import (
	"context"
	"errors"
	"fmt"
	"log"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"
)

type Config struct {
	Addr           string
	Token          string
	DBPath         string
	AllowedOrigins []string
	Visitor        visitorConfig
	incidentCopy   incidentTemplates
}

func LoadConfig() (Config, error) {
	cfg := Config{
		Addr:   strings.TrimSpace(os.Getenv("RELAY_ADDR")),
		Token:  strings.TrimSpace(os.Getenv("RELAY_TOKEN")),
		DBPath: strings.TrimSpace(os.Getenv("RELAY_DB")),
	}
	if cfg.Addr == "" {
		cfg.Addr = ":8787"
	}
	if cfg.DBPath == "" {
		cfg.DBPath = "relay.db"
	}
	if cfg.Token == "" {
		return cfg, fmt.Errorf("RELAY_TOKEN is required")
	}
	origins := strings.TrimSpace(os.Getenv("RELAY_ALLOWED_ORIGINS"))
	if origins != "" {
		for _, part := range strings.Split(origins, ",") {
			if trimmed := strings.TrimSpace(part); trimmed != "" {
				cfg.AllowedOrigins = append(cfg.AllowedOrigins, trimmed)
			}
		}
	}
	visitor, err := loadVisitorConfig()
	if err != nil {
		return cfg, err
	}
	cfg.Visitor = visitor
	cfg.incidentCopy, err = loadIncidentTemplates(strings.TrimSpace(os.Getenv("RELAY_INCIDENT_TEMPLATES_FILE")))
	return cfg, err
}

func main() {
	log.SetFlags(log.LstdFlags | log.LUTC)
	cfg, err := LoadConfig()
	if err != nil {
		log.Fatalf("config error: %v", err)
	}
	store, err := OpenStore(cfg.DBPath)
	if err != nil {
		log.Fatalf("open store: %v", err)
	}
	defer store.Close()
	if autoIncidentsEnabled {
		if err := store.backfillIncidentTitles(context.Background(), cfg.incidentCopy); err != nil {
			log.Fatalf("backfill incident titles: %v", err)
		}
	}

	relay := NewRelay(cfg, store)
	server := &http.Server{
		Addr:              cfg.Addr,
		Handler:           relay.Handler(),
		ReadHeaderTimeout: 5 * time.Second,
	}

	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)

	errCh := make(chan error, 1)
	go func() {
		log.Printf("Kairo relay listening on %s (db=%s)", cfg.Addr, cfg.DBPath)
		errCh <- server.ListenAndServe()
	}()

	select {
	case sig := <-stop:
		log.Printf("shutdown signal: %s", sig)
	case err := <-errCh:
		if !errors.Is(err, http.ErrServerClosed) {
			log.Fatalf("server error: %v", err)
		}
		return
	}

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := server.Shutdown(ctx); err != nil {
		log.Printf("graceful shutdown: %v", err)
	}
	_ = store.Close()
	log.Printf("relay stopped")
}
