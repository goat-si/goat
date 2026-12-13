package penbridge

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/mobile"
)

// An open that loses a resume race and a canceled media fetch must release the
// peer even when the service never answers the first handshake frame.
func TestCancelReleasesPendingPenHandshake(t *testing.T) {
	for _, name := range []string{"socket", "media"} {
		t.Run(name, func(t *testing.T) {
			started := make(chan struct{})
			closed := make(chan error, 1)
			ctx, stop := context.WithTimeout(t.Context(), 25*time.Second)
			defer stop()
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if !strings.HasPrefix(r.URL.Path, "/v1/client/") {
					http.NotFound(w, r) // independent v2 support probe
					return
				}
				ws, err := websocket.Accept(w, r, nil)
				if err != nil {
					t.Error(err)
					return
				}
				defer ws.CloseNow()
				typ, _, err := ws.Read(ctx)
				if err != nil || typ != websocket.MessageBinary {
					t.Errorf("first frame: %v, %v", typ, err)
					return
				}
				close(started)
				_, _, err = ws.Read(ctx)
				closed <- err
			}))
			defer srv.Close()
			id, peer := testPeers(t)
			node, err := mobile.NewNode(peer.NodeID(), peer.NoisePub(), srv.URL)
			if err != nil {
				t.Fatal(err)
			}
			op := NewOp()
			req, cancel := context.WithCancel(ctx)
			defer cancel()
			defer op.Cancel()
			result := make(chan error, 1)
			go func() {
				if name == "media" {
					_, err := defaultProxyDial(req, id, node, "goat2", 15*time.Second)
					result <- err
				} else {
					_, err := op.OpenSocket(id, node, "goat2", "/ws", 15000)
					result <- err
				}
			}()
			select {
			case <-started:
			case err := <-result:
				t.Fatalf("open ended before handshake: %v", err)
			case <-ctx.Done():
				t.Fatal("no handshake frame")
			}
			at := time.Now()
			if name == "socket" {
				op.Cancel()
			} else {
				cancel()
			}
			select {
			case err := <-result:
				if name == "socket" && (err == nil || err.Error() != "cancelled") {
					t.Fatalf("socket: %v", err)
				}
				if name == "media" && !errors.Is(err, context.Canceled) {
					t.Fatalf("media: %v", err)
				}
			case <-time.After(2 * time.Second):
				t.Fatal("cancel did not return")
			}
			select {
			case err := <-closed:
				if websocket.CloseStatus(err) == -1 || ctx.Err() != nil {
					t.Fatalf("wanted peer close, got %v", err)
				}
				elapsed := time.Since(at)
				t.Logf("peer closed %v after cancellation", elapsed)
				if elapsed > 2*time.Second {
					t.Errorf("canceled dial held the relay connection for %v, want under 2s", elapsed)
				}
			case <-time.After(13 * time.Second):
				t.Fatal("canceled dial still holds the relay connection after 13s")
			}
		})
	}
}

func TestPreCanceledOpensKeepIdleHTTP(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/a"); err != nil {
		t.Fatal(err)
	}
	op := NewOp()
	op.Cancel()
	if _, err := op.OpenSocket(id, node, "goat2", "/ws", 15000); err == nil || err.Error() != "cancelled" {
		t.Fatalf("socket: %v", err)
	}
	ctx, cancel := context.WithCancel(t.Context())
	cancel()
	if _, err := defaultProxyDial(ctx, id, node, "goat2", time.Second); !errors.Is(err, context.Canceled) {
		t.Fatalf("media: %v", err)
	}
	if _, _, err := fetchText(t, id, node, "/b"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("HTTP dials = %d, want one reused connection", got)
	}
}
