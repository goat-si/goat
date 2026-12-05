package daemon

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Part 10 anonymous gate (lane goat2_p10_anon_gate, docs/lanes/goat2_p10_anon_gate.md): with the gate on (the default
// of every shipped start path), a signed-out node nobody is meant to reach makes no relay uplink attempt at start,
// after a logout, after an unbind or after a restart; a signed-in node keeps its relay; and a member the 2026-12-04
// rule keeps on the relay (reach.go) is not knocked off it by a logout.

// countingRelay serves rs's relay on a second address and counts the uplink dials (/v1/node/<id>) it receives.
func countingRelay(t *testing.T, rs *relaytest.Server) (url string, uplinkDials *atomic.Int64) {
	t.Helper()
	var n atomic.Int64
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/v1/node/") {
			n.Add(1)
		}
		rs.Handler().ServeHTTP(w, r)
	}))
	t.Cleanup(srv.Close)
	return srv.URL, &n
}

// gatedOn starts a gated daemon on st (as the host's Pen supervisor does), rechecking every reachEvery.
func gatedOn(t *testing.T, ctx context.Context, st *state.Store, reachEvery time.Duration) *node {
	t.Helper()
	return startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: reachEvery})
}

// restartGated stops n and starts a gated daemon again on the same state directory.
func restartGated(t *testing.T, ctx context.Context, n *node) *node {
	t.Helper()
	n.d.Stop()
	<-n.done
	n.done <- nil // the first node's cleanup waits on done again
	return gatedOn(t, ctx, n.st, 20*time.Millisecond)
}

// restartGatedUplinked restarts n like restartGated and waits, bounded by ctx, until the restarted daemon's own relay
// uplink authenticated. WaitOnline right after a restart can still see the stopped daemon's uplink, which the relay
// holds until it notices the socket closed, and a dial then races the new uplink (closed 4404).
func restartGatedUplinked(t *testing.T, ctx context.Context, rs *relaytest.Server, n *node) *node {
	t.Helper()
	n.d.Stop()
	<-n.done
	n.done <- nil // the first node's cleanup waits on done again
	// Once the relay ended every socket of the stopped daemon, none of them can authenticate any more: whatever
	// uplink event is left is from before the restart. A socket the relay accepted but has not started yet cannot
	// authenticate either: the relay sends its challenge only after OnSocketStart (relayserver acceptUplink), the
	// uplink answers only after reading it (relay.Uplink runOnce), and the stopped daemon's uplink goroutines have
	// all ended (Run waits for them before done).
	if err := rs.WaitUplinkSocketsDone(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("the relay never ended the stopped daemon's uplink sockets: %v", err)
	}
	rs.DrainUplinks(n.d.NodeID())
	r := gatedOn(t, ctx, n.st, 20*time.Millisecond)
	if err := rs.NextUplink(ctx, r.d.NodeID()); err != nil {
		t.Fatalf("the restarted daemon's uplink never authenticated: %v", err)
	}
	return r
}

// noNewDials waits for five more reach rechecks on n and fails when the relay saw another uplink dial meanwhile.
func noNewDials(t *testing.T, n *node, dials *atomic.Int64, when string) {
	t.Helper()
	before := dials.Load()
	waitRechecks(t, n, 5)
	if got := dials.Load(); got != before {
		t.Fatalf("%s: %d relay uplink attempt(s), want none", when, got-before)
	}
}

func halted(n *node) string {
	n.d.upMu.Lock()
	defer n.d.upMu.Unlock()
	return n.d.halted
}

