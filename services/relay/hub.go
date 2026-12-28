package main

import (
	"context"
	"encoding/json"
	"errors"
	"sync"
	"time"

	"github.com/coder/websocket"
)

type deviceConn struct {
	conn        *websocket.Conn
	connectedAt int64
	writeMu     sync.Mutex
}

// writeFrame serializes writes to the device socket across the read loop and
// command delivery from HTTP handlers.
func (d *deviceConn) writeFrame(ctx context.Context, value any) error {
	data, err := json.Marshal(value)
	if err != nil {
		return err
	}
	writeCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	d.writeMu.Lock()
	defer d.writeMu.Unlock()
	return d.conn.Write(writeCtx, websocket.MessageText, data)
}

func (d *deviceConn) writeRaw(ctx context.Context, data []byte) error {
	writeCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	d.writeMu.Lock()
	defer d.writeMu.Unlock()
	return d.conn.Write(writeCtx, websocket.MessageText, data)
}

type clientConn struct {
	conn      *websocket.Conn
	send      chan []byte
	done      chan struct{}
	closeOnce sync.Once
}

func newClientConn(conn *websocket.Conn) *clientConn {
	return &clientConn{
		conn: conn,
		send: make(chan []byte, 32),
		done: make(chan struct{}),
	}
}

func (c *clientConn) stop() {
	c.closeOnce.Do(func() { close(c.done) })
}

func (c *clientConn) enqueueLocked(data []byte) bool {
	select {
	case c.send <- data:
		return true
	default:
		return false
	}
}

type Hub struct {
	mu      sync.Mutex
	device  *deviceConn
	clients map[*clientConn]struct{}
}

func NewHub() *Hub {
	return &Hub{clients: make(map[*clientConn]struct{})}
}

func (h *Hub) SetDevice(d *deviceConn) *deviceConn {
	h.mu.Lock()
	defer h.mu.Unlock()
	old := h.device
	h.device = d
	return old
}

func (h *Hub) ClearDevice(d *deviceConn) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.device == d {
		h.device = nil
		return true
	}
	return false
}

func (h *Hub) Device() *deviceConn {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.device
}

func (h *Hub) SendToDevice(ctx context.Context, expected *deviceConn, data []byte) error {
	h.mu.Lock()
	current := h.device
	h.mu.Unlock()
	if current == nil || current != expected {
		return errors.New("device not connected")
	}
	return current.writeRaw(ctx, data)
}

func (h *Hub) Online() bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.device != nil
}

func (h *Hub) DeviceConnectedAt() int64 {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.device == nil {
		return 0
	}
	return h.device.connectedAt
}

func (h *Hub) AddClient(c *clientConn, initial ...[]byte) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.clients[c] = struct{}{}
	for _, frame := range initial {
		if !c.enqueueLocked(frame) {
			delete(h.clients, c)
			return false
		}
	}
	return true
}

func (h *Hub) RemoveClient(c *clientConn) {
	h.mu.Lock()
	delete(h.clients, c)
	c.stop()
	h.mu.Unlock()
}

// Broadcast sends a snapshot/event to every connected client without blocking the caller.
// Slow clients simply miss intermediate frames; every normal broadcast is a full latest snapshot,
// so the next update repairs their state.
func (h *Hub) Broadcast(data []byte) int {
	h.mu.Lock()
	defer h.mu.Unlock()
	dropped := 0
	for c := range h.clients {
		if !c.enqueueLocked(data) {
			dropped++
		}
	}
	return dropped
}

func (h *Hub) ClientCount() int {
	h.mu.Lock()
	defer h.mu.Unlock()
	return len(h.clients)
}
