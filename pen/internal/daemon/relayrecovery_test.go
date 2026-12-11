package daemon

import (
	"context"
	"net/http"
	"net/http/httptest"
	"slices"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// Relay recovery (relayrecovery.go) against local relays only: Options.FallbackRelays stands in for the build's relay
// list, so no test here dials a public relay.

const testFallbackAfter = 150 * time.Millisecond

// recoveryOpts gives a node list as its build's relays and a short fallback threshold.
func recoveryOpts(after time.Duration, list ...string) func(*Options) {
	return func(o *Options) {
		o.FallbackRelays = func() []string { return slices.Clone(list) }
		o.RelayFallbackAfter = after
	}
}

// knockRelay is a relay URL that only counts requests: a test that must never reach it asserts zero.
func knockRelay(t *testing.T) (*httptest.Server, *atomic.Int64) {
	t.Helper()
	var hits atomic.Int64
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		http.Error(w, "not a relay", http.StatusServiceUnavailable)
	}))
	t.Cleanup(s.Close)
	return s, &hits
}

// recoveryMesh founds a mesh on r1 for a, joins b over it and moves b to r2 only (the mesh migrated while a slept).
// aList and bList are a's and b's build's relays.
func recoveryMesh(t *testing.T, ctx context.Context, r1, r2 *relaytest.Server, aList, bList []string) (a, b *node) {
	t.Helper()
	ast := shortDir(t)
	aid := identity(t, ast, r1.URL, "a")
	if _, err := mesh.Found(ast, aid, "a", 1); err != nil {
		t.Fatal(err)
	}
	a = startWith(t, ctx, r1, ast, recoveryOpts(testFallbackAfter, aList...))
	tok := a.invite(t, time.Minute)
	bst := shortDir(t)
	bid := identity(t, bst, tok.Relays[0], "b")
	s, err := Join(ctx, bst, bid, tok, "b")
	if err != nil {
		t.Fatal(err)
	}
	if err := s.Save(); err != nil {
		t.Fatal(err)
	}
	b = startWith(t, ctx, r1, bst, recoveryOpts(testFallbackAfter, bList...))
	if err := Call(b.st, Request{Op: "relays", Relays: []string{r2.URL}}, new(any)); err != nil {
		t.Fatal(err)
	}
	if err := r2.WaitOnline(ctx, b.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	return a, b
}

func pushOutcome(t *testing.T, n *node, name string) string {
	t.Helper()
	var r struct{ Results []PushResult }
	if err := Call(n.st, Request{Op: "push"}, &r); err != nil {
		t.Fatal(err)
	}
	for _, p := range r.Results {
		if p.Name == name {
			return p.Result
		}
	}
	t.Fatalf("push results %+v name no %s", r.Results, name)
	return ""
}

func statusRelays(t *testing.T, n *node) []RelayState {
	t.Helper()
	var s Status
	if err := Call(n.st, Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	return s.Relays
}

// waitRelay waits until n's status shows url from source with uplink up.
func waitRelay(t *testing.T, ctx context.Context, n *node, url, source string) {
	t.Helper()
	for {
		for _, r := range statusRelays(t, n) {
			if r.URL == url && r.Source == source && r.Uplink == "up" {
				return
			}
		}
		select {
		case <-ctx.Done():
			t.Fatalf("no %s relay %s up; relays %+v", source, url, statusRelays(t, n))
		case <-time.After(20 * time.Millisecond):
		}
	}
}

// waitRecoveryTicks waits until n's recovery loop checked k more times, past its fallback threshold.
func waitRecoveryTicks(t *testing.T, ctx context.Context, n *node, k int64) {
	t.Helper()
	want := n.d.recoveryTicks.Load() + k
	for n.d.recoveryTicks.Load() < want {
		select {
		case <-ctx.Done():
			t.Fatalf("recovery loop checked %d times, want %d", n.d.recoveryTicks.Load(), want)
		case <-time.After(10 * time.Millisecond):
		}
	}
}

// waitOffline waits until rs no longer holds an uplink for n: a cancelled uplink stays registered until its socket
// ends.
func waitOffline(t *testing.T, ctx context.Context, rs *relaytest.Server, n *node) {
	t.Helper()
	for rs.Online(n.d.NodeID()) {
		select {
		case <-ctx.Done():
			t.Fatalf("%s still holds an uplink for %s", rs.URL, n.d.NodeID())
		case <-time.After(10 * time.Millisecond):
		}
	}
}

func learnedOnFile(t *testing.T, n *node) []string {
	t.Helper()
	var f learnedRelaysFile
	if _, err := n.st.ReadJSON(learnedRelaysName, &f); err != nil {
		t.Fatal(err)
	}
	return f.Relays
}

func TestADormantNodeWhoseRelaysAreGoneFallsBackToTheBuildsRelaysAndRejoinsTheMesh(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	r1, r2 := relaytest.New(), relaytest.New()
	t.Cleanup(r2.Close)
	both := []string{r1.URL, r2.URL}
	a, b := recoveryMesh(t, ctx, r1, r2, both, both)
	// The relay a still has configured is retired while a sleeps.
	r1.Close()
	if err := r2.WaitOnline(ctx, a.d.NodeID()); err != nil {
		t.Fatalf("a never opened an uplink on the build's other relay: %v", err)
	}
	// b answered a there, so a keeps the relay.
	waitRelay(t, ctx, a, r2.URL, relaySourceLearned)
	if got := learnedOnFile(t, a); !slices.Equal(got, []string{r2.URL}) {
		t.Fatalf("learned relays on file %v, want [%s]", got, r2.URL)
	}
	if got := pushOutcome(t, b, "a"); got != "taken" {
		t.Fatalf("b's push to a: %q, want taken", got)
	}
	if got := statusRelays(t, a)[0]; got.URL != r1.URL || got.Source != "" {
		t.Fatalf("a's configured relay is %+v; it must stay first and configured", got)
	}
	var cfg = a.d.relays()
	if !slices.Equal(cfg, []string{r1.URL}) {
		t.Fatalf("a's configured relays became %v", cfg)
	}
}

func TestANodeLearnsTheRelayAMemberAnsweredOnAndKeepsItWhenItsOwnRelayDies(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	r1, r2 := relaytest.New(), relaytest.New()
	t.Cleanup(r1.Close)
	t.Cleanup(r2.Close)
	// b runs a build whose list no longer names r1. With both relays on its list, b's own push to a (as its r2 uplink
	// comes up) would find a on r1 and learn it, and a's push would then reach b over r1 and learn nothing: b's list
	// keeps b off r1, so a can find b only on r2.
	a, b := recoveryMesh(t, ctx, r1, r2, []string{r1.URL, r2.URL}, []string{r2.URL})
	waitOffline(t, ctx, r1, b)
	// r1 still answers, but b is no longer on it: a's push finds b on the build's other relay.
	if got := pushOutcome(t, a, "b"); got != "taken" {
		t.Fatalf("a's push to b: %q, want taken", got)
	}
	waitRelay(t, ctx, a, r2.URL, relaySourceLearned)
	// The uplink shows up once it answered the relay's challenge; r2 holds it a moment later.
	if err := r2.WaitOnline(ctx, a.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	r1.Close()
	if got := pushOutcome(t, b, "a"); got != "taken" {
		t.Fatalf("b's push to a after r1 died: %q, want taken", got)
	}
	// A restart keeps the learned relay: it is dialed at once, long before any fallback could start.
	a.d.Stop()
	err := <-a.done
	a.done <- err
	// Until r2 dropped the stopped daemon's uplink, startWith's wait would take that one for the restarted daemon's.
	waitOffline(t, ctx, r2, a)
	a2 := startWith(t, ctx, r2, a.st, recoveryOpts(time.Hour, r1.URL, r2.URL))
	waitRelay(t, ctx, a2, r2.URL, relaySourceLearned)
	if got := pushOutcome(t, b, "a"); got != "taken" {
		t.Fatalf("b's push to the restarted a: %q, want taken", got)
	}
}

func TestARelayOffTheBuildsListIsNeverLearnedNorDialed(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	r1, r2 := relaytest.New(), relaytest.New()
	t.Cleanup(r1.Close)
	t.Cleanup(r2.Close)
	rogue, rogueHits := knockRelay(t)
	st := shortDir(t)
	id := identity(t, st, r1.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	// A tampered or stale file names a rogue relay beside a listed one.
	if err := st.WriteJSON(learnedRelaysName, learnedRelaysFile{Relays: []string{rogue.URL, r2.URL}, Configured: []string{r1.URL}}, 0o600); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, r1, st, recoveryOpts(time.Hour, r1.URL, r2.URL))
	waitRelay(t, ctx, a, r2.URL, relaySourceLearned)
	a.d.noteMemberRelay(rogue.URL)
	a.d.noteMemberRelay(rogue.URL + "/")
	for _, r := range statusRelays(t, a) {
		if r.URL != r1.URL && r.URL != r2.URL {
			t.Fatalf("a runs an uplink on %s, off its build's list", r.URL)
		}
	}
	if n := rogueHits.Load(); n != 0 {
		t.Fatalf("the rogue relay got %d requests", n)
	}
}

func TestHealthyConfiguredRelaysNeverStartFallbackUplinks(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	r1 := relaytest.New()
	t.Cleanup(r1.Close)
	spare, spareHits := knockRelay(t)
	a := founder(t, ctx, r1, "a", nil)
	a.d.Stop()
	err := <-a.done
	a.done <- err
	a = startWith(t, ctx, r1, a.st, recoveryOpts(testFallbackAfter, r1.URL, spare.URL))
	b := joiner(t, ctx, r1, a.invite(t, time.Minute), "b")
	_ = b
	if got := pushOutcome(t, a, "b"); got != "taken" {
		t.Fatalf("a's push to b: %q, want taken", got)
	}
	waitRecoveryTicks(t, ctx, a, 8)
	if got := statusRelays(t, a); len(got) != 1 || got[0].URL != r1.URL {
		t.Fatalf("a's relays %+v, want only its configured one", got)
	}
	if n := spareHits.Load(); n != 0 {
		t.Fatalf("the spare relay got %d requests while the configured one was up", n)
	}
}

func TestAPrivateRelayNodeNeverFallsBackToTheBuildsRelays(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	private := relaytest.New()
	listed, listedHits := knockRelay(t)
	st := shortDir(t)
	id := identity(t, st, private.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, private, st, recoveryOpts(testFallbackAfter, listed.URL))
	private.Close()
	waitRecoveryTicks(t, ctx, a, 8)
	if got := statusRelays(t, a); len(got) != 1 || got[0].URL != private.URL {
		t.Fatalf("a's relays %+v, want only its private relay", got)
	}
	if n := listedHits.Load(); n != 0 {
		t.Fatalf("a dialed the build's relay %d times though it runs on a private one", n)
	}
}

func TestRelaysLearnedUnderAnotherConfiguredListAreForgottenAtStart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	r1, r2 := relaytest.New(), relaytest.New()
	t.Cleanup(r1.Close)
	t.Cleanup(r2.Close)
	st := shortDir(t)
	id := identity(t, st, r1.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	// Learned before goat2-pen relay add/rm changed config.json while the daemon was down.
	if err := st.WriteJSON(learnedRelaysName, learnedRelaysFile{Relays: []string{r2.URL}, Configured: []string{r2.URL}}, 0o600); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, r1, st, recoveryOpts(time.Hour, r1.URL, r2.URL))
	// The uplinks start before the control socket answers, so the first status already shows every slot.
	if got := statusRelays(t, a); len(got) != 1 || got[0].URL != r1.URL {
		t.Fatalf("a's relays %+v, want only its configured one", got)
	}
}
