package daemon

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"net"
	"net/netip"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// absentMesh is a node under test in a mesh whose other members exist only as keys: no process runs for them, so every
// relay answers 4404 for them until a test opens a session as one of them.
type absentMesh struct {
	*node
	clk    *clock
	peers  []*ident.Identity
	relays []*relaytest.Server
	// ifaces is what the node reads as its interface addresses; asleep is how long its awake clock ran behind.
	ifaces atomic.Pointer[[]IfaceAddr]
	asleep atomic.Int64
	ticks  chan time.Time
}

// startAbsentMesh starts the node on rss with one absent member per addrs entry, which publishes that direct address
// ("" for none). The node's own pushes answer "offline" instead of dialing, unless before sets another pushFunc, so every
// client socket to a member that a relay counts was opened by the test.
func startAbsentMesh(t *testing.T, ctx context.Context, rss []*relaytest.Server, addrs []string, before func(*Daemon)) *absentMesh {
	t.Helper()
	st := shortDir(t)
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	cfg := state.Config{Name: "home"}
	var urls []string
	for _, rs := range rss {
		urls = append(urls, rs.URL)
	}
	cfg.SetRelays(urls)
	if err := st.SaveConfig(cfg); err != nil {
		t.Fatal(err)
	}
	s, err := mesh.Found(st, id, "home", 1)
	if err != nil {
		t.Fatal(err)
	}
	am := &absentMesh{clk: &clock{}, relays: rss, ticks: make(chan time.Time, 1)}
	am.clk.advance(1000 * time.Hour)
	am.ifaces.Store(&[]IfaceAddr{{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("192.168.7.2")}})
	for i, addr := range addrs {
		peer, err := ident.Generate(nil)
		if err != nil {
			t.Fatal(err)
		}
		nonce := make([]byte, 16)
		rand.Read(nonce)
		card, err := mesh.MakeCard(peer, s.MeshID, id.NodeID(), ident.B64.EncodeToString(nonce), "absent-"+string(rune('a'+i)))
		if err != nil {
			t.Fatal(err)
		}
		admit, err := s.Append(id, mesh.TypeAdmit, 2, mesh.Fields{Card: card})
		if err != nil {
			t.Fatal(err)
		}
		if addr != "" {
			// The member's own first record, signed with its own counter.
			r, err := mesh.SignV(1, peer, s.MeshID, mesh.TypeAddrs, 1, []string{admit.Hash}, 3, mesh.Fields{Addrs: []string{addr}})
			if err != nil {
				t.Fatal(err)
			}
			if added, err := s.Merge([]*mesh.Record{r}); err != nil || len(added) != 1 {
				t.Fatalf("the member's address record was not stored: %v", err)
			}
			if err := s.Save(); err != nil {
				t.Fatal(err)
			}
		}
		am.peers = append(am.peers, peer)
	}
	awake0 := am.clk.now()
	am.node = startWithDaemon(t, ctx, rss[0], st, func(o *Options) {
		o.Now = am.clk.now
		o.InterfaceAddrs = func() []IfaceAddr { return *am.ifaces.Load() }
		o.Awake = func() time.Duration { return am.clk.now().Sub(awake0) - time.Duration(am.asleep.Load()) }
		o.WakeTicks = am.ticks
	}, func(d *Daemon) {
		d.pushFunc = func(context.Context, mesh.Member, time.Duration) string { return "offline" }
		if before != nil {
			before(d)
		}
	})
	for _, rs := range rss[1:] {
		if err := rs.WaitOnline(ctx, am.d.NodeID()); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, 10*time.Second, "the node's uplinks did not come up", func() bool {
		for _, r := range am.d.relayStates() {
			if r.Uplink != "up" {
				return false
			}
		}
		return true
	})
	return am
}

func (am *absentMesh) member(t *testing.T, i int) mesh.Member {
	t.Helper()
	m, ok := am.d.view().MemberByNodeID(am.peers[i].NodeID())
	if !ok {
		t.Fatalf("absent member %d is not in the view", i)
	}
	return m
}

// upgrades is how many client sockets each relay upgraded for absent member i.
func (am *absentMesh) upgrades(i int) []int {
	var out []int
	for _, rs := range am.relays {
		out = append(out, rs.ClientSockets(am.peers[i].NodeID()))
	}
	return out
}

