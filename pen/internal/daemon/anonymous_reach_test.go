package daemon

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Signed-out nodes and relay uplinks (Options.ZeroRelayAnonymous; P0 2026-12-04, coordinator rule from DECISIONS.md
// "the device mesh keeps working when any one machine or relay is down"): a node nobody is meant to reach holds no
// uplink before sign-in, but a member of a mesh with another member, or a node holding a live join invite, keeps them.

// gatedJoiner joins tok's mesh as name and runs the node as the host's Pen supervisor does (up --foreground --service
// --zero-relay-anonymous): signed out, with the gate on.
func gatedJoiner(t *testing.T, ctx context.Context, rs *relaytest.Server, tok mesh.Token, name string) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, tok.Relays[0], name)
	s, err := Join(ctx, st, id, tok, name)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.Save(); err != nil {
		t.Fatal(err)
	}
	return startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: 50 * time.Millisecond})
}

// gatedFounder founds a mesh alone and runs signed out with the gate on.
func gatedFounder(t *testing.T, ctx context.Context, rs *relaytest.Server, name string) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, name)
	if _, err := mesh.Found(st, id, name, 1); err != nil {
		t.Fatal(err)
	}
	return startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: 50 * time.Millisecond})
}

// dialMember runs a member's mesh handshake from from to to over rs and reports whether message 2 came back.
func dialMember(ctx context.Context, rs *relaytest.Server, from, to *node) error {
	conn, err := relay.Dial(ctx, rs.URL, to.d.NodeID())
	if err != nil {
		return err
	}
	p, err := session.InitiateHandshake(ctx, conn, session.KindSession, to.d.NodeID(), to.id.NoisePub, from.id, nil, session.Payload{V: 1, Stream: "mesh"})
	if err != nil {
		return err
	}
	p.Abort(wire.CodeNormal)
	return nil
}

