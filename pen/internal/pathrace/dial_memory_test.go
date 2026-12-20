package pathrace

import (
	"context"
	"fmt"
	"slices"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestDialMemoryOrderTTLEvictionAndNetworkSwitch(t *testing.T) {
	now := time.Unix(1_767_225_600, 0).UTC()
	clock := func() time.Time { return now }
	mem := NewDialMemory(clock)

	cands := []string{"ws://10.0.0.1:443", "ws://10.0.0.2:443", "ws://10.0.0.3:443"}

	// Cold start preserves original order and deduplicates.
	ordered, remembered := mem.OrderCandidates("peer-a", "wifi-home", []string{cands[0], cands[1], cands[0], cands[2]})
	if remembered != "" {
		t.Fatalf("cold remembered = %q, want empty", remembered)
	}
	if !slices.Equal(ordered, cands) {
		t.Fatalf("cold order = %v, want %v", ordered, cands)
	}

	// Empty peer or candidate is ignored.
	mem.Record("", "wifi-home", cands[2])
	mem.Record("peer-a", "wifi-home", "")
	if mem.Len() != 0 {
		t.Fatalf("empty record stored entry: len=%d", mem.Len())
	}

	// Recording a live winning candidate puts it first without removing fallbacks.
	mem.Record("peer-a", "wifi-home", cands[2])
	ordered, remembered = mem.OrderCandidates("peer-a", "wifi-home", cands)
	want := []string{cands[2], cands[0], cands[1]}
	if remembered != cands[2] || !slices.Equal(ordered, want) {
		t.Fatalf("prioritized = (%v, %q), want (%v, %q)", ordered, remembered, want, cands[2])
	}

	// Unadvertised remembered candidate is never injected into the candidate list.
	ordered, remembered = mem.OrderCandidates("peer-a", "wifi-home", []string{cands[0], cands[1]})
	if remembered != "" || !slices.Equal(ordered, []string{cands[0], cands[1]}) {
		t.Fatalf("unadvertised winner injected: (%v, %q)", ordered, remembered)
	}

	// Network fingerprint mismatch does NOT prioritize another network's winner.
	ordered, remembered = mem.OrderCandidates("peer-a", "cell-lte", cands)
	if remembered != "" || !slices.Equal(ordered, cands) {
		t.Fatalf("fingerprint mismatch prioritized stale candidate: (%v, %q)", ordered, remembered)
	}

	// Lookup just before 24h TTL succeeds and does NOT extend recorded_at.
	now = now.Add(DialMemoryTTL - time.Second)
	if got, ok := mem.Lookup("peer-a", "wifi-home"); !ok || got != cands[2] {
		t.Fatalf("before TTL: (%q, %v), want (%q, true)", got, ok, cands[2])
	}

	// Advancing past 24h expires and lazily evicts the entry.
	now = now.Add(time.Second)
	if got, ok := mem.Lookup("peer-a", "wifi-home"); ok || got != "" {
		t.Fatalf("at TTL: (%q, %v), want empty/false", got, ok)
	}
	if mem.Len() != 0 {
		t.Fatalf("expired entry not evicted: len=%d", mem.Len())
	}

	// EvictOnFailure only removes matching candidate and leaves non-matching intact.
	mem.Record("peer-a", "wifi-home", cands[1])
	if mem.EvictOnFailure("peer-a", "wifi-home", cands[0]) {
		t.Fatal("EvictOnFailure evicted non-matching candidate")
	}
	if _, ok := mem.Lookup("peer-a", "wifi-home"); !ok {
		t.Fatal("non-matching failure removed valid entry")
	}
	if !mem.EvictOnFailure("peer-a", "wifi-home", cands[1]) {
		t.Fatal("EvictOnFailure failed to evict matching candidate")
	}
	if _, ok := mem.Lookup("peer-a", "wifi-home"); ok {
		t.Fatal("matching failure left stale entry")
	}

	// OnNetworkChange evicts entries from all other fingerprints immediately.
	mem.Record("peer-a", "wifi-home", cands[0])
	mem.Record("peer-b", "wifi-office", cands[1])
	mem.Record("peer-c", "cell-lte", cands[2])
	if evicted := mem.OnNetworkChange("cell-lte"); evicted != 2 {
		t.Fatalf("OnNetworkChange evicted %d, want 2", evicted)
	}
	if _, ok := mem.Lookup("peer-a", "wifi-home"); ok {
		t.Fatal("wifi-home survived OnNetworkChange(cell-lte)")
	}
	if got, ok := mem.Lookup("peer-c", "cell-lte"); !ok || got != cands[2] {
		t.Fatalf("cell-lte lost on OnNetworkChange(cell-lte): (%q, %v)", got, ok)
	}

	// Clock rewind never keeps an immortal entry.
	now = now.Add(-time.Minute)
	if _, ok := mem.Lookup("peer-c", "cell-lte"); ok {
		t.Fatal("entry survived clock rewind")
	}
}

func TestDialMemoryStrictEntryCapAndLRUEviction(t *testing.T) {
	now := time.Unix(1_767_225_600, 0).UTC()
	mem := NewDialMemoryWithLimits(func() time.Time { return now }, DialMemoryTTL, 3)

	mem.Record("p1", "fp", "ws://10.0.0.1:443")
	mem.Record("p2", "fp", "ws://10.0.0.2:443")
	mem.Record("p3", "fp", "ws://10.0.0.3:443")

	// Updating p1 in-place must NOT evict p2 or p3.
	mem.Record("p1", "fp", "ws://10.0.0.11:443")
	if mem.Len() != 3 {
		t.Fatalf("len after in-place update = %d, want 3", mem.Len())
	}
	// Touch p2 via Lookup so p3 becomes LRU.
	if got, ok := mem.Lookup("p2", "fp"); !ok || got != "ws://10.0.0.2:443" {
		t.Fatalf("lookup p2 = (%q, %v)", got, ok)
	}
	// Inserting p4 must evict p3 (LRU), keeping p1, p2, p4.
	mem.Record("p4", "fp", "ws://10.0.0.4:443")
	if mem.Len() != 3 {
		t.Fatalf("len after cap insert = %d, want 3", mem.Len())
	}
	if _, ok := mem.Lookup("p3", "fp"); ok {
		t.Fatal("LRU entry p3 was not evicted")
	}
	if got, ok := mem.Lookup("p1", "fp"); !ok || got != "ws://10.0.0.11:443" {
		t.Fatalf("p1 = (%q, %v), want updated candidate", got, ok)
	}
	if _, ok := mem.Lookup("p4", "fp"); !ok {
		t.Fatal("p4 missing")
	}

	// Default cap DialMemoryMaxEntries is enforced strictly.
	full := NewDialMemory(func() time.Time { return now })
	for i := range DialMemoryMaxEntries + 25 {
		full.Record(fmt.Sprintf("peer-%d", i), "fp", fmt.Sprintf("ws://10.0.0.%d:443", i%250+1))
	}
	if full.Len() != DialMemoryMaxEntries {
		t.Fatalf("full.Len() = %d, want %d", full.Len(), DialMemoryMaxEntries)
	}
}

func TestOpenPathsPrioritizesRememberedDirectAndEvictsOnFailureOrRelayWin(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, client := identities(t)
	startRelayResponder(t, ctx, rs, node)
	directURL := startDirectResponder(t, ctx, node)

	defer SetDirectHeadStart(time.Hour)()
	defer SetDialMemoryHeadStart(200 * time.Millisecond)()

	mem := NewDialMemory(nil)
	start := func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
			session.Payload{V: 1, Stream: "service", Name: "goat2"})
	}

	// Race 1: directURL is second behind a silent candidate, wins and gets remembered.
	silent := silentURL(t)
	rctx := WithNetworkFingerprint(WithDialMemory(ctx, mem), "wifi-a")
	sec, used, winner, err := OpenPathsWinner(rctx, []string{silent, directURL}, []string{rs.URL}, node.NodeID(), start)
	if err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	if used != relay.DirectLabel || winner != directURL {
		t.Fatalf("race 1: used=%q winner=%q, want direct %q", used, winner, directURL)
	}
	if got, ok := mem.Lookup(node.NodeID(), "wifi-a"); !ok || got != directURL {
		t.Fatalf("remembered = (%q, %v), want %q", got, ok, directURL)
	}

	// Race 2: remembered directURL wins inside DialMemoryHeadStart before silent is even dialed.
	var mu sync.Mutex
	var events []string
	traceCtx := relay.WithTrace(rctx, func(event, url string, _ time.Duration) {
		mu.Lock()
		events = append(events, event+" "+url)
		mu.Unlock()
	})
	sec, used, winner, err = OpenPathsWinner(traceCtx, []string{silent, directURL}, []string{rs.URL}, node.NodeID(), start)
	if err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	if used != relay.DirectLabel || winner != directURL {
		t.Fatalf("race 2: used=%q winner=%q", used, winner)
	}
	mu.Lock()
	for _, ev := range events {
		if ev == "ws "+silent {
			mu.Unlock()
			t.Fatalf("stale candidate %q was dialed while remembered %q won fast: %v", silent, directURL, events)
		}
	}
	mu.Unlock()

	// Race 3: remembered candidate now refuses (dead); it is immediately evicted and fallback directURL wins.
	dead := deadURL(t)
	mem.Record(node.NodeID(), "wifi-a", dead)
	sec, used, winner, err = OpenPathsWinner(rctx, []string{dead, directURL}, []string{rs.URL}, node.NodeID(), start)
	if err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	if used != relay.DirectLabel || winner != directURL {
		t.Fatalf("race 3: used=%q winner=%q", used, winner)
	}
	if got, ok := mem.Lookup(node.NodeID(), "wifi-a"); !ok || got != directURL {
		t.Fatalf("race 3 remembered = (%q, %v), want %q", got, ok, directURL)
	}

	// Race 4: remembered candidate hangs (silent) and relay wins -> compare-and-evict removes stale winner on wifi-a
	// while preserving wifi-b.
	mem.Record(node.NodeID(), "wifi-a", silent)
	mem.Record(node.NodeID(), "wifi-b", directURL)
	SetDirectHeadStart(20 * time.Millisecond)
	sec, used, _, err = OpenPathsWinner(rctx, []string{silent}, []string{rs.URL}, node.NodeID(), start)
	if err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	if used != rs.URL {
		t.Fatalf("race 4: used=%q, want relay %q", used, rs.URL)
	}
	if _, ok := mem.Lookup(node.NodeID(), "wifi-a"); ok {
		t.Fatal("blackholed remembered candidate on wifi-a survived relay win")
	}
	if got, ok := mem.Lookup(node.NodeID(), "wifi-b"); !ok || got != directURL {
		t.Fatalf("wifi-b entry was clobbered by wifi-a relay win: (%q, %v)", got, ok)
	}
}
