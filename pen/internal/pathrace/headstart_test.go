package pathrace

import (
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"net"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// raceOnce opens one goat2 service session to node over direct and relays, closes it, and names the winner.
func raceOnce(ctx context.Context, node, client *ident.Identity, direct, relays []string) (string, error) {
	sec, used, err := OpenPaths(ctx, direct, relays, node.NodeID(), func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
			session.Payload{V: 1, Stream: "service", Name: "goat2"})
	})
	if err != nil {
		return "", err
	}
	sec.Close(wire.CodeNormal)
	return used, nil
}

// deadURL is a ws URL whose port refuses connections, so a direct dial to it fails at once.
func deadURL(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	u := "ws://" + ln.Addr().String()
	ln.Close()
	return u
}

// silentURL is a ws URL that accepts TCP and never answers the upgrade, as a blackholed LAN address does.
func silentURL(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				_, _ = io.Copy(io.Discard, c)
			}()
		}
	}()
	return "ws://" + ln.Addr().String()
}

func identities(t *testing.T) (node, client *ident.Identity) {
	t.Helper()
	var err error
	if node, err = ident.Generate(rand.Reader); err != nil {
		t.Fatal(err)
	}
	if client, err = ident.Generate(rand.Reader); err != nil {
		t.Fatal(err)
	}
	return node, client
}

// The relays wait 100 ms for the direct candidates (mobile PRD Phase 0; was 300 ms).
func TestDirectHeadStartIs100ms(t *testing.T) {
	if got := DirectHeadStart(); got != 100*time.Millisecond {
		t.Fatalf("DirectHeadStart() = %v, want 100ms", got)
	}
}

// After a relay won a node's race with direct candidates, the next race to that node starts the relays together with
// the direct candidates: with a one-hour head start and a direct candidate that never answers, only that rule lets the
// relay win inside the test's 10 s bound. Another node keeps the full head start.
func TestARelayWinStartsTheNextRaceRelaysAtOnce(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	defer SetDirectHeadStart(time.Hour)()

	// Race 1: the direct candidate refuses, so the relays start when it fails, and the relay wins.
	used, err := raceOnce(ctx, node, client, []string{deadURL(t)}, []string{rs.URL})
	if err != nil || used != rs.URL {
		t.Fatalf("race 1: used %q err %v, want the relay", used, err)
	}
	if !RelayWonLast(node.NodeID()) {
		t.Fatal("a relay won the race with a direct candidate, but RelayWonLast is false")
	}

	// Race 2: a silent direct candidate would hold the relays for the hour; the remembered relay win skips the wait.
	used, err = raceOnce(ctx, node, client, []string{silentURL(t)}, []string{rs.URL})
	if err != nil || used != rs.URL {
		t.Fatalf("race 2: used %q err %v, want the relay at once", used, err)
	}

	// Another node has no relay win on record: its relays still wait out the head start (here: past the 300 ms bound).
	other, _ := identities(t)
	startRelayResponder(t, ctx, rs, other)
	short, stop := context.WithTimeout(ctx, 300*time.Millisecond)
	defer stop()
	if used, err := raceOnce(short, other, client, []string{silentURL(t)}, []string{rs.URL}); err == nil {
		t.Fatalf("the other node's relay won (%q) inside the hour head start", used)
	}
}

// A direct win takes the node out of the relay winners, so its next race waits the head start again.
func TestADirectWinRestoresTheHeadStart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	directURL := startDirectResponder(t, ctx, node)
	defer SetDirectHeadStart(time.Hour)()

	if used, err := raceOnce(ctx, node, client, []string{deadURL(t)}, []string{rs.URL}); err != nil || used != rs.URL {
		t.Fatalf("setup race: used %q err %v, want the relay", used, err)
	}
	if !RelayWonLast(node.NodeID()) {
		t.Fatal("RelayWonLast is false after a relay win")
	}
	// The relays now start at once, but the relay forwards nothing until the race is over, so the direct path wins.
	release := rs.HoldForwarding()
	used, err := raceOnce(ctx, node, client, []string{directURL}, []string{rs.URL})
	release()
	if err != nil || used != relay.DirectLabel {
		t.Fatalf("used %q err %v, want the direct path", used, err)
	}
	if RelayWonLast(node.NodeID()) {
		t.Fatal("RelayWonLast is still true after a direct win")
	}
}

// A relay-only race (no direct candidates) records nothing: there was no direct candidate to skip.
func TestARelayOnlyRaceRecordsNoRelayWin(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	defer SetDirectHeadStart(time.Hour)()
	if used, err := raceOnce(ctx, node, client, nil, []string{rs.URL}); err != nil || used != rs.URL {
		t.Fatalf("used %q err %v, want the relay", used, err)
	}
	if RelayWonLast(node.NodeID()) {
		t.Fatal("a relay-only race was recorded as a relay win")
	}
}

// The relay winners stay bounded however many nodes race, and a race whose every path failed records nothing.
func TestRelayWinnersAreBounded(t *testing.T) {
	defer SetDirectHeadStart(DirectHeadStart())()
	for i := range 3 * maxRelayWinners {
		noteWinner(fmt.Sprintf("node-%d", i), true)
	}
	relayWinners.Lock()
	n := len(relayWinners.m)
	relayWinners.Unlock()
	if n != maxRelayWinners {
		t.Fatalf("%d nodes remembered, want the bound %d", n, maxRelayWinners)
	}
	last := fmt.Sprintf("node-%d", 3*maxRelayWinners-1)
	if !RelayWonLast(last) {
		t.Fatal("the newest relay win was evicted")
	}
	noteWinner(last, false)
	if RelayWonLast(last) {
		t.Fatal("a direct win did not clear the node")
	}

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	node, client := identities(t)
	_, err := raceOnce(ctx, node, client, []string{deadURL(t)}, []string{deadURL(t)})
	if err == nil || errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("a race over dead paths: err %v, want a dial failure", err)
	}
	if RelayWonLast(node.NodeID()) {
		t.Fatal("a failed race was recorded as a relay win")
	}
}