// eventually polls cond, bounded.
func eventually(t *testing.T, limit time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(limit)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("after %v: %s", limit, what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

// waitRechecks waits, bounded, until the reach loops have rechecked n more times than now (a milestone in place of a
// sleep before a check that something did not change).
func waitRechecks(t *testing.T, x *node, n int64) {
	t.Helper()
	target := x.d.reachChecks.Load() + n
	eventually(t, 10*time.Second, "the reach loop stopped rechecking", func() bool { return x.d.reachChecks.Load() >= target })
}

// The coordinator's case: machines started by the host's Pen supervisor on an anonymous mesh. B joined the owner's
// mesh by invite and runs signed out with the gate on; it must hold its relay uplink, so A reaches it over the relay.
func TestAMachineJoinedByInviteKeepsItsRelayUplinkWhileSignedOut(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B (signed out, joined by invite) never brought its relay uplink up", func() bool { return rs.Online(b.d.NodeID()) })
	if err := dialMember(ctx, rs, a, b); err != nil {
		t.Fatalf("A could not reach B over the relay: %v", err)
	}
}

// A signed-out founder alone in its mesh holds no uplink until it makes a join invite, which must be answerable over
// the relay; when the invite expires unused it goes back to none, and once a second member is in, it keeps them.
func TestASignedOutFounderIsOnTheRelayWhileItsJoinInviteLivesAndOnceItHasAMember(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := gatedFounder(t, ctx, rs, "a")
	if got := a.d.uplinkState(); got != "anonymous" || rs.Online(a.d.NodeID()) {
		t.Fatalf("a solo signed-out founder: uplink %q online %v, want anonymous and offline", got, rs.Online(a.d.NodeID()))
	}
	a.invite(t, 300*time.Millisecond)
	eventually(t, 10*time.Second, "the founder's uplink never came up for its live join invite", func() bool { return rs.Online(a.d.NodeID()) })
	eventually(t, 10*time.Second, "the founder kept its uplink after its only invite expired", func() bool {
		return a.d.uplinkState() == "anonymous" && !rs.Online(a.d.NodeID())
	})
	tok := a.invite(t, time.Minute)
	eventually(t, 10*time.Second, "the founder's uplink never came up for its second invite", func() bool { return rs.Online(a.d.NodeID()) })
	b := gatedJoiner(t, ctx, rs, tok, "b")
	eventually(t, 10*time.Second, "B never came online", func() bool { return rs.Online(b.d.NodeID()) })
	// The invite is used; the founder now stays on the relay because it has a member.
	waitRechecks(t, a, 3)
	if !rs.Online(a.d.NodeID()) || a.d.uplinkState() == "anonymous" {
		t.Fatalf("the founder with a member dropped its uplink (state %q)", a.d.uplinkState())
	}
	if err := dialMember(ctx, rs, b, a); err != nil {
		t.Fatalf("B could not reach the founder over the relay: %v", err)
	}
}

// A signed-out host a person paired a phone with, or that shows a pairing QR, is meant to be reached off the LAN
// (coordinator decision 2026-12-04, option 1): it keeps relay uplinks while its goat2 registration lists a phone or
// holds a live pairing invite, and goes back to none when neither holds.
func TestASignedOutHostWithAPairedPhoneOrAPairingCodeKeepsItsRelayUplinks(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := gatedFounder(t, ctx, rs, "a")
	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)
	waitRechecks(t, a, 3) // a registration alone reaches nobody
	if rs.Online(a.d.NodeID()) {
		t.Fatal("a signed-out host with a registration but no phone and no pairing code came online")
	}
	k := phone(t)
	h.setList(t, 1, k)
	eventually(t, 10*time.Second, "the host never came online for its listed phone", func() bool { return rs.Online(a.d.NodeID()) })
	if _, err := dialAs(ctx, rs, k, a, goatService()); err != nil {
		t.Fatalf("the paired phone could not reach the host over the relay: %v", err)
	}
	h.setList(t, 2)
	eventually(t, 10*time.Second, "the host stayed online after its last phone left the list", func() bool {
		return !rs.Online(a.d.NodeID()) && a.d.uplinkState() == "anonymous"
	})
	expires := time.Now().Add(500 * time.Millisecond).UnixMilli()
	if m := h.op(t, inviteOp("QQQQQQQQQQQQQQQQ", ident.B64.EncodeToString(newKey(t)), expires)); m["t"] != "invite" {
		t.Fatalf("service.invite answered %v", m)
	}
	eventually(t, 10*time.Second, "the host never came online for its pairing code", func() bool { return rs.Online(a.d.NodeID()) })
	eventually(t, 10*time.Second, "the host stayed online after its pairing code expired", func() bool {
		return !rs.Online(a.d.NodeID()) && a.d.uplinkState() == "anonymous"
	})
}

// A revoked node is out of its mesh even though two members remain: it is not meant to be reached, whatever its view
// still lists, so it opens no uplink (review P1).
func TestARevokedSignedOutNodeWithTwoRemainingMembersHoldsNoUplink(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	c := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "c")
	eventually(t, 10*time.Second, "C never came online as a member", func() bool { return rs.Online(c.d.NodeID()) })
	var res map[string]any
	if err := Call(a.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(c.id.SignPub)}, &res); err != nil {
		t.Fatal(err)
	}
	if _, err := c.d.mesh().Merge(a.d.mesh().Records()); err != nil { // C learns its revoke
		t.Fatal(err)
	}
	c.d.viewChanged()
	if v := c.d.view(); len(v.Members) < 2 {
		t.Fatalf("C's view lists %d members, want the two remaining", len(v.Members))
	}
	eventually(t, 10*time.Second, "a revoked node kept its relay uplink", func() bool { return !rs.Online(c.d.NodeID()) })
	waitRechecks(t, c, 3)
	if rs.Online(c.d.NodeID()) {
		t.Fatal("a revoked node reopened its relay uplink")
	}
}

// Account deletion disconnects a signed-out node's uplinks on purpose (DeleteAccountCascade); the reach loop must not
// reopen them, even for a member of a mesh with another member, until a sign-in (review P1).
func TestAccountDeletionKeepsAMemberOffTheRelayAcrossRechecks(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_delete_01"})
	var del DeleteAccountResult
	if err := Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del); err != nil || !del.Completed {
		t.Fatalf("account.delete: %+v %v", del, err)
	}
	eventually(t, 10*time.Second, "B stayed on the relay after its account was deleted", func() bool {
		return b.d.uplinkState() == "account-deleted" && !rs.Online(b.d.NodeID())
	})
	waitRechecks(t, b, 3)
	if got := b.d.uplinkState(); got != "account-deleted" || rs.Online(b.d.NodeID()) {
		t.Fatalf("after rechecks B's uplink is %q (online %v), want account-deleted and offline", got, rs.Online(b.d.NodeID()))
	}
	// While a deletion runs, a recheck never starts uplinks either.
	b.d.accountDeleting.Store(true)
	b.d.pokeReach()
	waitRechecks(t, b, 2)
	b.d.accountDeleting.Store(false)
	if rs.Online(b.d.NodeID()) {
		t.Fatal("a recheck during a deletion reopened the relay uplink")
	}
}

