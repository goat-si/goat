package relay_test

import (
	"context"
	"net/http"
	"net/http/httptest"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestDialAttachesEntitlementBearerHeaderAndNeverInQuery(t *testing.T) {
	var mu sync.Mutex
	var auths []string
	var queries []string

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		auths = append(auths, r.Header.Get("Authorization"))
		queries = append(queries, r.URL.RawQuery)
		mu.Unlock()
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{CompressionMode: websocket.CompressionDisabled})
		if err != nil {
			return
		}
		defer ws.CloseNow()
		for {
			if _, _, err := ws.Read(r.Context()); err != nil {
				return
			}
		}
	}))
	defer srv.Close()

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()

	// 1. With entitlement on ctx -> Authorization: Bearer header, empty query.
	c1, err := relay.Dial(relay.WithEntitlement(ctx, "ent-client-jwt-1"), srv.URL, id.NodeID())
	if err != nil {
		t.Fatalf("Dial with entitlement: %v", err)
	}
	c1.Close(wire.CodeNormal)

	// 2. Without entitlement -> no Authorization header.
	c2, err := relay.Dial(ctx, srv.URL, id.NodeID())
	if err != nil {
		t.Fatalf("Dial without entitlement: %v", err)
	}
	c2.Close(wire.CodeNormal)

	// 3. Negative security test: DialDirect MUST NEVER leak entitlement tokens over plain ws://.
	c3, err := relay.DialDirect(relay.WithEntitlement(ctx, "ent-secret-must-not-leak"), srv.URL, id.NodeID())
	if err != nil {
		t.Fatalf("DialDirect: %v", err)
	}
	c3.Close(wire.CodeNormal)

	mu.Lock()
	defer mu.Unlock()
	if len(auths) != 3 {
		t.Fatalf("captured %d requests, want 3", len(auths))
	}
	if auths[0] != "Bearer ent-client-jwt-1" {
		t.Fatalf("relay Dial Authorization = %q, want %q", auths[0], "Bearer ent-client-jwt-1")
	}
	if queries[0] != "" {
		t.Fatalf("relay Dial leaked query %q, want empty", queries[0])
	}
	if auths[1] != "" {
		t.Fatalf("unauthenticated relay Dial Authorization = %q, want empty", auths[1])
	}
	if auths[2] != "" {
		t.Fatalf("DialDirect leaked Authorization header %q, want empty", auths[2])
	}
}

func TestTunnelAttachesEntitlementHeaderOnProbeAndOpen(t *testing.T) {
	var mu sync.Mutex
	var tunnelAuths []string
	var tunnelQueries []string
	probed := make(chan struct{}, 4)

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if len(r.URL.Path) >= len("/v2/tunnel/") && r.URL.Path[:len("/v2/tunnel/")] == "/v2/tunnel/" {
			mu.Lock()
			tunnelAuths = append(tunnelAuths, r.Header.Get("Authorization"))
			tunnelQueries = append(tunnelQueries, r.URL.RawQuery)
			mu.Unlock()
		}
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{CompressionMode: websocket.CompressionDisabled})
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
				_ = ws.Write(r.Context(), websocket.MessageText, []byte("pong"))
				select {
				case probed <- struct{}{}:
				default:
				}
			}
		}
	}))
	defer srv.Close()

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()

	tunnels := relay.NewTunnels()
	tunnels.Entitlement = func() string { return "ent-tunnel-jwt-2" }
	tctx := relay.WithTunnels(ctx, tunnels)

	// First dial triggers background tunnel probe carrying Entitlement header.
	c1, err := relay.Dial(tctx, srv.URL, id.NodeID())
	if err != nil {
		t.Fatalf("initial Dial: %v", err)
	}
	c1.Close(wire.CodeNormal)

	select {
	case <-probed:
	case <-ctx.Done():
		t.Fatal("timed out waiting for tunnel probe")
	}

	// Wait briefly for probe to mark relay supported, then retire and open a fresh tunnel with ctx override.
	deadline := time.Now().Add(2 * time.Second)
	for !tunnels.Supported(srv.URL) && time.Now().Before(deadline) {
		time.Sleep(10 * time.Millisecond)
	}
	if !tunnels.Supported(srv.URL) {
		t.Fatal("tunnel probe did not mark relay supported")
	}
	tunnels.Retire()

	c2, err := relay.Dial(relay.WithEntitlement(tctx, "ent-tunnel-override-3"), srv.URL, id.NodeID())
	if err != nil {
		t.Fatalf("second Dial over tunnel: %v", err)
	}
	c2.Close(wire.CodeNormal)

	mu.Lock()
	defer mu.Unlock()
	if len(tunnelAuths) < 2 {
		t.Fatalf("captured %d tunnel upgrades, want >= 2", len(tunnelAuths))
	}
	if tunnelAuths[0] != "Bearer ent-tunnel-jwt-2" {
		t.Fatalf("tunnel probe Authorization = %q, want %q", tunnelAuths[0], "Bearer ent-tunnel-jwt-2")
	}
	if tunnelAuths[1] != "Bearer ent-tunnel-override-3" {
		t.Fatalf("tunnel open Authorization = %q, want %q", tunnelAuths[1], "Bearer ent-tunnel-override-3")
	}
	for i, q := range tunnelQueries {
		if q != "" {
			t.Fatalf("tunnel upgrade %d leaked query %q", i, q)
		}
	}
}

func TestDialRefusesRedirectAndNeverForwardsEntitlement(t *testing.T) {
	var mu sync.Mutex
	var targetAuth string
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		targetAuth = r.Header.Get("Authorization")
		mu.Unlock()
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{CompressionMode: websocket.CompressionDisabled})
		if err == nil {
			ws.CloseNow()
		}
	}))
	defer target.Close()

	redirector := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, target.URL+r.URL.Path, http.StatusTemporaryRedirect)
	}))
	defer redirector.Close()

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()

	if c, err := relay.Dial(relay.WithEntitlement(ctx, "secret-ent-must-not-redirect"), redirector.URL, id.NodeID()); err == nil {
		c.Close(wire.CodeNormal)
		t.Fatal("relay.Dial followed HTTP 307 redirect, want error")
	}
	mu.Lock()
	got := targetAuth
	mu.Unlock()
	if got != "" {
		t.Fatalf("redirect target received Authorization %q, want empty", got)
	}
}
