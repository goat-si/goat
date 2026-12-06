package daemon

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// replacedNode runs a founder on rs whose uplinks wait lo, doubling to hi, after a 4409.
func replacedNode(t *testing.T, ctx context.Context, rs *relaytest.Server, lo, hi time.Duration) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	return startWith(t, ctx, rs, st, func(o *Options) { o.ReplacedBackoff, o.ReplacedMaxBackoff = lo, hi })
}

// otherPen runs a second uplink with the node's identity, as a brief overlap or a second machine would: it replaces
// the node's uplink when it comes up, and reports its own replacement.
func otherPen(t *testing.T, ctx context.Context, rs *relaytest.Server, id *ident.Identity) (up chan bool, replaced chan time.Duration) {
	t.Helper()
	u := relay.NewUplink(rs.URL, id)
	u.MinBackoff = time.Millisecond
	u.ReplacedBackoff, u.ReplacedMaxBackoff = time.Hour, time.Hour
	up, replaced = make(chan bool, 16), make(chan time.Duration, 4)
	u.OnState = func(ok bool) { up <- ok }
	u.OnReplaced = func(d time.Duration) { replaced <- d }
	done := make(chan struct{})
	go func() { defer close(done); u.Run(ctx) }()
	t.Cleanup(func() { <-done })
	return up, replaced
}

func uplinkOf(n *node, url string) string {
	for _, r := range n.d.relayStates() {
		if r.URL == url {
			return r.Uplink
		}
	}
	return ""
}

// The field failure: something replaced the node's only relay uplink (4409) while the phone was on the direct path,
// and the node stayed unreachable over the relay until pen restarted. Now the node waits its replaced step and dials
// again by itself, so it takes the node back and is up again without a reconnect op.
func TestAReplacedUplinkDialsAgainByItselfAndIsUpAgain(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	n := replacedNode(t, ctx, rs, 50*time.Millisecond, 200*time.Millisecond)
	octx, ocancel := context.WithCancel(ctx)
	defer ocancel()
	otherUp, otherReplaced := otherPen(t, octx, rs, n.id)
	if !<-otherUp {
		t.Fatal("the other uplink did not come up")
	}
	select {
	case <-otherReplaced: // only the node's own dial after its 4409 replaces the other uplink
	case <-time.After(20 * time.Second):
		t.Fatalf("the node never dialed again after its uplink was replaced (state %q)", uplinkOf(n, rs.URL))
	}
	waitForCondition(t, 10*time.Second, "the node's uplink up again", func() bool { return uplinkOf(n, rs.URL) == "up" })
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
}

// While a replaced uplink waits, its state reads "replaced"; the daemon's redial (a wake, the reconnect path) ends the
// wait at once instead of leaving the slot dead.
func TestRedialUplinksRevivesAReplacedSlotAtOnce(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	n := replacedNode(t, ctx, rs, time.Hour, time.Hour)
	octx, ocancel := context.WithCancel(ctx)
	defer ocancel()
	otherUp, otherReplaced := otherPen(t, octx, rs, n.id)
	if !<-otherUp {
		t.Fatal("the other uplink did not come up")
	}
	waitForCondition(t, 10*time.Second, "the node's uplink replaced", func() bool { return uplinkOf(n, rs.URL) == "replaced" })
	n.d.redialUplinks()
	select {
	case <-otherReplaced:
	case <-time.After(10 * time.Second):
		t.Fatal("redialUplinks left the replaced slot waiting")
	}
	waitForCondition(t, 10*time.Second, "the node's uplink up again", func() bool { return uplinkOf(n, rs.URL) == "up" })
}

// roamNode runs a founder on relay a with a direct listener on loopback and a goat registration whose phone slots
// the PhoneSlots hook reports.
func roamNode(t *testing.T) *slotNode {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	ra := relaytest.New()
	t.Cleanup(ra.Close)
	st := shortDir(t)
	id := identity(t, st, ra.URL, "a")
	if err := st.SaveConfig(state.Config{Relay: ra.URL, Relays: []string{ra.URL}, Name: "a"}); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	counts := make(chan int, 256)
	n := startWith(t, ctx, ra, st, func(o *Options) {
		o.PhoneSlots = func(total int) { counts <- total }
		o.DirectListen = "127.0.0.1:0"
		o.InterfaceAddrs = noInterfaces
	})
	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	return &slotNode{ctx: ctx, a: ra, n: n, counts: counts, h: register(t, n, "goat2", prog.port(), key), prog: prog}
}