// dial runs one op service.dial to absent member i and returns its answer.
func (am *absentMesh) dial(t *testing.T, i int, service string) map[string]string {
	t.Helper()
	dc := serviceDial(t, am.node, dialLine(am.member(t, i), service), nil)
	dc.c.Close()
	return dc.reply
}

// offlineDial is dial that must answer today's offline error.
func (am *absentMesh) offlineDial(t *testing.T, i int, service string) {
	t.Helper()
	r := am.dial(t, i, service)
	if want := am.member(t, i).Name + " is offline"; r["t"] != "failed" || r["error"] != want || r["code"] != "" {
		t.Fatalf("answer %v, want failed with %q", r, want)
	}
}

// remember makes member i's 4404 remembered: two dials open one socket each on every relay, and a third opens none.
func (am *absentMesh) remember(t *testing.T, i int) {
	t.Helper()
	before := am.upgrades(i)
	for range 3 {
		am.offlineDial(t, i, "goat2")
	}
	for r, n := range am.upgrades(i) {
		if n-before[r] != 2 {
			t.Fatalf("relay %d: three dials to an offline member opened %d sockets, want 2 (the third is answered from memory)", r+1, n-before[r])
		}
	}
}

func relayServers(t *testing.T, n int) []*relaytest.Server {
	t.Helper()
	var out []*relaytest.Server
	for range n {
		rs := relaytest.New()
		t.Cleanup(rs.Close)
		out = append(out, rs)
	}
	return out
}

// A host that keeps asking for an offline member costs each relay two sockets, not one per ask, and every ask is
// answered with the same offline error.
func TestTenServiceDialsToAnOfflineMemberOpenAtMostTwoSocketsPerRelay(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 2), []string{""}, nil)
	for range 10 {
		am.offlineDial(t, 0, "goat2")
		am.clk.advance(300 * time.Millisecond)
	}
	got := am.upgrades(0)
	t.Logf("10 dials in 3 s: %v sockets per relay", got)
	for r, n := range got {
		if n > 2 {
			t.Errorf("relay %d upgraded %d sockets for 10 dials in 3 s, want at most 2", r+1, n)
		}
	}
	waitFor(t, 5*time.Second, "service stream slots still held", func() bool { return len(am.d.dialSlots) == 0 })
}

// One 4404 can be a member whose uplink is just being replaced: the next dial still goes out.
func TestOneOfflineAnswerRemembersNothing(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{""}, nil)
	am.offlineDial(t, 0, "goat2")
	am.offlineDial(t, 0, "goat2")
	if n := am.upgrades(0)[0]; n != 2 {
		t.Fatalf("two dials opened %d sockets, want 2", n)
	}
	am.offlineDial(t, 0, "goat2")
	if n := am.upgrades(0)[0]; n != 2 {
		t.Fatalf("the third dial went out: %d sockets, want 2", n)
	}
}

// The wait doubles from 5 s to 30 s and stops there, and a Raft stream never waits longer than 1 s.
func TestTheOfflineWaitDoublesToThirtySecondsAndRaftNeverWaitsPastOne(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{""}, nil)
	am.remember(t, 0)
	n := am.upgrades(0)[0]
	expect := func(service string, more int, what string) {
		t.Helper()
		am.offlineDial(t, 0, service)
		if got := am.upgrades(0)[0]; got != n+more {
			t.Fatalf("%s: %d new sockets, want %d", what, got-n, more)
		}
		n += more
	}
	for _, wait := range []time.Duration{5 * time.Second, 10 * time.Second, 20 * time.Second, 30 * time.Second, 30 * time.Second} {
		am.clk.advance(wait - time.Millisecond)
		expect("goat2", 0, "just before the "+wait.String()+" wait ends")
		am.clk.advance(time.Millisecond)
		expect("goat2", 1, "as the "+wait.String()+" wait ends")
	}
	am.clk.advance(time.Second - time.Millisecond)
	expect("goat2-raft", 0, "Raft just before 1 s")
	am.clk.advance(time.Millisecond)
	expect("goat2", 0, "another service after 1 s of a 30 s wait")
	expect("goat2-raft", 1, "Raft after 1 s of a 30 s wait")
	expect("goat2-raft", 0, "Raft right after its dial")
}