// The deletion hold does not ride on the halt label: after a deletion, a logout (which relabels the halt
// "signed-out"), a stale stop, rechecks and a daemon restart all keep a signed-out member off the relay; only a sign-in
// lifts it (review round 2 P1).
func TestAccountDeletionHoldSurvivesLogoutStaleStopsAndRestartUntilASignIn(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_hold_01"})
	var del DeleteAccountResult
	if err := Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del); err != nil || !del.Completed {
		t.Fatalf("account.delete: %+v %v", del, err)
	}
	eventually(t, 10*time.Second, "B stayed on the relay after its account was deleted", func() bool { return !rs.Online(b.d.NodeID()) })
	offline := func(why string) {
		t.Helper()
		waitRechecks(t, b, 3)
		if rs.Online(b.d.NodeID()) {
			t.Fatalf("%s reopened the relay uplink after an account deletion", why)
		}
	}
	var out AccountLogoutResult
	if err := Call(b.st, Request{Op: "account.logout"}, &out); err != nil {
		t.Fatal(err)
	}
	offline("a logout after the deletion")
	b.d.relaysMu.Lock()
	b.d.stopUplinks("signed-out") // what a stale reconcile's stop leaves behind
	b.d.publishRelaysLocked()
	b.d.relaysMu.Unlock()
	b.d.pokeReach()
	offline("a stale stop after the deletion")
	// A real restart: the old daemon stops, a new one runs on the same state, gated, and rechecks.
	b.d.Stop()
	stopped := <-b.done
	b.done <- stopped // for the first daemon's cleanup
	b = startDaemonNoWait(t, ctx, Options{Store: b.st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: 50 * time.Millisecond})
	offline("a restart after the deletion")
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_hold_02"})
	eventually(t, 10*time.Second, "a sign-in after the deletion did not bring the uplink back", func() bool { return rs.Online(b.d.NodeID()) })
	if err := Call(b.st, Request{Op: "account.logout"}, &out); err != nil {
		t.Fatal(err)
	}
	waitRechecks(t, b, 3)
	if !rs.Online(b.d.NodeID()) {
		t.Fatal("after a sign-in lifted the hold, a signed-out member of a two-member mesh lost its relay uplink")
	}
}

// A sign-in's reconcile that saw an earlier deletion's hold and the account, then paused while a whole new deletion ran,
// must not remove the hold that deletion set: the node is signed out again and only a new sign-in lifts it (delta
// review P1).
func TestAStaleHoldLiftCannotRemoveTheHoldOfADeletionThatRanBehindIt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	b.d.setDeletionHold(true) // an earlier deletion's hold, which the sign-in below is about to lift
	deleted := make(chan DeleteAccountResult, 1)
	var once atomic.Bool
	hook := func() {
		if !once.CompareAndSwap(false, true) {
			return
		}
		var del DeleteAccountResult
		if err := Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del); err != nil {
			del.Error = err.Error()
		}
		deleted <- del
	}
	b.d.testHooks.holdLift.Store(&hook)
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_lift_01"})
	var del DeleteAccountResult
	select {
	case del = <-deleted:
	case <-time.After(20 * time.Second):
		t.Fatal("the sign-in never reached the hold lift")
	}
	if !del.Completed {
		t.Fatalf("account.delete inside the paused lift: %+v", del)
	}
	b.d.testHooks.holdLift.Store(nil)
	waitRechecks(t, b, 3)
	if _, err := os.Stat(b.st.Path(accountDeletedHoldFile)); err != nil || !b.d.deletionHold.Load() {
		t.Fatalf("the stale lift removed the new deletion's hold (file: %v, in memory %v)", err, b.d.deletionHold.Load())
	}
	if rs.Online(b.d.NodeID()) {
		t.Fatal("after a stale lift a deleted account's node is back on the relay")
	}
}

