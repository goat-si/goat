package relay

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestClientConnWatchdogClosesSilentSocketAndKeepsActiveSocketAlive(t *testing.T) {
	oldInterval := clientPingInterval
	clientPingInterval = 40 * time.Millisecond
	t.Cleanup(func() { clientPingInterval = oldInterval })

	// 1. Silent server accepts WS and never sends anything (simulating a blackholed Tailnet drop).
	silentSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		// Keep reading so client pings succeed on write, but never reply with pong or binary data.
		for {
			if _, _, err := ws.Read(r.Context()); err != nil {
				return
			}
		}
	}))
	defer silentSrv.Close()

	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	conn, err := DialDirect(ctx, silentSrv.URL, "node-silent")
	if err != nil {
		t.Fatalf("DialDirect silent: %v", err)
	}
	defer conn.Close(1000)

	recvDone := make(chan error, 1)
	go func() {
		_, err := conn.Recv(ctx)
		recvDone <- err
	}()
	select {
	case err := <-recvDone:
		if err == nil {
			t.Fatal("expected error when silent socket closed by watchdog")
		}
	case <-time.After(600 * time.Millisecond):
		t.Fatal("silent clientConn did not close within 2 * clientPingInterval watchdog")
	}

	// 2. Active server replies with text "pong" to text "ping" -> socket stays alive well past 2 * clientPingInterval.
	activeSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		for {
			typ, p, err := ws.Read(r.Context())
			if err != nil {
				return
			}
			if typ == websocket.MessageText && string(p) == "ping" {
				if err := ws.Write(r.Context(), websocket.MessageText, []byte("pong")); err != nil {
					return
				}
			}
		}
	}))
	defer activeSrv.Close()

	// Also verify DialRace winner starts the watchdog AFTER DialRace (not reusing pongOnce).
	c2, _, err := DialRace(ctx, []string{strings.TrimSpace(activeSrv.URL)}, "node-active")
	if err != nil {
		t.Fatalf("DialRace active: %v", err)
	}
	defer c2.Close(1000)

	aliveDone := make(chan error, 1)
	go func() {
		_, err := c2.Recv(ctx)
		aliveDone <- err
	}()
	select {
	case err := <-aliveDone:
		t.Fatalf("active socket closed unexpectedly while receiving pongs: %v", err)
	case <-time.After(220 * time.Millisecond):
		// Stayed alive across > 5 ping intervals!
	}
}