// The memory never outlives the clock it was written with: a wall clock set back ends every wait instead of
// stretching it.
func TestAWallClockSetBackEndsTheOfflineWait(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{""}, nil)
	am.remember(t, 0)
	n := am.upgrades(0)[0]
	am.clk.advance(-time.Hour)
	am.offlineDial(t, 0, "goat2")
	if got := am.upgrades(0)[0]; got != n+1 {
		t.Fatalf("after the clock went back an hour the dial opened %d sockets, want 1", got-n)
	}
	am.offlineDial(t, 0, "goat2")
	if got := am.upgrades(0)[0]; got != n+1 {
		t.Fatalf("the wait did not start again on the new time: %d sockets", got-n)
	}
	am.clk.advance(30 * time.Second)
	am.offlineDial(t, 0, "goat2")
	if got := am.upgrades(0)[0]; got != n+2 {
		t.Fatalf("the wait on the new time did not end after 30 s: %d sockets, want 2", got-n)
	}
}

// A small step back must not stretch a wait either: the wait also ends by the time the machine was awake.
func TestASmallStepBackOfTheWallClockDoesNotStretchTheOfflineWait(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{""}, nil)
	am.remember(t, 0)
	n := am.upgrades(0)[0]
	am.clk.advance(4 * time.Second)
	// The wall clock goes back 4 s while the awake clock runs on.
	am.asleep.Add(-int64(4 * time.Second))
	am.clk.advance(-4 * time.Second)
	am.offlineDial(t, 0, "goat2")
	if got := am.upgrades(0)[0]; got != n {
		t.Fatalf("4 s into a 5 s wait the dial opened %d sockets, want none", got-n)
	}
	am.clk.advance(time.Second)
	am.offlineDial(t, 0, "goat2")
	if got := am.upgrades(0)[0]; got != n+1 {
		t.Fatalf("5 s after the last 4404 the dial opened %d sockets, want 1", got-n)
	}
}

// Everything that can bring a member back, or change what a relay would answer, ends the memory at once. The node's
// clock stands still throughout, so no wait ends by itself. Except where the uplink itself is the event, the uplinks
// are stopped first, so that no uplink coming up does the work of the event under test.
func TestEveryEventThatCanBringAMemberBackEndsTheOfflineMemory(t *testing.T) {
	pub, priv := genEntKey(t)
	for _, tc := range []struct {
		name string
		// uplinks keeps the node's uplinks running.
		uplinks bool
		event   func(t *testing.T, ctx context.Context, am *absentMesh)
	}{
		{"an inbound session from the member", true, func(t *testing.T, ctx context.Context, am *absentMesh) {
			sec, err := openMember(ctx, []string{am.relays[0].URL}, am.peers[0], am.d.NodeID(), am.id.NoisePub, session.Payload{V: 1, Stream: "service", Name: "nosvc"})
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { sec.Close(1000) })
		}},
		{"an uplink that comes up", true, func(_ *testing.T, _ context.Context, am *absentMesh) {
			am.d.redialUplinks()
		}},
		{"a wake from sleep", false, func(_ *testing.T, _ context.Context, am *absentMesh) {
			am.asleep.Add(int64(time.Hour))
			am.ticks <- time.Time{}
		}},
		{"a network change", false, func(_ *testing.T, _ context.Context, am *absentMesh) {
			am.ifaces.Store(&[]IfaceAddr{{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("10.1.2.3")}})
		}},
		{"a relay list change", false, func(t *testing.T, _ context.Context, am *absentMesh) {
			extra := relaytest.New()
			t.Cleanup(extra.Close)
			if _, err := am.d.setRelays([]string{am.relays[0].URL, extra.URL}); err != nil {
				t.Fatal(err)
			}
		}},
		{"a token change", false, func(t *testing.T, _ context.Context, am *absentMesh) {
			token := rotateToken(t, priv, am.d.NodeID(), "jti_offline")
			am.d.mu.Lock()
			am.d.localAcct = &LocalAccountState{EntitlementRaw: []byte(token)}
			am.d.mu.Unlock()
		}},
		{"a member view change", false, func(t *testing.T, ctx context.Context, am *absentMesh) {
			if err := am.d.rename(ctx, "home-2"); err != nil {
				t.Fatal(err)
			}
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			// The relay checks a token it is given and asks for none.
			rs := relaytest.NewUnstarted()
			rs.Relay.Entitlements = &relayserver.EntitlementVerifier{ExpectedRoom: "mesh_rotate", Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: "https://auth.example"}
			rs.Start()
			t.Cleanup(rs.Close)
			am := startAbsentMesh(t, ctx, []*relaytest.Server{rs}, []string{""}, nil)
			if !tc.uplinks {
				am.d.stopUplinks("stopped")
			}
			am.remember(t, 0)
			n := am.upgrades(0)[0]
			tc.event(t, ctx, am)
			waitFor(t, 5*time.Second, "the next dials were still answered from memory", func() bool {
				am.offlineDial(t, 0, "goat2")
				return am.upgrades(0)[0] > n
			})
			// It starts from nothing: one more 4404 has to come before the member is remembered again.
			n = am.upgrades(0)[0]
			am.offlineDial(t, 0, "goat2")
			if got := am.upgrades(0)[0]; got != n+1 {
				t.Fatalf("the second dial after the event opened %d sockets, want 1", got-n)
			}
		})
	}
}

