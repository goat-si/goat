package daemon

import (
	"context"
	"crypto/ed25519"
	"errors"
	"fmt"
	"net"
	"slices"
	"strings"
	"sync"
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

// pushLog records the node's member pushes and answers each with what answers names for the member ("taken" if none).
type pushLog struct {
	mu      sync.Mutex
	names   []string
	answers map[string]string
}

func (l *pushLog) push(_ context.Context, m mesh.Member, _ time.Duration) string {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.names = append(l.names, m.Name)
	if a := l.answers[m.Name]; a != "" {
		return a
	}
	return "taken"
}

func (l *pushLog) answer(name, a string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.answers = map[string]string{name: a}
}

// take returns the members pushed to since the last take, sorted.
func (l *pushLog) take() []string {
	l.mu.Lock()
	defer l.mu.Unlock()
	out := l.names
	l.names = nil
	slices.Sort(out)
	return out
}

func (l *pushLog) count() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return len(l.names)
}

// quiet fails when the node pushes to anyone within 300 ms.
func (l *pushLog) quiet(t *testing.T, what string) {
	t.Helper()
	for end := time.Now().Add(300 * time.Millisecond); time.Now().Before(end); {
		if n := l.take(); len(n) > 0 {
			t.Fatalf("%s pushed to %v, want nobody", what, n)
		}
		<-time.After(10 * time.Millisecond)
	}
}

// renewingMesh is an absentMesh of three members on two relays that renew by replacing the uplink socket; renew moves
// every uplink to a new token.
func renewingMesh(t *testing.T, ctx context.Context) (am *absentMesh, log *pushLog, renew func()) {
	t.Helper()
	return renewingMeshOn(t, ctx, legacyRelay)
}

// renewingMeshOn is renewingMesh on two relays made by newRelay.
func renewingMeshOn(t *testing.T, ctx context.Context, newRelay func(*testing.T, ed25519.PublicKey) *relaytest.Server) (am *absentMesh, log *pushLog, renew func()) {
	t.Helper()
	pub, priv := genEntKey(t)
	log = &pushLog{}
	tokens := 0
	var nodeID string
	token := func() string {
		tokens++
		// Each one expires later than the last, or a relay would refuse it in band.
		return rotateTokenUntil(t, priv, nodeID, fmt.Sprintf("jti_push_%d", tokens), time.Now().Add(time.Duration(30+tokens)*time.Minute))
	}
	am = startAbsentMesh(t, ctx, []*relaytest.Server{newRelay(t, pub), newRelay(t, pub)}, []string{"", "", ""}, func(d *Daemon) {
		nodeID = d.nodeID
		d.opt.Now = time.Now
		d.opt.ZeroRelayAnonymous = true
		d.opt.UplinkRenewGap = 100 * time.Millisecond
		d.pushFunc = log.push
		d.localAcct = &LocalAccountState{AccountID: "acct_rotate_01", EntitlementRaw: []byte(token())}
	})
	return am, log, func() {
		t.Helper()
		next := token()
		if !am.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", next) {
			t.Fatal("the refresh was refused")
		}
		waitCondition(t, 10*time.Second, func() bool { return am.d.uplinksRenewedTo(next) })
	}
}

