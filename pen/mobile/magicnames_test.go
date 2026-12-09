package mobile

import (
	"context"
	"crypto/rand"
	"errors"
	"net/netip"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/magicdns"
)

// withLookup swaps the MagicDNS lookup the name cache uses and clears the cache around the test.
func withLookup(t *testing.T, lookup func(ctx context.Context, name string, family magicdns.Family) ([]netip.Addr, error)) {
	t.Helper()
	old := magicNames.lookup
	magicNames.lookup = lookup
	magicNames.clear()
	t.Cleanup(func() {
		magicNames.lookup = old
		magicNames.clear()
	})
}

// nameNode is NodeFromHints for a fresh node identity (no network).
func nameNode(t *testing.T, hints, relays string) (*Node, error) {
	t.Helper()
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	return NodeFromHints(id.NodeID(), ident.B64.EncodeToString(id.NoisePub), hints, relays)
}

// A MagicDNS hint is kept as a name (never a dial URL), at most two per node; other names are dropped as before.
func TestNodeFromHintsKeepsAtMostTwoMagicDNSNames(t *testing.T) {
	hints := strings.Join([]string{
		"Studio.Tail1234.TS.NET:47021",
		"mini.tail1234.ts.net:47022",
		"third.tail1234.ts.net:47021",
		"example.com:47021",
		"100.64.0.9:47021",
	}, "\n")
	n, err := nameNode(t, hints, "")
	if err != nil {
		t.Fatal(err)
	}
	if got := strings.Join(n.names, ","); got != "studio.tail1234.ts.net:47021,mini.tail1234.ts.net:47022" {
		t.Fatalf("names = %q", got)
	}
	if got := n.DirectAddrs(); got != "ws://100.64.0.9:47021" {
		t.Fatalf("direct = %q", got)
	}
}

// A node with nothing but a name is a node: it is dialable through the name cache.
func TestNodeFromHintsAcceptsANameOnlyNode(t *testing.T) {
	if _, err := nameNode(t, "studio.tail1234.ts.net:47021", ""); err != nil {
		t.Fatalf("name-only node refused: %v", err)
	}
}

// A dial that has other paths never waits for a lookup; the name's literals join a later dial once resolved.
func TestNamedCandidatesNeverDelayADialWithOtherPaths(t *testing.T) {
	release := make(chan struct{})
	var calls atomic.Int32
	withLookup(t, func(ctx context.Context, name string, _ magicdns.Family) ([]netip.Addr, error) {
		calls.Add(1)
		select {
		case <-release:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
		return []netip.Addr{netip.MustParseAddr("100.101.1.2"), netip.MustParseAddr("fd7a:115c:a1e0::2")}, nil
	})
	n, err := nameNode(t, "studio.tail1234.ts.net:47021", "https://relay.example")
	if err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	if got := dialCandidates(context.Background(), n); len(got) != 0 {
		t.Fatalf("first dial candidates = %v, want none while the lookup runs", got)
	}
	if time.Since(start) > 200*time.Millisecond {
		t.Fatal("the dial waited for the lookup")
	}
	// The lookup the dial started is still in flight: refresh hands back its own done channel.
	done := magicNames.refresh("studio.tail1234.ts.net")
	close(release)
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("the background lookup never ended")
	}
	if !magicNames.fresh("studio.tail1234.ts.net") {
		t.Fatal("the background lookup filled nothing")
	}
	got := dialCandidates(context.Background(), n)
	if strings.Join(got, ",") != "ws://100.101.1.2:47021,ws://[fd7a:115c:a1e0::2]:47021" {
		t.Fatalf("second dial candidates = %v", got)
	}
	if calls.Load() != 1 {
		t.Fatalf("lookups = %d, want 1", calls.Load())
	}
}

// A node with only names waits (bounded) for its lookup and dials the checked literals.
func TestNamedCandidatesWaitWhenTheNodeHasNothingElse(t *testing.T) {
	withLookup(t, func(context.Context, string, magicdns.Family) ([]netip.Addr, error) {
		return []netip.Addr{netip.MustParseAddr("100.101.1.2")}, nil
	})
	n, err := nameNode(t, "studio.tail1234.ts.net:47021", "")
	if err != nil {
		t.Fatal(err)
	}
	if got := dialCandidates(context.Background(), n); strings.Join(got, ",") != "ws://100.101.1.2:47021" {
		t.Fatalf("candidates = %v", got)
	}
}