// A deletion that stops after clearing the account and before disconnecting (a crash, a kill) leaves its hold on disk
// already: a restart there keeps a signed-out member of a two-member mesh off the relay (delta review P1).
func TestAnAccountDeletionInterruptedBeforeItsDisconnectStillHoldsAfterARestart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_crash_01"})
	type restart struct {
		allowed, holds bool
		err            error
	}
	seen := make(chan restart, 1)
	hook := func() {
		r, err := New(Options{Store: b.st, HostKeyGlob: "none", KnownHosts: "none", ZeroRelayAnonymous: true})
		if err != nil {
			seen <- restart{err: err}
			return
		}
		seen <- restart{allowed: r.allowRelayUplinks(), holds: r.deletionHolds()}
	}
	b.d.testHooks.deleteBeforeUplinks.Store(&hook)
	var del DeleteAccountResult
	if err := Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del); err != nil || !del.Completed {
		t.Fatalf("account.delete: %+v %v", del, err)
	}
	got := <-seen
	if got.err != nil {
		t.Fatal(got.err)
	}
	if !got.allowed {
		t.Fatal("setup: a restarted signed-out member of a two-member mesh is not meant to be reached")
	}
	if !got.holds {
		t.Fatal("a restart between clearing the account and disconnecting would reopen the relay uplinks")
	}
}

// A gated node's deletion that cannot write its hold stops before it deletes anything: reporting success would leave a
// node that a restart puts back on the relay. A retry once the write works completes and holds (delta review P1).
func TestAnAccountDeletionThatCannotPersistItsRelayHoldStopsBeforeDeletingAnything(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_unwritable_01"})
	blocker := b.st.Path(accountDeletedHoldFile)
	if err := os.MkdirAll(filepath.Join(blocker, "x"), 0o700); err != nil { // a non-empty directory: no rename onto it
		t.Fatal(err)
	}
	var del DeleteAccountResult
	_ = Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del)
	if del.Completed {
		t.Fatalf("account.delete reported success without a persisted relay hold: %+v", del)
	}
	if !b.d.signedIn() {
		t.Fatal("the deletion cleared the local account although it could not persist its relay hold")
	}
	if err := os.RemoveAll(blocker); err != nil {
		t.Fatal(err)
	}
	del = DeleteAccountResult{}
	if err := Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del); err != nil || !del.Completed {
		t.Fatalf("account.delete retry: %+v %v", del, err)
	}
	if _, err := os.Stat(blocker); err != nil {
		t.Fatalf("the retried deletion left no hold: %v", err)
	}
	eventually(t, 10*time.Second, "B stayed on the relay after the retried deletion", func() bool { return !rs.Online(b.d.NodeID()) })
}

// A gated deletion that fails before clearing the account (here the login service refuses it) lifts its own hold on the
// way out: the node is still signed in, and a logout that comes before any recheck must not be held off the relay as if
// the account had been deleted. The daemon is not running, so no reach loop recheck lifts the hold in its place.
func TestAFailedAccountDeletionThatKeptTheAccountLeavesNoRelayHold(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	refuse := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		http.Error(w, "unavailable", http.StatusServiceUnavailable)
	}))
	defer refuse.Close()
	st := shortDir(t)
	id := identity(t, st, "ws://127.0.0.1:1", "b")
	if _, err := mesh.Found(st, id, "b", 1); err != nil {
		t.Fatal(err)
	}
	d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", ZeroRelayAnonymous: true, Logf: t.Logf})
	if err != nil {
		t.Fatal(err)
	}
	d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_refused_01", LoginURL: refuse.URL})
	del, _ := d.DeleteAccountCascade(ctx, DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase})
	if del.Completed || !d.signedIn() {
		t.Fatalf("setup: the refused deletion should keep the account: %+v", del)
	}
	if _, err := os.Stat(st.Path(accountDeletedHoldFile)); !os.IsNotExist(err) || d.deletionHold.Load() {
		t.Fatalf("a deletion that kept the account left a relay hold (file: %v, in memory %v)", err, d.deletionHold.Load())
	}
}