// Review r1 P2: a sign-out no daemon answered (goat2-pen logout, RequestSignOut) runs at the next start as a full
// AccountLogout: the push devices of the account it removes are revoked, and no uplink dials before it.
func TestAPendingSignOutRevokesThePushDevicesAndDialsNoUplinkAtTheNextStart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	url, dials := countingRelay(t, rs)
	st := shortDir(t)
	id := identity(t, st, url, "solo")
	if _, err := mesh.Found(st, id, "solo", 1); err != nil {
		t.Fatal(err)
	}
	if err := st.WriteJSON(accountStateFile, LocalAccountState{AccountID: testSub, PushDeviceIDs: []string{"dev-1"}}, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := RequestSignOut(st); err != nil {
		t.Fatal(err)
	}
	revoked := make(chan []string, 1)
	n := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: 20 * time.Millisecond,
		OnPushRevoke: func(_ context.Context, accountID string, devices []string) error {
			if accountID != testSub {
				t.Errorf("revoked under %q", accountID)
			}
			revoked <- devices
			return nil
		}})
	select {
	case devices := <-revoked:
		if len(devices) != 1 || devices[0] != "dev-1" {
			t.Fatalf("revoked %v", devices)
		}
	default:
		t.Fatal("the start-time sign-out did not revoke the push devices before the daemon was ready")
	}
	if n.d.signedIn() || halted(n) != "signed-out" {
		t.Fatalf("after the pending sign-out: signed in %v, halted %q", n.d.signedIn(), halted(n))
	}
	for _, name := range []string{accountStateFile, signOutRequestFile} {
		if _, err := os.Stat(st.Path(name)); !errors.Is(err, os.ErrNotExist) {
			t.Fatalf("%s left: %v", name, err)
		}
	}
	noNewDials(t, n, dials, "after the start-time sign-out")
	if dials.Load() != 0 {
		t.Fatalf("%d uplink dial(s) before the sign-out", dials.Load())
	}
}

// A sign-in after a goat2-pen logout that is still pending ends the request, so a later restart keeps the sign-in.
func TestASignInEndsAPendingSignOutSoARestartKeepsIt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "solo")
	if _, err := mesh.Found(st, id, "solo", 1); err != nil {
		t.Fatal(err)
	}
	n := gatedOn(t, ctx, st, 20*time.Millisecond)
	if err := RequestSignOut(st); err != nil { // a logout that wrote it as this daemon passed its check
		t.Fatal(err)
	}
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub})
	if _, err := os.Stat(st.Path(signOutRequestFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("the sign-in left the request: %v", err)
	}
	n = restartGatedUplinked(t, ctx, rs, n)
	if !n.d.signedIn() {
		t.Fatal("a restart signed out a node that signed in after the logout")
	}
}

func TestASoloAnonymousNodeMakesNoRelayUplinkAttemptAtStartAfterLogoutUnbindOrRestart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	url, dials := countingRelay(t, rs)
	st := shortDir(t)
	id := identity(t, st, url, "solo")
	if _, err := mesh.Found(st, id, "solo", 1); err != nil {
		t.Fatal(err)
	}
	n := gatedOn(t, ctx, st, 20*time.Millisecond)

	// Start.
	noNewDials(t, n, dials, "at start")
	if dials.Load() != 0 || halted(n) != "anonymous" {
		t.Fatalf("at start: %d dials, halted %q", dials.Load(), halted(n))
	}

	// A sign-in opens the relay (an account node keeps relay), and a logout closes it with no attempt after.
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub})
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	var out AccountLogoutResult
	if err := Call(st, Request{Op: "account.logout"}, &out); err != nil {
		t.Fatal(err)
	}
	eventually(t, 10*time.Second, "the uplink stayed online after the logout", func() bool { return !rs.Online(n.d.NodeID()) })
	noNewDials(t, n, dials, "after logout")

	// A bind (this node's own sign-in) opens the relay, and an unbind closes it with no attempt after.
	f := loginFake(t)
	bindTo(t, n, f, f.Key())
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	var r map[string]any
	if err := Call(st, Request{Op: "account-unbind"}, &r); err != nil {
		t.Fatal(err)
	}
	eventually(t, 10*time.Second, "the uplink stayed online after the unbind", func() bool { return !rs.Online(n.d.NodeID()) })
	noNewDials(t, n, dials, "after unbind")

	// Restart.
	n = restartGated(t, ctx, n)
	noNewDials(t, n, dials, "after restart")
	if halted(n) != "anonymous" {
		t.Fatalf("after restart: halted %q", halted(n))
	}
	if n.d.view().Account != nil || len(n.d.view().Members) != 1 {
		t.Fatal("the restart changed the mesh")
	}
}