// Members are remembered one by one: an inbound session from one says nothing about another.
func TestAnInboundSessionEndsOnlyThatMembersOfflineMemory(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{"", ""}, nil)
	am.remember(t, 0)
	am.remember(t, 1)
	sec, err := openMember(ctx, []string{am.relays[0].URL}, am.peers[0], am.d.NodeID(), am.id.NoisePub, session.Payload{V: 1, Stream: "service", Name: "nosvc"})
	if err != nil {
		t.Fatal(err)
	}
	defer sec.Close(1000)
	n := am.upgrades(0)[0]
	waitFor(t, 5*time.Second, "the member that came back is still remembered as offline", func() bool {
		am.offlineDial(t, 0, "goat2")
		return am.upgrades(0)[0] > n
	})
	n = am.upgrades(1)[0]
	am.offlineDial(t, 1, "goat2")
	if got := am.upgrades(1)[0]; got != n {
		t.Fatalf("the other member's memory ended too: %d new sockets", got-n)
	}
}

// answerDirect serves peer's direct listener on ln and answers every session.
func answerDirect(t *testing.T, ctx context.Context, peer *ident.Identity, ln net.Listener) {
	t.Helper()
	accept := make(chan relay.Conn, 16)
	ds := &relay.DirectServer{NodeID: peer.NodeID(), Accept: accept, Ctx: ctx}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() { srv.Close(); ln.Close() })
	go func() {
		for {
			select {
			case <-ctx.Done():
				return
			case c := <-accept:
				go func() {
					_, _ = session.Respond(ctx, c, peer, peer.NodeID(), func(byte, []byte, session.Payload) ([]byte, error) { return nil, nil })
				}()
			}
		}
	}()
}

// Direct addresses are dialed every time: a member whose relays are all remembered is reached the moment its listener
// answers, without one more relay socket.
func TestADirectAddressIsStillDialedWhileEveryRelayIsRemembered(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	dialLoopback.Store(true)
	defer dialLoopback.Store(false)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	ln.Close()
	am := startAbsentMesh(t, ctx, relayServers(t, 2), []string{addr}, nil)
	am.remember(t, 0)
	before := am.upgrades(0)
	if ln, err = net.Listen("tcp", addr); err != nil {
		t.Fatal(err)
	}
	answerDirect(t, ctx, am.peers[0], ln)
	r := am.dial(t, 0, "goat2")
	if r["t"] != "ready" || r["path"] != "pen-path v1 direct lan" {
		t.Fatalf("answer %v, want ready on the direct path", r)
	}
	for i, n := range am.upgrades(0) {
		if n != before[i] {
			t.Fatalf("relay %d was dialed %d times while remembered", i+1, n-before[i])
		}
	}
}