// A renewed uplink that replaces a live one tells only the members that missed something: nobody when everyone is
// current, a member whose last push was not taken, and everyone once the record set moved on without a push. A first
// uplink and one that comes back after a loss still tell everyone.
func TestARenewedUplinkPushesOnlyToMembersThatAreBehind(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, renew := renewingMesh(t, ctx)
	all := []string{"absent-a", "absent-b", "absent-c"}
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 2*len(all) })
	if got := log.take(); len(got) != 2*len(all) {
		t.Fatalf("two first uplinks pushed to %v, want each member twice", got)
	}

	renew()
	log.quiet(t, "renewing both uplinks with every member current")

	// absent-b misses the revoke of absent-a: its relay is busy.
	log.answer("absent-b", "not taken: the relay is busy (4429); run goat2-pen push to retry")
	if _, err := am.d.revoke(ctx, am.member(t, 0).SignPub, false); err != nil {
		t.Fatal(err)
	}
	if got := log.take(); !slices.Equal(got, []string{"absent-b", "absent-c"}) {
		t.Fatalf("the revoke was pushed to %v", got)
	}
	log.answer("", "")
	renew()
	waitFor(t, 5*time.Second, "the member that missed the revoke was not told at the renewal", func() bool { return log.count() > 0 })
	if got := log.take(); !slices.Equal(got, []string{"absent-b"}) {
		t.Fatalf("the renewal pushed to %v, want absent-b alone, once", got)
	}
	log.quiet(t, "the renewal after the missed revoke arrived")

	// A record nobody was told of makes every member's last push too old.
	if _, err := am.d.mesh().Append(am.id, mesh.TypeName, 9, mesh.Fields{Subject: am.d.selfKey(), Name: "home-2"}); err != nil {
		t.Fatal(err)
	}
	am.d.viewChanged()
	renew()
	waitFor(t, 5*time.Second, "the renewal did not bring the new record to every member", func() bool { return log.count() >= 2 })
	if got := log.take(); !slices.Equal(got, []string{"absent-b", "absent-c"}) {
		t.Fatalf("the renewal pushed to %v, want both members once", got)
	}

	am.relays[0].DropUplink(am.d.NodeID())
	waitFor(t, 10*time.Second, "an uplink that came back after a loss did not push to every member", func() bool { return log.count() >= 2 })
	if got := log.take(); !slices.Equal(got, []string{"absent-b", "absent-c"}) {
		t.Fatalf("the recovered uplink pushed to %v, want both members once", got)
	}
}

// A relay that loses the live uplink before it takes the renewal had no uplink of the node for a while. That is a
// recovery: every member is told, though the renewal uplink had already sent its answer when the old one was lost.
func TestAnUplinkLostDuringItsRenewalStillPushesToEveryMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, _ := renewingMesh(t, ctx)
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 6 })
	log.take()
	am.d.upMu.Lock()
	old := am.d.slots[0]
	am.d.upMu.Unlock()
	release := am.relays[0].HoldNextUplinkMessage()
	defer release()
	renewed := make(chan bool, 1)
	go func() { renewed <- am.d.renewSlot(ctx, old, false) }()
	waitCondition(t, 5*time.Second, func() bool { return old.renewal.Load() != nil && old.renewal.Load().connected.Load() })
	log.quiet(t, "a renewal uplink with every member current")
	am.relays[0].DropUplink(am.d.NodeID())
	waitFor(t, 5*time.Second, "the loss of the old uplink was not noted", old.lostDuringRenewal.Load)
	release()
	if !<-renewed {
		t.Fatal("the relay did not take the renewal")
	}
	waitFor(t, 5*time.Second, "nobody was told after the uplink was lost", func() bool { return log.count() >= 3 })
}

// The loss of the old uplink may go unrecorded (it can end just as the renewal starts). Without its 4409 the renewal
// still counts as a recovery.
func TestARenewalWithoutTheOldUplinksHandoverPushesToEveryMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, _ := renewingMesh(t, ctx)
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 6 })
	log.take()
	am.d.upMu.Lock()
	old := am.d.slots[0]
	am.d.upMu.Unlock()
	over := make(chan time.Time)
	close(over)
	am.d.opt.HandoverAfter = func(time.Duration) <-chan time.Time { return over }
	release := am.relays[0].HoldNextUplinkMessage()
	defer release()
	renewed := make(chan bool, 1)
	go func() { renewed <- am.d.renewSlot(ctx, old, false) }()
	waitCondition(t, 5*time.Second, func() bool { return old.renewal.Load() != nil && old.renewal.Load().connected.Load() })
	am.relays[0].DropUplink(am.d.NodeID())
	waitFor(t, 5*time.Second, "the loss of the old uplink was not noted", old.lostDuringRenewal.Load)
	old.lostDuringRenewal.Store(false)
	release()
	if !<-renewed {
		t.Fatal("the relay did not take the renewal")
	}
	waitFor(t, 5*time.Second, "nobody was told though the old uplink was never handed over", func() bool { return log.count() >= 3 })
}