func TestASignedInNodeKeepsItsRelayAcrossARestartWithTheGateOn(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "acct")
	if _, err := mesh.Found(st, id, "acct", 1); err != nil {
		t.Fatal(err)
	}
	n := gatedOn(t, ctx, st, 20*time.Millisecond)
	f := loginFake(t)
	bindTo(t, n, f, f.Key())
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	n = restartGatedUplinked(t, ctx, rs, n)
	waitRechecks(t, n, 3)
	if !rs.Online(n.d.NodeID()) || halted(n) != "" {
		t.Fatalf("a signed-in node lost its relay after a restart: halted %q", halted(n))
	}
}

// The owner's fleet case (2026-12-04 rule kept by the coordinator's 2026-12-05 decision): an unbound mesh with
// several members keeps its relay, and a logout on one member must not knock that member off it until a recheck.
func TestALogoutKeepsTheRelayUplinksOfAMemberThatIsMeantToBeReached(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	tok := a.invite(t, time.Minute)
	url, dials := countingRelay(t, rs)
	st := shortDir(t)
	id := identity(t, st, url, "b")
	s, err := Join(ctx, st, id, tok, "b")
	if err != nil {
		t.Fatal(err)
	}
	if err := s.Save(); err != nil {
		t.Fatal(err)
	}
	b := gatedOn(t, ctx, st, 20*time.Millisecond)
	if err := rs.WaitOnline(ctx, b.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	meshID, members := b.d.view().MeshID, len(b.d.view().Members)
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub})
	waitRechecks(t, b, 2)
	before := dials.Load()
	var out AccountLogoutResult
	if err := Call(st, Request{Op: "account.logout"}, &out); err != nil {
		t.Fatal(err)
	}
	// Without the fix the logout closes the uplink and the next recheck dials it again.
	waitRechecks(t, b, 5)
	if got := dials.Load() - before; got != 0 || halted(b) != "" {
		t.Fatalf("the logout bounced the uplink of a member meant to be reached: %d new dial(s), halted %q", got, halted(b))
	}
	if err := rs.WaitOnline(ctx, b.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	if err := dialMember(ctx, rs, a, b); err != nil {
		t.Fatalf("a could not reach b after b's logout: %v", err)
	}
	if b.d.signedIn() {
		t.Fatal("the logout kept the account")
	}
	if v := b.d.view(); v.MeshID != meshID || len(v.Members) != members {
		t.Fatal("the logout changed the member's mesh")
	}
}

// Anonymous -> account: a bind on one member reaches the others over the mesh, nobody pairs again, and a gated member
// keeps its identity, mesh, members and relay through the bind and a restart.
func TestABindOnOneMemberReachesAGatedMemberWithoutPairingAgain(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	if err := rs.WaitOnline(ctx, b.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	eventually(t, 10*time.Second, "b never announced its version to a", func() bool {
		a.d.mu.Lock()
		defer a.d.mu.Unlock()
		return a.d.versions[noiseText(b.id)] != ""
	})
	nodeID, meshID := b.d.NodeID(), b.d.view().MeshID
	f := loginFake(t)
	bindTo(t, a, f, f.Key())
	eventually(t, 10*time.Second, "the binding never reached b", func() bool { return b.d.view().Account != nil })
	b = restartGatedUplinked(t, ctx, rs, b)
	if b.d.NodeID() != nodeID || b.d.view().MeshID != meshID || len(b.d.view().Members) != 2 || b.d.view().Account == nil {
		t.Fatal("the bind or the restart changed b's identity, mesh, members or binding")
	}
	if err := dialMember(ctx, rs, a, b); err != nil {
		t.Fatalf("a could not reach b after the bind: %v", err)
	}
	if _, err := os.Stat(b.st.Path("identity.json")); err != nil {
		t.Fatal(err)
	}
}

// Review r2 P1: a goat2-pen logout whose control calls did not reach a running daemon (a dial failure does not prove
// none runs) leaves the request; the running daemon finds it, signs out and leaves the relay, without a restart.
func TestARunningDaemonTheLogoutCouldNotReachSignsOutThroughTheRequest(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "solo")
	if _, err := mesh.Found(st, id, "solo", 1); err != nil {
		t.Fatal(err)
	}
	n := gatedOn(t, ctx, st, 20*time.Millisecond)
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub})
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	if err := RequestSignOut(st); err != nil {
		t.Fatal(err)
	}
	eventually(t, 10*time.Second, "the running daemon never took the request", func() bool { return !SignOutPending(st) })
	if n.d.signedIn() || halted(n) != "signed-out" {
		t.Fatalf("after the request: signed in %v, halted %q", n.d.signedIn(), halted(n))
	}
	eventually(t, 10*time.Second, "the signed-out solo node stayed on the relay", func() bool { return !rs.Online(n.d.NodeID()) })
}