// Member pushes, joins and code join meetings dial whatever the memory holds, and their 4404s are never remembered.
func TestPushesJoinsAndMeetingsNeitherReadNorWriteTheOfflineMemory(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{"", ""}, nil)
	url := am.relays[0].URL
	retries := DialRetries
	DialRetries = []time.Duration{time.Millisecond, time.Millisecond}
	defer func() { DialRetries = retries }()
	others := []struct {
		name  string
		opens int
		run   func(i int) error
	}{
		{"push", 1, func(i int) error {
			if r := am.d.push(ctx, am.member(t, i), 10*time.Second); r != "offline" {
				t.Fatalf("push answered %q, want offline", r)
			}
			return &relay.CloseError{Code: 4404}
		}},
		{"join by invite", 3, func(i int) error {
			joiner, err := ident.Generate(nil)
			if err != nil {
				t.Fatal(err)
			}
			_, err = Join(ctx, shortDir(t), joiner, mesh.Token{SignPub: am.peers[i].SignPub, NoisePub: am.peers[i].NoisePub, Secret: make([]byte, 16), Relays: []string{url}}, "late")
			return err
		}},
		{"account session", 1, func(i int) error {
			_, err := OpenAny(ctx, []string{url}, am.peers[i].NodeID(), func(relay.Conn) (*session.Secure, error) { return nil, nil })
			return err
		}},
		{"code join meeting", 1, func(i int) error {
			c, err := relay.Dial(ctx, url, am.peers[i].NodeID())
			if err != nil {
				return err
			}
			defer c.Close(1000)
			_, err = c.Recv(ctx)
			return err
		}},
	}
	// They write nothing: after two of each, the first two service dials to member 1 still go out.
	for _, o := range others {
		for range 2 {
			n := am.upgrades(1)[0]
			if err := o.run(1); err == nil {
				t.Fatalf("%s reached an absent member", o.name)
			}
			if got := am.upgrades(1)[0] - n; got != o.opens {
				t.Fatalf("%s opened %d sockets, want %d", o.name, got, o.opens)
			}
		}
	}
	am.remember(t, 1)
	// They read nothing: with member 0 remembered each still dials, and leaves the memory as it was.
	am.remember(t, 0)
	for _, o := range others {
		n := am.upgrades(0)[0]
		if err := o.run(0); err == nil {
			t.Fatalf("%s reached an absent member", o.name)
		}
		if got := am.upgrades(0)[0] - n; got != o.opens {
			t.Fatalf("%s opened %d sockets while the member was remembered, want %d", o.name, got, o.opens)
		}
	}
	n := am.upgrades(0)[0]
	am.offlineDial(t, 0, "goat2")
	if got := am.upgrades(0)[0]; got != n {
		t.Fatalf("the other dials ended the memory: %d new sockets", got-n)
	}
}

// Ten virtual minutes of a host with one member offline: Raft at several paces (its own side asks an unreachable peer
// about every 4 s), and every 15 s one stream for everything else, which never costs a socket of its own.
func TestTenMinutesOfHostDialsToOneOfflineMember(t *testing.T) {
	for _, pace := range []time.Duration{500 * time.Millisecond, 3 * time.Second, 4 * time.Second} {
		t.Run("Raft every "+pace.String(), func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			am := startAbsentMesh(t, ctx, relayServers(t, 3), []string{""}, nil)
			const span = 10 * time.Minute
			raft, others := 0, 0
			for at := time.Duration(0); at < span; at += pace {
				am.offlineDial(t, 0, "goat2-raft")
				raft++
				if at >= time.Duration(others)*15*time.Second {
					am.offlineDial(t, 0, "goat2")
					others++
				}
				am.clk.advance(pace)
			}
			got := am.upgrades(0)
			t.Logf("10 virtual minutes, %d Raft and %d other dials to one offline member: %v relay upgrades", raft, others, got)
			// One per second at most, and the two answers it takes to remember.
			most := min(raft, int(span/time.Second)) + 2
			for r, n := range got {
				if n > most {
					t.Errorf("relay %d upgraded %d sockets in 10 minutes, want at most %d", r+1, n, most)
				}
			}
		})
	}
}