// A renewal the relay does not take in time leaves the old uplink in place without any sign that it works. Its own
// uplink had come up, so every member is told.
func TestARenewalTheRelayDoesNotTakePushesToEveryMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, _ := renewingMesh(t, ctx)
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 6 })
	log.take()
	am.d.upMu.Lock()
	old := am.d.slots[0]
	am.d.upMu.Unlock()
	am.d.opt.UplinkRenewTimeout = 500 * time.Millisecond
	release := am.relays[0].HoldNextUplinkMessage()
	defer release()
	if am.d.renewSlot(ctx, old, false) {
		t.Fatal("the relay took a renewal it never answered")
	}
	waitFor(t, 5*time.Second, "nobody was told", func() bool { return log.count() >= 3 })
}

// An uplink that did not answer an in-band renewal may have been dead for a while even if its 4409 still arrives.
func TestARenewalAfterAnUnansweredInBandRenewalPushesToEveryMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, _ := renewingMesh(t, ctx)
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 6 })
	log.take()
	am.d.upMu.Lock()
	old := am.d.slots[0]
	am.d.upMu.Unlock()
	if !am.d.renewSlot(ctx, old, true) {
		t.Fatal("the relay did not take the renewal")
	}
	waitFor(t, 5*time.Second, "nobody was told", func() bool { return log.count() >= 3 })
}

// freezingProxy forwards TCP to a relay until freeze: then the connections it holds carry nothing more and are never
// closed, as after a machine moved to another network, while new ones work.
type freezingProxy struct {
	ln    net.Listener
	done  chan struct{}
	mu    sync.Mutex
	pairs []*proxyPair
	// stalled, while set, holds back everything on every connection until it closes (stall).
	stalled chan struct{}
}

type proxyPair struct {
	a, b   net.Conn
	frozen atomic.Bool
}

func newFreezingProxy(t *testing.T, relayURL string) *freezingProxy {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	p := &freezingProxy{ln: ln, done: make(chan struct{})}
	t.Cleanup(func() {
		ln.Close()
		close(p.done)
		p.mu.Lock()
		defer p.mu.Unlock()
		for _, pr := range p.pairs {
			pr.a.Close()
			pr.b.Close()
		}
	})
	go func() {
		for {
			a, err := ln.Accept()
			if err != nil {
				return
			}
			b, err := net.Dial("tcp", strings.TrimPrefix(relayURL, "http://"))
			if err != nil {
				a.Close()
				continue
			}
			pr := &proxyPair{a: a, b: b}
			p.mu.Lock()
			p.pairs = append(p.pairs, pr)
			p.mu.Unlock()
			go p.copy(pr, b, a)
			go p.copy(pr, a, b)
		}
	}()
	return p
}

func (p *freezingProxy) copy(pr *proxyPair, dst, src net.Conn) {
	buf := make([]byte, 32<<10)
	for {
		n, err := src.Read(buf)
		if pr.frozen.Load() {
			<-p.done
			return
		}
		p.mu.Lock()
		stalled := p.stalled
		p.mu.Unlock()
		if stalled != nil {
			select {
			case <-stalled:
			case <-p.done:
				return
			}
		}
		if n > 0 {
			_, werr := dst.Write(buf[:n])
			err = errors.Join(err, werr)
		}
		if err != nil {
			pr.a.Close()
			pr.b.Close()
			return
		}
	}
}

// stall holds back all bytes until recover delivers them, as a network that loses packets for a while does to TCP.
func (p *freezingProxy) stall() (recover func()) {
	ch := make(chan struct{})
	p.mu.Lock()
	p.stalled = ch
	p.mu.Unlock()
	return func() {
		p.mu.Lock()
		p.stalled = nil
		p.mu.Unlock()
		close(ch)
	}
}

func (p *freezingProxy) freeze() {
	p.mu.Lock()
	defer p.mu.Unlock()
	for _, pr := range p.pairs {
		pr.frozen.Store(true)
	}
}

