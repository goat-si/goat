package pathrace

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// OpenPathsWinner names the URL that won as well as the label: a direct candidate's own URL under the label "direct",
// a relay's URL under its own URL (contract "Exact dial and the ready line": the path line names the address class).
func TestOpenPathsWinnerNamesTheURLThatWon(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	directURL := startDirectResponder(t, ctx, node)
	defer SetDirectHeadStart(time.Hour)()
	start := func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
			session.Payload{V: 1, Stream: "service", Name: "goat2"})
	}

	sec, used, winner, err := OpenPathsWinner(ctx, []string{deadURL(t), directURL}, []string{rs.URL}, node.NodeID(), start)
	if err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	if used != relay.DirectLabel || winner != directURL {
		t.Fatalf("direct win: used %q winner %q, want %q and %q", used, winner, relay.DirectLabel, directURL)
	}

	sec, used, winner, err = OpenPathsWinner(ctx, []string{deadURL(t)}, []string{rs.URL}, node.NodeID(), start)
	if err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	if used != rs.URL || winner != rs.URL {
		t.Fatalf("relay win: used %q winner %q, want the relay for both", used, winner)
	}
}

func TestCanceledConfirmationDoesNotRememberRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	defer ForgetNodeRelayWinner(node.NodeID())
	startRelayResponder(t, ctx, rs, node)
	race, stop := context.WithCancel(ctx)
	defer stop()
	race = relay.WithTrace(race, func(event, _ string, _ time.Duration) {
		if event == "confirmed" {
			stop()
		}
	})
	if used, err := raceOnce(race, node, client, []string{deadURL(t)}, []string{rs.URL}); err != context.Canceled || used != "" {
		t.Fatalf("canceled at confirmation: path %q, err %v", used, err)
	}
	if RelayWonLast(node.NodeID()) {
		t.Fatal("canceled dial changed the next race's head start")
	}
}