// shown is whether the node shows member i online, and how many snapshots it has published so far.
func (am *absentMesh) shown(i int) (online bool, published uint64) {
	am.d.mu.Lock()
	defer am.d.mu.Unlock()
	return am.d.seen[ident.B64.EncodeToString(am.peers[i].SignPub)].Online, am.d.snapGen
}

// expectShown fails unless the node shows member i as online says after publishing exactly changes snapshots since.
func (am *absentMesh) expectShown(t *testing.T, i int, online bool, since, changes uint64, what string) {
	t.Helper()
	got, published := am.shown(i)
	if got != online || published-since != changes {
		t.Fatalf("%s: the member is shown online=%v after %d published changes, want online=%v after %d", what, got, published-since, online, changes)
	}
}

// visit opens one session from absent member i, as its own push does when it comes back.
func (am *absentMesh) visit(t *testing.T, ctx context.Context, i int) {
	t.Helper()
	sec, err := openMember(ctx, []string{am.relays[0].URL}, am.peers[i], am.d.NodeID(), am.id.NoisePub, session.Payload{V: 1, Stream: "service", Name: "nosvc"})
	if err != nil {
		t.Fatal(err)
	}
	defer sec.Close(1000)
	waitFor(t, 5*time.Second, "the member's session did not show it online", func() bool { online, _ := am.shown(i); return online })
}

// answerUplink connects absent member i to every relay and answers every session, until stop.
func (am *absentMesh) answerUplink(t *testing.T, ctx context.Context, i int) (stop func()) {
	t.Helper()
	uctx, cancel := context.WithCancel(ctx)
	peer := am.peers[i]
	var wg sync.WaitGroup
	for _, rs := range am.relays {
		u := relay.NewUplink(rs.URL, peer)
		wg.Go(func() { _ = u.Run(uctx) })
		wg.Go(func() {
			for {
				c, err := u.Accept(uctx)
				if err != nil {
					return
				}
				go func() {
					_, _ = session.Respond(uctx, c, peer, peer.NodeID(), func(byte, []byte, session.Payload) ([]byte, error) { return nil, nil })
				}()
			}
		})
		if err := rs.WaitOnline(ctx, peer.NodeID()); err != nil {
			t.Fatal(err)
		}
	}
	return func() {
		cancel()
		wg.Wait()
		waitFor(t, 5*time.Second, "a relay still lists the member", func() bool {
			return !slices.ContainsFunc(am.relays, func(rs *relaytest.Server) bool { return rs.Online(peer.NodeID()) })
		})
	}
}

// A member that went away is noticed by the host's own dials: the second 4404 in a row on every relay shows it
// offline, published once however often the host asks again, and its next session publishes that it is back.
func TestAMemberThatWentAwayIsShownOfflineByTheHostsDialsAndOnlineWhenItReturns(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 2), []string{""}, nil)
	am.visit(t, ctx, 0)
	_, n := am.shown(0)
	am.offlineDial(t, 0, "goat2")
	am.expectShown(t, 0, true, n, 0, "after one 4404")
	am.offlineDial(t, 0, "goat2-raft")
	am.expectShown(t, 0, false, n, 1, "after two 4404 in a row")
	for range 4 {
		am.offlineDial(t, 0, "goat2")
		am.clk.advance(4 * time.Second)
	}
	am.expectShown(t, 0, false, n, 1, "after four more dials")
	am.visit(t, ctx, 0)
	am.expectShown(t, 0, true, n, 2, "after the member's next session")
	am.offlineDial(t, 0, "goat2")
	am.expectShown(t, 0, true, n, 2, "after one 4404 following its return")
}

// A member that the host's dials found gone counts as behind again: the next renewal pushes to it, which finds it when
// its own push on return did not get through.
func TestAMemberFoundGoneByADialGetsTheNextRenewalsPush(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 2), []string{""}, nil)
	am.visit(t, ctx, 0)
	node := am.peers[0].NodeID()
	current := am.d.recordSet()
	am.d.pushed.note(node, current, "taken")
	behind := func() bool {
		return slices.ContainsFunc(am.d.pushed.behind(am.d.view().SortedMembers(), current), func(m mesh.Member) bool { return m.NodeID == node })
	}
	am.offlineDial(t, 0, "goat2")
	if behind() {
		t.Fatal("one 4404 made a current member count as behind")
	}
	am.offlineDial(t, 0, "goat2")
	if !behind() {
		t.Fatal("a member that went away still counts as current")
	}
}