// cut closes the connections freeze left open.
func (p *freezingProxy) cut() {
	p.mu.Lock()
	defer p.mu.Unlock()
	for _, pr := range p.pairs {
		if pr.frozen.Load() {
			pr.a.Close()
			pr.b.Close()
		}
	}
}

// revokeRig is a mesh of a, b and c on one relay: a, which signs, reaches the relay itself, b only through proxy, and c is
// a key no process runs for. a and b hold entitlements, and a's pushes give up after 500 ms.
type revokeRig struct {
	rs    *relaytest.Server
	priv  ed25519.PrivateKey
	proxy *freezingProxy
	a, b  *node
	c     *ident.Identity
}

func startRevokeRig(t *testing.T, ctx context.Context, newRelay func(*testing.T, ed25519.PublicKey) *relaytest.Server, setB func(*Options)) *revokeRig {
	t.Helper()
	pub, priv := genEntKey(t)
	r := &revokeRig{rs: newRelay(t, pub), priv: priv}
	r.rs.Relay.RequireEntitlement = false
	ast := shortDir(t)
	aid := identity(t, ast, r.rs.URL, "a")
	s, err := mesh.Found(ast, aid, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	if r.c, err = ident.Generate(nil); err != nil {
		t.Fatal(err)
	}
	card, err := mesh.MakeCard(r.c, s.MeshID, aid.NodeID(), ident.B64.EncodeToString(make([]byte, 16)), "c")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.Append(aid, mesh.TypeAdmit, 2, mesh.Fields{Card: card}); err != nil {
		t.Fatal(err)
	}
	signIn := func(d *Daemon) {
		d.localAcct = &LocalAccountState{AccountID: "acct_rotate_01", EntitlementRaw: []byte(rotateToken(t, priv, d.nodeID, "jti_rig_"+d.nodeID))}
	}
	r.a = startWithDaemon(t, ctx, r.rs, ast, func(o *Options) {
		o.ZeroRelayAnonymous = true
		o.PushTimeout = 500 * time.Millisecond
	}, signIn)
	r.proxy = newFreezingProxy(t, r.rs.URL)
	bst := shortDir(t)
	bid := identity(t, bst, "http://"+r.proxy.ln.Addr().String(), "b")
	joined, err := Join(ctx, bst, bid, r.a.invite(t, time.Minute), "b")
	if err != nil {
		t.Fatal(err)
	}
	if err := joined.Save(); err != nil {
		t.Fatal(err)
	}
	r.b = startWithDaemon(t, ctx, r.rs, bst, func(o *Options) {
		o.ZeroRelayAnonymous = true
		setB(o)
	}, signIn)
	waitFor(t, 10*time.Second, "b's first push to a was not taken", func() bool { return current(r.b, r.a) })
	// b joined after a's uplink came up, so a has not pushed to it yet.
	r.a.d.pushAll(ctx)
	if !current(r.a, r.b) {
		t.Fatal("a's push to b was not taken")
	}
	return r
}

// current reports whether to took n's last push and n's records have not changed since.
func current(n, to *node) bool {
	n.d.pushed.mu.Lock()
	defer n.d.pushed.mu.Unlock()
	return n.d.pushed.taken[to.d.nodeID] == n.d.recordSet()
}

// revokeUnheard has a revoke c while b cannot hear of it.
func (r *revokeRig) revokeUnheard(t *testing.T, ctx context.Context) {
	t.Helper()
	res, err := r.a.d.revoke(ctx, ident.B64.EncodeToString(r.c.SignPub), false)
	if err != nil || len(res) != 1 || res[0].Result == "taken" {
		t.Fatalf("the revoke's push: %v (%v), want one that b did not take", res, err)
	}
	if !r.bCountsC() {
		t.Fatal("b has the revoke already")
	}
}

func (r *revokeRig) bCountsC() bool {
	_, member := r.b.d.view().MemberByNodeID(r.c.NodeID())
	return member
}

// dialAsC opens a session to b with c's key and returns the code it was refused with (0: admitted).
func (r *revokeRig) dialAsC(ctx context.Context) uint16 {
	sec, err := openMember(ctx, []string{r.rs.URL}, r.c, r.b.d.NodeID(), r.b.id.NoisePub, session.Payload{V: 1, Stream: "service", Name: "nosvc"})
	if err != nil {
		return relay.CodeOf(err)
	}
	sec.Close(wire.CodeNormal)
	return 0
}

// refresh renews n's uplink with a token that expires later than its first.
func (r *revokeRig) refresh(t *testing.T, n *node) {
	t.Helper()
	next := rotateTokenUntil(t, r.priv, n.d.nodeID, "jti_rig_next_"+n.d.nodeID, time.Now().Add(55*time.Minute))
	if !n.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", next) {
		t.Fatal("the refresh was refused")
	}
	waitCondition(t, 10*time.Second, func() bool { return n.d.uplinksRenewedTo(next) })
}

