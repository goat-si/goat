package pathrace

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// delayedRelay is a relay that holds every client message d before it reaches the node: a path that answers later.
func delayedRelay(t *testing.T, d time.Duration) *relaytest.Server {
	t.Helper()
	rs := relaytest.NewUnstarted()
	rs.ForwardDelay = d
	rs.Start()
	t.Cleanup(rs.Close)
	return rs
}

// The node's primary relay (the first the caller names) wins over a later relay that would answer a little sooner:
// the later relays wait PrimaryHeadStart for it. Production hosts and phones kept landing on a fallback relay that
// answers in about 2.4 s while the primary (about 0.1 s) was healthy, and stayed there.
func TestAHealthyPrimaryRelayWinsOverALaterRelayThatAnswersSooner(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	ForgetRelayWinners()
	primary := delayedRelay(t, 60*time.Millisecond)
	second := relaytest.New()
	defer second.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, primary, node)
	startRelayResponder(t, ctx, second, node)

	for i := range 3 {
		used, err := raceOnce(ctx, node, client, nil, []string{primary.URL, second.URL})
		if err != nil {
			t.Fatalf("race %d: %v", i, err)
		}
		if used != primary.URL {
			t.Fatalf("race %d: the later relay won (%q) while the primary answers within its head start", i, used)
		}
	}
}

// The head start never holds the later relays behind a primary that already failed: with an hour-long head start a
// dead primary still lets the second relay win at once.
func TestALaterRelayStartsAtOnceWhenThePrimaryRelayFails(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	ForgetRelayWinners()
	defer SetPrimaryHeadStart(time.Hour)()
	second := relaytest.New()
	defer second.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, second, node)

	used, err := raceOnce(ctx, node, client, nil, []string{deadURL(t), second.URL})
	if err != nil || used != second.URL {
		t.Fatalf("used %q err %v, want the second relay once the primary failed", used, err)
	}
}

// A primary that hangs holds the later relays only for the head start, then they race as before.
func TestALaterRelayWinsAfterTheHeadStartWhenThePrimaryRelayHangs(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	ForgetRelayWinners()
	defer SetPrimaryHeadStart(50 * time.Millisecond)()
	second := relaytest.New()
	defer second.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, second, node)

	start := time.Now()
	used, err := raceOnce(ctx, node, client, nil, []string{silentURL(t), second.URL})
	if err != nil || used != second.URL {
		t.Fatalf("used %q err %v, want the second relay after the head start", used, err)
	}
	if took := time.Since(start); took < 50*time.Millisecond {
		t.Fatalf("the second relay won after %v, before the primary's 50ms head start", took)
	}
}

func TestPrimaryHeadStartIs150ms(t *testing.T) {
	if got := PrimaryHeadStart(); got != 150*time.Millisecond {
		t.Fatalf("PrimaryHeadStart() = %v, want 150ms", got)
	}
}