// A stream that opens shows the member online too: it may be back although its own push to this node failed.
func TestAStreamThatOpensShowsTheMemberOnline(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{""}, nil)
	am.visit(t, ctx, 0)
	for range 2 {
		am.offlineDial(t, 0, "goat2")
	}
	_, n := am.shown(0)
	defer am.answerUplink(t, ctx, 0)()
	am.clk.advance(5 * time.Second)
	if r := am.dial(t, 0, "goat2"); r["t"] != "ready" {
		t.Fatalf("answer %v, want ready", r)
	}
	am.expectShown(t, 0, true, n, 1, "after a stream opened")
}

// A live member whose uplink is swapped is missing on its relays for a moment, once per swap: it stays online.
func TestALiveMemberWhoseUplinkIsSwappedStaysOnline(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 2), []string{""}, nil)
	am.visit(t, ctx, 0)
	_, n := am.shown(0)
	for range 3 {
		am.offlineDial(t, 0, "goat2")
		stop := am.answerUplink(t, ctx, 0)
		if r := am.dial(t, 0, "goat2"); r["t"] != "ready" {
			t.Fatalf("answer %v, want ready", r)
		}
		stop()
	}
	am.expectShown(t, 0, true, n, 0, "after three swaps")
}

// A relay that cannot be reached says nothing about the member, whatever the others answer.
func TestAnUnreachableRelayKeepsAMemberShownOnline(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 2), []string{""}, nil)
	am.visit(t, ctx, 0)
	am.relays[1].Close()
	waitFor(t, 5*time.Second, "the uplink to the closed relay stayed up", func() bool { return am.d.relayStates()[1].Uplink != "up" })
	_, n := am.shown(0)
	for range 4 {
		am.offlineDial(t, 0, "goat2")
	}
	am.expectShown(t, 0, true, n, 0, "after four dials with one relay gone")
}

// pendingDirect is a direct address that accepts connections and leaves them unanswered: a dial to it stays open until
// the test closes the connection it takes from conns.
func pendingDirect(t *testing.T) (addr string, conns chan net.Conn) {
	t.Helper()
	dialLoopback.Store(true)
	t.Cleanup(func() { dialLoopback.Store(false) })
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	conns = make(chan net.Conn, 16)
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			conns <- c
		}
	}()
	return ln.Addr().String(), conns
}

// openDial starts one op service.dial to absent member i on a socket of its own and returns once a relay was dialed.
func (am *absentMesh) openDial(t *testing.T, i int) net.Conn {
	t.Helper()
	before := am.upgrades(i)[0]
	c, err := net.Dial("unix", SocketPath(am.st))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	if _, err := c.Write([]byte(dialLine(am.member(t, i), "goat2"))); err != nil {
		t.Fatal(err)
	}
	waitFor(t, 5*time.Second, "the relay was not dialed", func() bool { return am.upgrades(i)[0] > before })
	return c
}

// wantOffline reads the dial's answer from c.
func wantOffline(t *testing.T, c net.Conn) {
	t.Helper()
	c.SetReadDeadline(time.Now().Add(10 * time.Second))
	var r map[string]string
	if err := json.NewDecoder(c).Decode(&r); err != nil || r["error"] != "absent-a is offline" {
		t.Fatalf("answer %v (%v), want offline", r, err)
	}
}

// The relays answer at once while a direct address keeps the dial open. A push that reaches the member meanwhile is
// newer than their 4404s: the dial that fails afterwards must not show the member offline.
func TestAMemberSeenDuringADialIsNotShownOfflineByIt(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	addr, conns := pendingDirect(t)
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{addr}, nil)
	am.visit(t, ctx, 0)
	_, n := am.shown(0)
	for range 2 {
		c := am.openDial(t, 0)
		direct := <-conns
		am.d.markSeen(am.peers[0].NoisePub, true, "")
		direct.Close()
		wantOffline(t, c)
	}
	am.expectShown(t, 0, true, n, 0, "after dials during which the member was seen")
}