// A machine whose connection died without a word still counts its uplink as up when its token is renewed. A revoke that
// another member signed in the meantime could not reach it, so the renewal has to fetch it: with a relay that renews by
// a new socket, and with one that renews in band but gets no answer through the dead one.
func TestARevokeSignedWhileTheUplinkWasSilentlyDeadArrivesAtTheRenewal(t *testing.T) {
	for _, tc := range []struct {
		name  string
		relay func(*testing.T, ed25519.PublicKey) *relaytest.Server
		// waits is whether the renewal has to wait for the old uplink's 4409: a socket that already failed to answer
		// an in-band renewal is not worth the wait.
		waits bool
	}{
		{"by a new socket", legacyRelay, true},
		{"in band without an answer", entitledRelay, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			var waited atomic.Int64
			over := make(chan time.Time)
			close(over)
			r := startRevokeRig(t, ctx, tc.relay, func(o *Options) {
				o.UplinkInBandTimeout = 200 * time.Millisecond
				o.HandoverAfter = func(d time.Duration) <-chan time.Time {
					waited.Store(int64(d))
					return over
				}
			})
			if !tc.waits {
				waitCondition(t, 5*time.Second, r.b.d.uplinksOfferAuthRefresh)
			}

			r.proxy.freeze()
			r.revokeUnheard(t, ctx)
			r.refresh(t, r.b)
			waitFor(t, 5*time.Second, "b renewed its uplink and still counts the revoked member", func() bool { return !r.bCountsC() })
			want := time.Duration(0)
			if tc.waits {
				want = 2 * time.Second
			}
			if got := time.Duration(waited.Load()); got != want {
				t.Fatalf("the renewal waited %v for the old uplink's 4409, want %v", got, want)
			}
		})
	}
}

// b's connection stalls just long enough to miss the revoke and recovers by itself, so nothing on b's side ever looks
// wrong. The signer knows that its push failed: its own next renewal, in band too, brings b the revoke.
func TestARevokeMissedInAShortStallArrivesAtTheSignersInBandRenewal(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	r := startRevokeRig(t, ctx, entitledRelay, func(*Options) {})
	waitCondition(t, 5*time.Second, r.a.d.uplinksOfferAuthRefresh)
	r.rs.DrainUplinks(r.b.d.NodeID())
	slotOfA := r.a.d.slots[0]

	recover := r.proxy.stall()
	r.revokeUnheard(t, ctx)
	recover()
	if code := r.dialAsC(ctx); code != 0 {
		t.Fatalf("after the stall b refused c with %d: it is not back, or knows the revoke already", code)
	}
	r.refresh(t, r.a)
	if r.a.d.slots[0] != slotOfA {
		t.Fatal("a renewed by a new socket, not in band")
	}
	waitFor(t, 5*time.Second, "the signer renewed in band and b still counts the revoked member", func() bool { return !r.bCountsC() })
	if code := r.dialAsC(ctx); code != wire.CodeNotAdmitted {
		t.Fatalf("b answered the revoked member with %d, want %d", code, wire.CodeNotAdmitted)
	}
	if n := r.rs.UplinkSockets(r.b.d.NodeID()); n != 1 {
		t.Fatalf("b holds %d uplink sockets, want the one that stalled", n)
	}
}