// A deletion that crashed after the login service deleted the account and before it cleared the local account leaves
// the old account on disk with its hold and intent. A restart loads that account, which is no sign-in: the node stays
// off the relay, rechecks do not lift the hold, and only a sign-in after the restart does (final delta review P1).
func TestAnAccountDeletionInterruptedAfterTheRemoteDeleteHoldsAgainstTheReloadedAccount(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_remote_gone_01"})
	// What steps 1 and 2 leave on disk before the crash: the hold, and an intent whose remote delete is done.
	if err := b.d.saveDeleteIntent(deleteIntent{AccountID: "acct_reach_remote_gone_01", RemoteDeleted: true, StartedAtMs: time.Now().UnixMilli()}); err != nil {
		t.Fatal(err)
	}
	if err := b.st.WriteAtomic(accountDeletedHoldFile, []byte("1\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	b.d.Stop()
	stopped := <-b.done
	b.done <- stopped // for the first daemon's cleanup
	eventually(t, 10*time.Second, "B's first daemon stayed on the relay", func() bool { return !rs.Online(b.d.NodeID()) })
	b = startDaemonNoWait(t, ctx, Options{Store: b.st, MDNSDisabled: true, ZeroRelayAnonymous: true, ReachEvery: 50 * time.Millisecond})
	if !b.d.signedIn() {
		t.Fatal("setup: the restart did not reload the old account")
	}
	waitRechecks(t, b, 3)
	if rs.Online(b.d.NodeID()) {
		t.Fatal("a restart that reloaded a deleted account's local state reopened the relay uplinks")
	}
	if _, err := os.Stat(b.st.Path(accountDeletedHoldFile)); err != nil {
		t.Fatalf("a recheck lifted the hold with no sign-in: %v", err)
	}
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_reach_remote_gone_02"})
	eventually(t, 10*time.Second, "a sign-in after the restart did not bring the uplink back", func() bool { return rs.Online(b.d.NodeID()) })
}

// Only a sign-in on this node lifts a deletion's hold. A binding another member signs and pushes (here a binds the mesh
// to the deleted account's login after b's deletion, as a stale or replayed peer bind would) reaches b's view but is no
// sign-in on b: b keeps its hold and stays off the relay (coordinator P2 on 5fd32b943e).
func TestABindingReplicatedFromAnotherMemberDoesNotLiftADeletionHold(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	a := founder(t, ctx, rs, "a", nil)
	b := gatedJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	eventually(t, 10*time.Second, "B never came online as a member", func() bool { return rs.Online(b.d.NodeID()) })
	// a's bind needs every member to have announced its version (requireV11): wait for b's, while b is online.
	eventually(t, 10*time.Second, "a never heard b's version", func() bool {
		a.d.mu.Lock()
		defer a.d.mu.Unlock()
		return a.d.versions[noiseText(b.id)] != ""
	})
	b.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub})
	var del DeleteAccountResult
	if err := Call(b.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &del); err != nil || !del.Completed {
		t.Fatalf("account.delete: %+v %v", del, err)
	}
	eventually(t, 10*time.Second, "B stayed on the relay after its account was deleted", func() bool { return !rs.Online(b.d.NodeID()) })
	bindTo(t, a, f, f.Key())
	if a.d.view().Account == nil {
		t.Fatal("setup: a's bind left its view unbound")
	}
	// b holds no uplink, so a cannot push to it; b's own push syncs with a and takes a's records, the bind included.
	eventually(t, 20*time.Second, "b never took a's binding", func() bool {
		var res map[string]any
		_ = Call(b.st, Request{Op: "push"}, &res)
		return b.d.view().Account != nil
	})
	waitRechecks(t, b, 3)
	if rs.Online(b.d.NodeID()) {
		t.Fatal("a binding replicated from another member reopened a deleted account's relay uplink")
	}
	if _, err := os.Stat(b.st.Path(accountDeletedHoldFile)); err != nil || !b.d.deletionHold.Load() {
		t.Fatalf("a binding replicated from another member lifted the deletion hold (file: %v, in memory %v)", err, b.d.deletionHold.Load())
	}
	if b.d.signedIn() {
		t.Fatal("a binding replicated from another member signed b in")
	}
}