// An answer outside the tailnet (rebinding) or a failed lookup caches nothing and adds nothing.
func TestNamedCandidatesRefuseAnswersOutsideTheTailnet(t *testing.T) {
	for _, tc := range []struct {
		name string
		ans  []netip.Addr
		err  error
	}{
		{"public", []netip.Addr{netip.MustParseAddr("8.8.8.8")}, nil},
		{"lan", []netip.Addr{netip.MustParseAddr("192.168.1.2")}, nil},
		{"mixed", []netip.Addr{netip.MustParseAddr("100.101.1.2"), netip.MustParseAddr("127.0.0.1")}, nil},
		{"failed", nil, errors.New("no answer")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			withLookup(t, func(context.Context, string, magicdns.Family) ([]netip.Addr, error) { return tc.ans, tc.err })
			n, err := nameNode(t, "studio.tail1234.ts.net:47021", "")
			if err != nil {
				t.Fatal(err)
			}
			if got := dialCandidates(context.Background(), n); len(got) != 0 {
				t.Fatalf("candidates = %v", got)
			}
			if magicNames.fresh("studio.tail1234.ts.net") {
				t.Fatal("a refused answer was cached")
			}
		})
	}
}

// Entries expire, and ForgetRelayWinners clears the cache so the next path is resolved again.
func TestNameCacheExpiresAndClears(t *testing.T) {
	var calls atomic.Int32
	withLookup(t, func(context.Context, string, magicdns.Family) ([]netip.Addr, error) {
		calls.Add(1)
		return []netip.Addr{netip.MustParseAddr("100.101.1.2")}, nil
	})
	now := time.Unix(1_000, 0)
	old := magicNames.now
	magicNames.now = func() time.Time { return now }
	t.Cleanup(func() { magicNames.now = old })
	n, err := nameNode(t, "studio.tail1234.ts.net:47021", "")
	if err != nil {
		t.Fatal(err)
	}
	dialCandidates(context.Background(), n)
	dialCandidates(context.Background(), n)
	if calls.Load() != 1 {
		t.Fatalf("lookups = %d, want 1 while fresh", calls.Load())
	}
	now = now.Add(magicNameTTL + time.Second)
	if magicNames.fresh("studio.tail1234.ts.net") {
		t.Fatal("entry still fresh after its TTL")
	}
	dialCandidates(context.Background(), n)
	if calls.Load() != 2 {
		t.Fatalf("lookups = %d, want 2 after expiry", calls.Load())
	}
	ForgetRelayWinners()
	if magicNames.fresh("studio.tail1234.ts.net") {
		t.Fatal("ForgetRelayWinners kept the name cache")
	}
}

// A cancelled dial ends its wait for a lookup.
func TestNamedCandidatesWaitEndsWithTheDial(t *testing.T) {
	withLookup(t, func(ctx context.Context, _ string, _ magicdns.Family) ([]netip.Addr, error) {
		<-ctx.Done()
		return nil, ctx.Err()
	})
	n, err := nameNode(t, "studio.tail1234.ts.net:47021", "")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	start := time.Now()
	if got := dialCandidates(ctx, n); len(got) != 0 {
		t.Fatalf("candidates = %v", got)
	}
	if time.Since(start) > time.Second {
		t.Fatal("a cancelled dial kept waiting")
	}
}

func TestLocalTailnetAddressClassification(t *testing.T) {
	for addr, want := range map[string]bool{
		"100.64.0.1":        true,
		"100.127.0.1":       true,
		"fd7a:115c:a1e0::1": true,
		"192.168.1.2":       false,
		"100.128.0.1":       false,
		"fd00::1":           false,
	} {
		if got := isTailnetAddr(netip.MustParseAddr(addr)); got != want {
			t.Errorf("isTailnetAddr(%s) = %v, want %v", addr, got, want)
		}
	}
}

// A lookup still running from before a clear (an old network path) never stands in for a new one.
func TestClearStartsANewLookupBesideOneFromBefore(t *testing.T) {
	block := make(chan struct{})
	defer close(block)
	var cleared atomic.Bool
	withLookup(t, func(ctx context.Context, _ string, _ magicdns.Family) ([]netip.Addr, error) {
		if !cleared.Load() {
			select {
			case <-block:
			case <-ctx.Done():
			}
			return nil, errors.New("old path")
		}
		return []netip.Addr{netip.MustParseAddr("100.101.1.2")}, nil
	})
	magicNames.refresh("studio.tail1234.ts.net")
	cleared.Store(true)
	ForgetRelayWinners()
	select {
	case <-magicNames.refresh("studio.tail1234.ts.net"):
	case <-time.After(time.Second):
		t.Fatal("the new lookup waited for the one from before the clear")
	}
	if !magicNames.fresh("studio.tail1234.ts.net") {
		t.Fatal("the new lookup filled nothing")
	}
}