// A refresh that renews every uplink in band pushes to nobody when all members are current, and once, not once per
// relay, to a member that is behind.
func TestAnInBandRenewalPushesOnceToMembersThatAreBehind(t *testing.T) {
	for _, tc := range []struct {
		name   string
		behind bool
	}{{"everyone current", false}, {"one member behind", true}} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			am, log, renew := renewingMeshOn(t, ctx, entitledRelay)
			waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 6 })
			waitCondition(t, 5*time.Second, am.d.uplinksOfferAuthRefresh)
			if tc.behind {
				log.answer("absent-b", "offline")
				if _, err := am.d.revoke(ctx, am.member(t, 0).SignPub, false); err != nil {
					t.Fatal(err)
				}
			}
			log.take()
			slots := slices.Clone(am.d.slots)
			renew()
			if !slices.Equal(am.d.slots, slots) {
				t.Fatal("an uplink was renewed by a new socket, not in band")
			}
			if tc.behind {
				waitFor(t, 5*time.Second, "the member that missed the revoke was not told", func() bool { return log.count() > 0 })
				if got := log.take(); !slices.Equal(got, []string{"absent-b"}) {
					t.Fatalf("the renewal pushed to %v, want absent-b alone, once", got)
				}
			}
			log.quiet(t, "an in-band renewal with nobody left to tell")
		})
	}
}

// The dead uplink is noticed while the renewal still waits for its 4409. That ends the wait at once: the old slot must
// be retired before it dials again, or the relay would replace the new uplink with it. Everyone is synced all the same.
func TestALossDuringTheHandoverWaitEndsItBeforeTheOldUplinkRedials(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	asked := make(chan struct{}, 1)
	r := startRevokeRig(t, ctx, legacyRelay, func(o *Options) {
		o.HandoverAfter = func(time.Duration) <-chan time.Time {
			asked <- struct{}{}
			return nil // the wait never runs out by itself
		}
	})
	slot := func() *uplinkSlot {
		r.b.d.upMu.Lock()
		defer r.b.d.upMu.Unlock()
		return r.b.d.slots[0]
	}
	old := slot()
	r.proxy.freeze()
	r.revokeUnheard(t, ctx)
	next := rotateTokenUntil(t, r.priv, r.b.d.nodeID, "jti_rig_wait", time.Now().Add(55*time.Minute))
	if !r.b.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", next) {
		t.Fatal("the refresh was refused")
	}
	select {
	case <-asked:
	case <-time.After(10 * time.Second):
		t.Fatal("the renewal never waited for the old uplink's 4409")
	}
	r.rs.DrainUplinks(r.b.d.NodeID())
	r.proxy.cut()
	waitFor(t, 5*time.Second, "the renewal still waits for the 4409 of an uplink that is gone", func() bool { return slot() != old })
	waitFor(t, 5*time.Second, "b was not synced after the loss", func() bool { return !r.bCountsC() })
	// The old uplink would have dialed again within 500 ms.
	short, stop := context.WithTimeout(ctx, 700*time.Millisecond)
	defer stop()
	if err := r.rs.NextUplink(short, r.b.d.NodeID()); err == nil {
		t.Fatal("the old uplink dialed again and replaced the new one")
	}
	if got := r.b.d.status().Uplink; got != "up" {
		t.Fatalf("b's uplink is %s after the renewal, want up", got)
	}
}

// A renewal swaps a slot in place while others read the node's uplink state. Only the race detector sees a reader that
// walks the shared list.
func TestTheUplinkStateIsReadFromItsOwnCopyOfTheSlots(t *testing.T) {
	a, b := &uplinkSlot{state: "connecting"}, &uplinkSlot{state: "connecting"}
	d := &Daemon{slots: []*uplinkSlot{a}}
	done := make(chan struct{})
	go func() {
		defer close(done)
		for range 1000 {
			d.uplinkState()
		}
	}()
	for i := range 1000 {
		d.upMu.Lock()
		d.slots[0] = []*uplinkSlot{a, b}[i%2]
		d.upMu.Unlock()
	}
	<-done
}