// A program that gives a dial up ends it before the direct address had its time: nothing was found out.
func TestADialTheProgramGaveUpDoesNotShowTheMemberOffline(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	addr, conns := pendingDirect(t)
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{addr}, nil)
	am.visit(t, ctx, 0)
	_, n := am.shown(0)
	c := am.openDial(t, 0)
	(<-conns).Close()
	wantOffline(t, c)
	c = am.openDial(t, 0)
	defer (<-conns).Close()
	// The relay's second answer is in once a dial beside it is held back.
	waitFor(t, 5*time.Second, "the relay's second answer did not arrive", func() bool {
		before := am.upgrades(0)[0]
		dctx, stop := context.WithCancel(ctx)
		defer stop()
		off := am.d.startOfflineDial(am.member(t, 0), "goat2", "", am.d.relayPlan())
		defer off.End()
		_, _, _, _ = openServiceRelaysOnly(pathrace.WithOfflineDial(dctx, off), am.d.relayPlan().mesh(), am.id, am.member(t, 0), "goat2")
		return am.upgrades(0)[0] == before
	})
	c.Close()
	waitFor(t, 5*time.Second, "the dial did not end", func() bool { return len(am.d.dialSlots) == 0 })
	am.expectShown(t, 0, true, n, 0, "after a dial the program gave up")
}

// The memory never answers for the view: a revoked member and a wrong Noise key are refused, remembered or not.
func TestARememberedMemberIsStillCheckedAgainstTheView(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am := startAbsentMesh(t, ctx, relayServers(t, 1), []string{"", ""}, nil)
	am.remember(t, 0)
	m := am.member(t, 0)
	wrong := m
	wrong.NoisePub = am.member(t, 1).NoisePub
	if dc := serviceDial(t, am.node, dialLine(wrong, "goat2"), nil); dc.reply["t"] != "refused" {
		t.Fatalf("a remembered member asked for with another key: answer %v, want refused", dc.reply)
	}
	if _, err := am.d.revoke(ctx, m.SignPub, false); err != nil {
		t.Fatal(err)
	}
	// The revoke cleared the memory; remember the member again behind the view's back.
	for range 2 {
		off := am.d.startOfflineDial(m, "goat2", "", am.d.relayPlan())
		_, _, _, _ = openServicePathFallback(pathrace.WithOfflineDial(ctx, off), am.d.relayPlan().mesh(), nil, am.id, m, "goat2")
		off.End()
	}
	n := am.upgrades(0)[0]
	if dc := serviceDial(t, am.node, dialLine(m, "goat2"), nil); dc.reply["t"] != "refused" {
		t.Fatalf("a revoked member: answer %v, want refused", dc.reply)
	}
	if got := am.upgrades(0)[0]; got != n {
		t.Fatalf("a revoked member was dialed %d times", got-n)
	}
}

// Interfaces that say nothing about the network (loopback, link-local, no carrier, another order) are no change of it.
func TestOnlyUsableAddressesNameTheNetwork(t *testing.T) {
	en0 := IfaceAddr{Name: "en0", Addr: netip.MustParseAddr("192.168.7.2")}
	vpn := IfaceAddr{Name: "utun4", Addr: netip.MustParseAddr("100.100.1.2"), PointToPoint: true}
	base := networkBasis([]IfaceAddr{en0, vpn})
	noise := []IfaceAddr{vpn, en0,
		{Name: "lo0", Addr: netip.MustParseAddr("127.0.0.1"), Loopback: true},
		{Name: "awdl0", Addr: netip.MustParseAddr("fe80::1")},
		{Name: "en7", Addr: netip.MustParseAddr("10.0.0.9"), NoCarrier: true}}
	if got := networkBasis(noise); got != base {
		t.Fatalf("network %q, want %q", got, base)
	}
	for _, other := range [][]IfaceAddr{{en0}, {vpn}, {en0, vpn, {Name: "en8", Addr: netip.MustParseAddr("10.0.0.9")}}} {
		if networkBasis(other) == base {
			t.Fatalf("%v reads as the same network", other)
		}
	}
}
