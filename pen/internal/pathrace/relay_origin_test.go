package pathrace

import (
	"context"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// One relay named under two spellings (http and ws, or https and wss, as a phone's saved relays and a node's relay
// refresh write it) is raced once.
func TestARelayNamedUnderTwoSpellingsIsRacedOnce(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	// Every relay starts at once, so a relay raced twice would show as two dials.
	defer SetPrimaryHeadStart(0)()
	ForgetRelayWinners()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	other := "ws://" + strings.TrimPrefix(rs.URL, "http://") + "/"

	var mu sync.Mutex
	dialed := map[string]int{}
	tctx := relay.WithTrace(ctx, func(event, url string, _ time.Duration) {
		if event == "ws" || event == "failed" || event == "cancelled" {
			mu.Lock()
			dialed[url]++
			mu.Unlock()
		}
	})
	if _, err := raceOnce(tctx, node, client, nil, []string{rs.URL, other}); err != nil {
		t.Fatal(err)
	}
	mu.Lock()
	defer mu.Unlock()
	if dialed[other] != 0 || dialed[rs.URL] != 1 {
		t.Fatalf("dials %v, want only %s once", dialed, rs.URL)
	}
}


// A direct candidate and a relay on the same origin are two paths (the direct dial carries no credentials and follows
// no redirect): both are dialed.
func TestADirectCandidateAndARelayOnOneOriginAreBothDialed(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	defer SetDirectHeadStart(0)()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	direct := "ws://" + strings.TrimPrefix(rs.URL, "http://")

	var mu sync.Mutex
	dialed := map[string]bool{}
	tctx := relay.WithTrace(ctx, func(event, url string, _ time.Duration) {
		if event == "ws" {
			mu.Lock()
			dialed[url] = true
			mu.Unlock()
		}
	})
	if _, err := raceOnce(tctx, node, client, []string{direct}, []string{rs.URL}); err != nil {
		t.Fatal(err)
	}
	// The loser finishes its dial within the race's bound.
	deadline := time.Now().Add(5 * time.Second)
	for {
		mu.Lock()
		both := dialed[direct] && dialed[rs.URL]
		mu.Unlock()
		if both {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("dialed %v, want both the direct candidate %s and the relay %s", dialed, direct, rs.URL)
		}
		time.Sleep(5 * time.Millisecond) // discipline-allow: test-fixed-sleep poll period of a wait bounded by its 5 s deadline
	}
}