// directPending sends message 1 for id on the node's direct listener and returns the handshake once message 2 verified.
func (s *slotNode) directPending(t *testing.T, id *ident.Identity) (*session.Pending, error) {
	t.Helper()
	conn, err := relay.DialDirect(s.ctx, directURL(s.n), s.n.d.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	return session.InitiateHandshake(s.ctx, conn, session.KindSession, s.n.d.NodeID(), s.n.id.NoisePub, id, nil, goatService())
}

// openOn opens a confirmed goat2 session for id through pending's path and checks it carries data.
func openOn(t *testing.T, s *slotNode, why string, pending func(*testing.T, *ident.Identity) (*session.Pending, error), id *ident.Identity) *session.Secure {
	t.Helper()
	p, err := pending(t, id)
	if err != nil {
		t.Fatalf("%s: %v, want message 2", why, err)
	}
	sec, err := p.Confirm()
	if err != nil {
		t.Fatalf("%s: confirm: %v", why, err)
	}
	if err := echo(s.ctx, sec, why); err != nil {
		t.Fatalf("%s: the session carries no data: %v", why, err)
	}
	return sec
}

func TestPhoneRoamsOnSameRelay(t *testing.T) {
	s := roamNode(t)
	k1, k2 := phone(t), phone(t)
	s.h.setList(t, 1, k1, k2)
	relayA := func(t *testing.T, id *ident.Identity) (*session.Pending, error) { return s.pending(t, s.a, id) }
	var original []*session.Secure
	for range 4 {
		original = append(original, openOn(t, s, "original", relayA, k1))
	}
	other := openOn(t, s, "other key", relayA, k2)
	s.total(t, 5)
	p, err := relayA(t, k1)
	if err != nil {
		t.Fatalf("same relay unconfirmed handshake: %v, want message 2", err)
	}
	s.total(t, 6)
	for i, sec := range append(append([]*session.Secure{}, original...), other) {
		if err := echo(s.ctx, sec, "unconfirmed"); err != nil {
			t.Fatalf("session %d after unconfirmed handshake: %v", i, err)
		}
	}
	p.Abort(wire.CodeNormal)
	s.total(t, 5)
	openOn(t, s, "same relay after roaming", relayA, k1)
	ctx, cancel := context.WithTimeout(s.ctx, 10*time.Second)
	defer cancel()
	if _, err := original[0].Recv(ctx); relay.CodeOf(err) != wire.CodeReplaced {
		t.Fatalf("oldest session ended with %v, want 4409", err)
	}
	s.total(t, 5)
	for i, sec := range append(original[1:], other) {
		if err := echo(s.ctx, sec, "after roaming"); err != nil {
			t.Fatalf("remaining session %d: %v", i, err)
		}
	}
}

// A phone on Wi-Fi holds its 4 phone slots with direct sessions; it walks out onto cellular and its direct sockets
// go silent without a close. Its next session comes over the relay and is served, and the node closes the key's
// oldest direct session (4409) instead of refusing the phone 4429 until those sockets time out. Only a confirmed
// handshake closes anything: an unconfirmed one (a replayed message 1) closes nothing and holds the key's one extra
// slot, a key never closes another key's session, and the relay's cap still answers 4429.
func TestAPhoneThatRoamsFromDirectToARelayWithFourSlotsHeldClosesItsOldestDirectSessionAndIsServed(t *testing.T) {
	s := roamNode(t)
	k1, k2, k3 := phone(t), phone(t), phone(t)
	s.h.setList(t, 1, k1, k2, k3)
	relayA := func(t *testing.T, id *ident.Identity) (*session.Pending, error) { return s.pending(t, s.a, id) }

	var direct []*session.Secure
	for range 4 {
		direct = append(direct, openOn(t, s, "k1 on Wi-Fi direct", s.directPending, k1))
	}
	s.total(t, 4)
	// A replayed message 1 on the relay gets message 2 but never confirms: nothing of k1's is closed, and while it
	// holds k1's one extra slot a second unconfirmed one is busy.
	replay, err := relayA(t, k1)
	if err != nil {
		t.Fatalf("k1's handshake on the relay with its slots held on direct: %v, want message 2", err)
	}
	s.total(t, 5)
	if p, err := relayA(t, k1); relay.CodeOf(err) != wire.CodeCaps {
		if p != nil {
			p.Abort(wire.CodeNormal)
		}
		t.Fatalf("a second extra k1 slot: %v, want 4429", err)
	}
	replay.Abort(wire.CodeNormal)
	s.total(t, 4)
	for i, sec := range direct {
		if err := echo(s.ctx, sec, "still here"); err != nil {
			t.Fatalf("direct session %d after an unconfirmed handshake: %v, want it untouched", i, err)
		}
	}

	// The phone on cellular: its confirmed relay session is served and its oldest direct session is closed 4409.
	roamed := openOn(t, s, "k1 on the relay after roaming", relayA, k1)
	rctx, rcancel := context.WithTimeout(s.ctx, 10*time.Second)
	defer rcancel()
	if _, err := direct[0].Recv(rctx); relay.CodeOf(err) != wire.CodeReplaced {
		t.Fatalf("k1's oldest direct session ended with %v, want 4409", err)
	}
	s.total(t, 4)
	for i, sec := range direct[1:] {
		if err := echo(s.ctx, sec, "younger"); err != nil {
			t.Fatalf("younger direct session %d: %v, want only the oldest closed", i+1, err)
		}
	}

	// Another key fills relay a (8 slots: k1's 1, k2's 4, k3's 3) without touching k1's sessions; past the relay's cap
	// k1 is busy although it holds direct sessions it could give up.
	var others []*session.Secure
	for range 4 {
		others = append(others, openOn(t, s, "k2 on the relay", relayA, k2))
	}
	for range 3 {
		others = append(others, openOn(t, s, "k3 on the relay", relayA, k3))
	}
	s.total(t, 11)
	if p, err := relayA(t, k1); relay.CodeOf(err) != wire.CodeCaps {
		if p != nil {
			p.Abort(wire.CodeNormal)
		}
		t.Fatalf("k1 on a relay with its 8 slots held: %v, want 4429", err)
	}
	for i, sec := range append(append([]*session.Secure{roamed}, direct[1:]...), others...) {
		if err := echo(s.ctx, sec, "after"); err != nil {
			t.Fatalf("session %d after the busy answers: %v", i, err)
		}
	}
}
