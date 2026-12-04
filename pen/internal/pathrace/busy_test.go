package pathrace

import (
	"context"
	"crypto/rand"
	"fmt"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// startAdmittingResponder serves node's sessions on rs with admit deciding each handshake before message 2. Every
// goroutine it starts is counted in wg and ends once ctx is done.
func startAdmittingResponder(t *testing.T, ctx context.Context, wg *sync.WaitGroup, rs *relaytest.Server, node *ident.Identity, admit func() error) {
	t.Helper()
	up := relay.NewUplink(rs.URL, node)
	wg.Go(func() { up.Run(ctx) })
	if err := rs.WaitOnline(ctx, node.NodeID()); err != nil {
		t.Fatal(err)
	}
	wg.Go(func() {
		for {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			wg.Go(func() {
				c := conn
				sec, err := session.Respond(ctx, c, node, node.NodeID(), func(byte, []byte, session.Payload) ([]byte, error) {
					return nil, admit()
				})
				if err != nil {
					return
				}
				defer sec.Close(wire.CodeNormal)
				for {
					msg, err := sec.Recv(ctx)
					if err != nil {
						return
					}
					if err := sec.Send(msg); err != nil {
						return
					}
				}
			})
		}
	})
}

// raceAfterClose races a phone's service session over two relays of one node: relay a refuses with code, relay b
// answers only once the race has traced a's close, so a's answer is always the first the race sees. At the end it
// cancels the responders first, then closes the relays, then waits (bounded) until every responder goroutine has
// ended, so none outlives the test and skews a later test's goroutine count (race_leak_test.go).
func raceAfterClose(t *testing.T, code uint16) (sec *session.Secure, used, relayB string, err error) {
	t.Helper()
	var wg sync.WaitGroup
	t.Cleanup(func() { // registered first, so it runs last
		done := make(chan struct{})
		go func() { wg.Wait(); close(done) }()
		select {
		case <-done:
		case <-time.After(10 * time.Second):
			t.Error("a responder goroutine was still running 10 s after the test")
		}
	})
	ra, rb := relaytest.New(), relaytest.New()
	t.Cleanup(ra.Close)
	t.Cleanup(rb.Close)
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	t.Cleanup(cancel) // registered last, so it runs first
	node, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	phone, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	aClosed := make(chan struct{})
	startAdmittingResponder(t, ctx, &wg, ra, node, func() error { return &relay.CloseError{Code: code} })
	startAdmittingResponder(t, ctx, &wg, rb, node, func() error {
		select {
		case <-aClosed:
			return nil
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(10 * time.Second):
			return fmt.Errorf("the race never traced relay a's close")
		}
	})
	closed := fmt.Sprintf("closed %d", code)
	var once sync.Once
	traced := relay.WithTrace(ctx, func(event, url string, _ time.Duration) {
		if url == ra.URL && event == closed {
			once.Do(func() { close(aClosed) })
		}
	})
	sec, used, err = OpenVia(traced, []string{ra.URL, rb.URL}, node.NodeID(), func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, phone, nil,
			session.Payload{V: 1, Stream: "service", Name: "goat2"})
	})
	return sec, used, rb.URL, err
}

// A node answers slot pressure with 4429 (contract "Phone slots"): that path fails alone and the race goes on, so a
// phone, old or new, still reaches the node on its other relay. pathrace needs no change for it: only 4401 and 4400
// are the node's answer.
func TestA4429OnOneRelayLeavesTheRaceToTheOtherRelays(t *testing.T) {
	sec, used, b, err := raceAfterClose(t, wire.CodeCaps)
	if err != nil {
		t.Fatalf("race after relay a's 4429: %v, want relay b to win", err)
	}
	defer sec.Close(wire.CodeNormal)
	if used != b {
		t.Fatalf("won on %q, want relay b %q", used, b)
	}
}

// The same race with 4401 ends at relay a's close: 4401 is the node's verdict on the key, which is why slot pressure
// must not use it.
func TestA4401OnOneRelayEndsTheRace(t *testing.T) {
	sec, _, _, err := raceAfterClose(t, wire.CodeNotAdmitted)
	if err == nil {
		sec.Close(wire.CodeNormal)
		t.Fatal("the race won after relay a's 4401, want the refusal")
	}
	if !NodeRefused(err) {
		t.Fatalf("race = %v, want the node's 4401", err)
	}
}