// Delta check P1: the loop saw a pending request, then a sign-in ended it before the loop's sign-out ran. The sign-out
// must not clear the newer sign-in.
func TestASignInThatLandsWhileTheLoopIsAboutToHonourARequestSurvivesIt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "solo")
	if _, err := mesh.Found(st, id, "solo", 1); err != nil {
		t.Fatal(err)
	}
	n := gatedOn(t, ctx, st, 20*time.Millisecond)
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct-old"})
	paused, release := make(chan struct{}), make(chan struct{})
	var once, released sync.Once
	releaseHook := func() { released.Do(func() { close(release) }) }
	t.Cleanup(releaseHook) // runs before the daemon's own cleanup (LIFO), so a failed test never wedges its stop
	hook := func() { once.Do(func() { close(paused); <-release }) }
	n.d.testHooks.signOutRequest.Store(&hook)
	if err := RequestSignOut(st); err != nil {
		t.Fatal(err)
	}
	select {
	case <-paused:
	case <-time.After(10 * time.Second):
		t.Fatal("the loop never took the request")
	}
	checks := n.d.signOutChecks.Load()
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct-new"}) // the sign-in, while the loop is paused
	releaseHook()
	eventually(t, 10*time.Second, "the paused check never finished", func() bool { return n.d.signOutChecks.Load() > checks })
	n.d.mu.Lock()
	acct := n.d.localAcct
	n.d.mu.Unlock()
	if acct == nil || acct.AccountID != "acct-new" {
		t.Fatalf("the loop's sign-out cleared the newer sign-in (account %+v)", acct)
	}
	if SignOutPending(st) {
		t.Fatal("the request outlived the sign-in")
	}
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
}

// Delta check 2 P2: a sign-out whose account-file removal fails still revokes the push devices it cleared from memory and
// tears the relay down, then reports the error and keeps the request for a retry.
func TestASignOutThatCannotRemoveTheAccountFileStillRevokesAndTearsDown(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "solo")
	if _, err := mesh.Found(st, id, "solo", 1); err != nil {
		t.Fatal(err)
	}
	revoked := make(chan []string, 1)
	n := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: 20 * time.Millisecond,
		OnPushRevoke: func(_ context.Context, _ string, devices []string) error { revoked <- devices; return nil }})
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, PushDeviceIDs: []string{"dev-1"}})
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	// account_state.json becomes a non-empty folder: removing it fails.
	p := st.Path(accountStateFile)
	if err := os.Remove(p); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(p, "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := RequestSignOut(st); err != nil {
		t.Fatal(err)
	}
	var out AccountLogoutResult
	if err := Call(st, Request{Op: "account.logout"}, &out); err == nil {
		t.Fatal("the logout reported success although account_state.json stayed")
	}
	select {
	case devices := <-revoked:
		if len(devices) != 1 || devices[0] != "dev-1" {
			t.Fatalf("revoked %v", devices)
		}
	default:
		t.Fatal("the failed sign-out never revoked the push devices it cleared")
	}
	if n.d.signedIn() || halted(n) != "signed-out" {
		t.Fatalf("after the failed sign-out: signed in %v, halted %q", n.d.signedIn(), halted(n))
	}
	if !SignOutPending(st) {
		t.Fatal("the failed sign-out ended the request")
	}
	os.RemoveAll(p) // let the loop's retry succeed so the daemon stops cleanly
}
