package relay_test

import (
	"context"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/relay"
)

func TestUplinkAttachesEntitlementHeaderAndPicksUpRotationOnRedial(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	var currentToken atomic.Value
	currentToken.Store("tok-initial-1")

	seenAuth := make(chan string, 8)
	seenQuery := make(chan string, 8)

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		auth := r.Header.Get("Authorization")
		seenAuth <- auth
		seenQuery <- r.URL.RawQuery
		if auth != "Bearer tok-initial-1" && auth != "Bearer tok-rotated-2" {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		if err := ws.Write(ctx, websocket.MessageBinary, make([]byte, 32)); err != nil {
			return
		}
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		for {
			typ, p, err := ws.Read(ctx)
			if err != nil {
				return
			}
			if typ == websocket.MessageText && string(p) == "ping" {
				if err := ws.Write(ctx, websocket.MessageText, []byte("pong")); err != nil {
					return
				}
			}
		}
	}))
	defer srv.Close()

	id := newID(t)
	u := relay.NewUplink(srv.URL, id)
	u.MinBackoff = 10 * time.Millisecond
	u.Entitlement = func() string {
		s, _ := currentToken.Load().(string)
		return s
	}
	u.Headers = func() http.Header {
		return http.Header{"X-Custom-Test": []string{"ok"}}
	}
	ev := make(chan bool, 16)
	u.OnState = func(up bool) { ev <- up }

	done := make(chan error, 1)
	go func() { done <- u.Run(ctx) }()

	// Initial dial sends Authorization: Bearer tok-initial-1 and no query parameters.
	select {
	case got := <-seenAuth:
		if got != "Bearer tok-initial-1" {
			t.Fatalf("first dial Authorization = %q, want %q", got, "Bearer tok-initial-1")
		}
	case <-ctx.Done():
		t.Fatal("timed out waiting for first dial")
	}
	if q := <-seenQuery; q != "" {
		t.Fatalf("first dial carried URL query %q, want empty", q)
	}
	if up := <-ev; !up {
		t.Fatal("uplink did not come up on first token")
	}

	// Rotate token and trigger Redial: next dial immediately carries tok-rotated-2.
	currentToken.Store("tok-rotated-2")
	u.Redial()

	select {
	case got := <-seenAuth:
		if got != "Bearer tok-rotated-2" {
			t.Fatalf("redial Authorization = %q, want %q", got, "Bearer tok-rotated-2")
		}
	case <-ctx.Done():
		t.Fatal("timed out waiting for rotated redial")
	}
	if q := <-seenQuery; q != "" {
		t.Fatalf("redial carried URL query %q, want empty", q)
	}

	cancel()
	<-done
}

// A Redial while a dial is still in flight (upgraded, waiting for the challenge) must not be lost: the in-flight
// socket was built with the old entitlement, so it ends as soon as it would come up and the next dial carries the
// new token. Before, the stale socket authenticated and stayed up until something else dropped it, so a waitlist
// token set during the first dial was never offered to the relay (pen daemon
// TestAnUplinkWithWaitlistEntitlementIsRejected on a loaded runner).
func TestUplinkRedialDuringAnInFlightDialRedialsWithTheNewEntitlement(t *testing.T) {
	// Each wait is bounded on its own, armed only once the step before it was seen (the first dial reached the
	// server, then the redial was asked for), so a slow runner cannot spend one wait's budget on another step.
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	var currentToken atomic.Value
	currentToken.Store("")
	seenAuth := make(chan string, 8)
	release := make(chan struct{})
	var dials atomic.Int32

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		first := dials.Add(1) == 1
		seenAuth <- r.Header.Get("Authorization")
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		if first {
			// Hold the challenge until the test has redialed: the uplink is mid-dial, with no live socket to drop.
			select {
			case <-release:
			case <-ctx.Done():
				return
			}
		}
		if err := ws.Write(ctx, websocket.MessageBinary, make([]byte, 32)); err != nil {
			return
		}
		for {
			if _, _, err := ws.Read(ctx); err != nil {
				return
			}
		}
	}))
	defer srv.Close()

	u := relay.NewUplink(srv.URL, newID(t))
	u.MinBackoff = 10 * time.Millisecond
	u.Entitlement = func() string {
		s, _ := currentToken.Load().(string)
		return s
	}
	done := make(chan error, 1)
	go func() { done <- u.Run(ctx) }()

	select {
	case got := <-seenAuth:
		if got != "" {
			t.Fatalf("first dial Authorization = %q, want none", got)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("timed out waiting for first dial")
	}
	currentToken.Store("tok-after-sign-in")
	u.Redial()
	close(release)

	select {
	case got := <-seenAuth:
		if got != "Bearer tok-after-sign-in" {
			t.Fatalf("redial Authorization = %q, want %q", got, "Bearer tok-after-sign-in")
		}
	case <-time.After(10 * time.Second):
		// Without the fix the stale socket stays up for good, so any bound tells the two apart.
		t.Fatal("a Redial during an in-flight dial was lost: the stale socket stayed up and no new dial came")
	}
	cancel()
	<-done
}
