package daemon

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"net"
	"net/http"
	"net/http/httptest"
	"net/http/httputil"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// directFounder founds a mesh on a node whose direct listener runs on loopback.
func directFounder(t *testing.T, ctx context.Context, rs *relaytest.Server, name string) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, name)
	if _, err := mesh.Found(st, id, name, 1); err != nil {
		t.Fatal(err)
	}
	n := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.InterfaceAddrs = noInterfaces
	})
	if n.d.DirectAddr() == "" {
		t.Fatal("the direct listener did not start")
	}
	return n
}

// noInterfaces keeps a test node's addrs record free of this machine's real (tailnet) addresses.
func noInterfaces() []IfaceAddr { return nil }

func directURL(n *node) string { return "ws://" + n.d.DirectAddr() }

// directPort is the port n's direct listener serves on. A node without one fails the test, never with a panic that
// ends the whole test binary (#5579).
func directPort(t *testing.T, n *node) uint16 {
	t.Helper()
	ap, err := netip.ParseAddrPort(n.d.DirectAddr())
	if err != nil {
		t.Fatalf("direct listener %q: %v", n.d.DirectAddr(), err)
	}
	return ap.Port()
}

// skipWildcardListenOnWindows skips a test that binds a real wildcard direct listener. Windows is relay only
// (docs/design/pen-lan-off.md rule 3): the daemon refuses that listener there (TestWindowsLANRefusalCarriesItsCode),
// and forcing it would open a LAN socket and a firewall prompt.
func skipWildcardListenOnWindows(t *testing.T) {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("binds a real wildcard direct listener; Windows is relay only (docs/design/pen-lan-off.md rule 3)")
	}
}

// A member reaches a node's direct listener with the same handshake and streams as through a relay, and the node
// counts those bytes under "direct", never under a relay.
func TestDirectListenerCarriesAMemberSessionAndCountsItAsDirect(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")

	sec, used, err := OpenTCPVia(ctx, []string{directURL(a)}, b.id, memberNamed(t, b, "a"), echoServer(t))
	if err != nil {
		t.Fatal(err)
	}
	if used != directURL(a) {
		t.Fatalf("session went over %q, want the direct listener", used)
	}
	src := make([]byte, 1<<20)
	rand.Read(src)
	var got bytes.Buffer
	if err := stream.Splice(ctx, sec, bytes.NewReader(src), &got, nil); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got.Bytes(), src) {
		t.Fatal("echoed bytes differ")
	}
	var tr *MemberTraffic
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
		for _, m := range a.ls(t).Members {
			if m.Name == "b" && m.Traffic24h != nil && m.Traffic24h.In == uint64(len(src)) && m.Traffic24h.Out == uint64(len(src)) {
				tr = m.Traffic24h
			}
		}
		if tr != nil {
			break
		}
	}
	if tr == nil {
		t.Fatalf("a never counted b's %d bytes each way", len(src))
	}
	if len(tr.Relays) != 1 || tr.Relays[0].URL != relay.DirectLabel {
		t.Fatalf("a counted b's bytes under %+v, want only %q", tr.Relays, relay.DirectLabel)
	}
}

// Admission is the Noise layer's, as on a relay: a key that is not a member is closed 4401 before message 2.
func TestDirectListenerClosesANonMember4401(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	stranger, _ := ident.Generate(nil)
	_, err := OpenTCP(ctx, []string{directURL(a)}, stranger, a.ls(t).Members[0].Member, 22)
	if relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("got %v, want 4401", err)
	}
}

// The listener serves this node's client path only, answers pings, and holds a client to the relay's rule before the
// node answers: one first message of at most 4096 bytes (a larger one passes the read limit: 1009).
func TestDirectListenerServesOnlyThisNodeAndKeepsTheRelaysFirstMessageRule(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	other, _ := ident.Generate(nil)
	res, err := http.Get("http://" + a.d.DirectAddr() + "/v1/client/" + other.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
	if res.StatusCode != http.StatusNotFound {
		t.Fatalf("another node's path answered %d, want 404", res.StatusCode)
	}

	dial := func() *websocket.Conn {
		t.Helper()
		ws, _, err := websocket.Dial(ctx, directURL(a)+"/v1/client/"+a.d.NodeID(), nil)
		if err != nil {
			t.Fatal(err)
		}
		return ws
	}
	ws := dial()
	if err := ws.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if typ, p, err := ws.Read(ctx); err != nil || typ != websocket.MessageText || string(p) != "pong" {
		t.Fatalf("ping answered %v %q %v, want pong", typ, p, err)
	}
	if err := ws.Write(ctx, websocket.MessageBinary, make([]byte, relay.DirectFirstMessage+1)); err != nil {
		t.Fatal(err)
	}
	if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusMessageTooBig {
		t.Fatalf("an oversized first message got %v, want close 1009", err)
	}
}

// At most DirectMaxPendingPerAddr sockets from one address wait for the node's answer (DirectMaxPending in all); one
// more is refused before the upgrade, and a slot comes back when a pending socket closes.
func TestDirectListenerCapsPendingSockets(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	url := directURL(a) + "/v1/client/" + a.d.NodeID()
	var held []*websocket.Conn
	for range relay.DirectMaxPendingPerAddr {
		ws, _, err := websocket.Dial(ctx, url, nil)
		if err != nil {
			t.Fatal(err)
		}
		held = append(held, ws)
	}
	if _, res, err := websocket.Dial(ctx, url, nil); err == nil || res == nil || res.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("socket %d: %v (%v), want HTTP 429", relay.DirectMaxPendingPerAddr+1, err, res)
	}
	held[0].Close(websocket.StatusNormalClosure, "")
	var err error
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
		var ws *websocket.Conn
		if ws, _, err = websocket.Dial(ctx, url, nil); err == nil {
			ws.Close(websocket.StatusNormalClosure, "")
			break
		}
	}
	if err != nil {
		t.Fatalf("no slot came back after a pending socket closed: %v", err)
	}
	for _, ws := range held[1:] {
		ws.Close(websocket.StatusNormalClosure, "")
	}
}

// Stopping the node closes a connection that is still sending its HTTP request.
func TestDirectListenerClosesAHalfSentRequestWhenTheNodeStops(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	c, err := net.Dial("tcp", a.d.DirectAddr())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	c.Write([]byte("GET /v1/client/" + a.d.NodeID() + " HTTP/1.1\r\nHost: x\r\n"))
	time.Sleep(50 * time.Millisecond)
	a.d.Stop()
	err = <-a.done
	a.done <- err // the cleanup waits for it too
	c.SetReadDeadline(time.Now().Add(2 * time.Second))
	_, err = c.Read(make([]byte, 1))
	var ne net.Error
	if err == nil || errors.As(err, &ne) && ne.Timeout() {
		t.Fatalf("the half-sent request's connection is still open after the node stopped (read %v)", err)
	}
}

// tcpPaths opens a tcp stream from b to a's echo port over direct candidates and relays, and returns the path that
// won and every traced event per path.
func tcpPaths(t *testing.T, ctx context.Context, b *node, a mesh.Member, port int, direct, relays []string) (*session.Secure, string, map[string][]string) {
	t.Helper()
	var mu sync.Mutex
	events := map[string][]string{}
	tctx := relay.WithTrace(ctx, func(event, u string, _ time.Duration) {
		mu.Lock()
		events[u] = append(events[u], event)
		mu.Unlock()
	})
	noise, err := ident.DecodeKey(a.NoisePub)
	if err != nil {
		t.Fatal(err)
	}
	sec, used, err := openMemberPathsVia(tctx, direct, relays, b.id, a.NodeID, noise, session.Payload{V: 1, Stream: "tcp", Port: port})
	if err != nil {
		t.Fatal(err)
	}
	mu.Lock()
	defer mu.Unlock()
	out := map[string][]string{}
	for k, v := range events {
		out[k] = append([]string(nil), v...)
	}
	return sec, used, out
}

func echoes(t *testing.T, ctx context.Context, sec *session.Secure) {
	t.Helper()
	src := []byte("over whichever path won")
	var got bytes.Buffer
	if err := stream.Splice(ctx, sec, bytes.NewReader(src), &got, nil); err != nil || !bytes.Equal(got.Bytes(), src) {
		t.Fatalf("echo %q %v", got.Bytes(), err)
	}
}

// A live direct path wins inside its head start, and the relays are never dialed: the relay is reached through a
// counting front used only by this race (b's own mesh syncs use the relay itself), checked after the head start.
func TestPathRaceTakesTheDirectPathAndNeverDialsTheRelay(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	var dials atomic.Int32
	front := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		dials.Add(1)
		rs.Handler().ServeHTTP(w, r)
	}))
	defer front.Close()
	sec, used, _ := tcpPaths(t, ctx, b, memberNamed(t, b, "a"), echoServer(t), []string{directURL(a)}, []string{front.URL})
	if used != relay.DirectLabel {
		t.Fatalf("won by %q, want %q", used, relay.DirectLabel)
	}
	echoes(t, ctx, sec)
	time.Sleep(DirectHeadStart() + 200*time.Millisecond)
	if n := dials.Load(); n != 0 {
		t.Fatalf("the relay was dialed %d times; a direct answer within the head start keeps it out", n)
	}
}

// A URL given both as a direct candidate and as a relay races once, as a direct candidate, so its failure alone does
// not end the head start while another direct candidate is still pending.
func TestPathRaceCountsAURLInBothListsOnce(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	ln, _ := net.Listen("tcp", "127.0.0.1:0")
	dead := "ws://" + ln.Addr().String()
	ln.Close()
	// The live direct path answers late: held until the dead URL (listed twice) has failed.
	slow := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		time.Sleep(300 * time.Millisecond)
		httputil.NewSingleHostReverseProxy(&url.URL{Scheme: "http", Host: a.d.DirectAddr()}).ServeHTTP(w, r)
	}))
	defer slow.Close()
	defer setDirectHeadStart(time.Hour)()
	_, used, _ := tcpPaths(t, ctx, b, memberNamed(t, b, "a"), echoServer(t), []string{dead, "ws" + slow.URL[len("http"):]}, []string{dead, rs.URL})
	if used != relay.DirectLabel {
		t.Fatalf("won by %q; the relay joined before the second direct candidate had failed", used)
	}
}

// A direct candidate that refuses the connection fails fast, and the relays join at once and win.
func TestPathRaceFallsBackToTheRelayWhenTheDirectPathIsDead(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	ln, _ := net.Listen("tcp", "127.0.0.1:0")
	dead := "ws://" + ln.Addr().String()
	ln.Close()
	defer setDirectHeadStart(time.Hour)() // only the direct path's failure can let the relay in
	sec, used, _ := tcpPaths(t, ctx, b, memberNamed(t, b, "a"), echoServer(t), []string{dead}, []string{rs.URL})
	if used != rs.URL {
		t.Fatalf("won by %q, want the relay", used)
	}
	echoes(t, ctx, sec)
}

// A direct candidate that never answers holds the relays back only for the head start.
func TestPathRaceLetsTheRelayInAfterTheHeadStart(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	silent, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer silent.Close()
	go func() {
		for {
			c, err := silent.Accept()
			if err != nil {
				return
			}
			defer c.Close() // accepts and says nothing
		}
	}()
	start := time.Now()
	sec, used, _ := tcpPaths(t, ctx, b, memberNamed(t, b, "a"), echoServer(t), []string{"ws://" + silent.Addr().String()}, []string{rs.URL})
	if used != rs.URL {
		t.Fatalf("won by %q, want the relay", used)
	}
	if d := time.Since(start); d < DirectHeadStart() {
		t.Fatalf("the relay won after %v, before the direct head start of %v", d, DirectHeadStart())
	}
	echoes(t, ctx, sec)
}

// A member that publishes its direct address in its addrs record is reached there by an ordinary OpenTCPVia: the
// relay is never dialed and both sides count the bytes as direct.
func TestAMemberIsReachedOnItsPublishedAddressWithoutTheRelay(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	dialLoopback.Store(true)
	defer dialLoopback.Store(false)
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces // this machine's own tailnet addresses stay out of the test
	})
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	var am mesh.Member
	for deadline := time.Now().Add(5 * time.Second); ; time.Sleep(20 * time.Millisecond) {
		am = memberNamed(t, b, "a")
		if len(am.Addrs) == 1 && am.Addrs[0] == a.d.DirectAddr() {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("b sees a's addrs %v, want [%s]", am.Addrs, a.d.DirectAddr())
		}
	}
	var dials atomic.Int32
	front := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		dials.Add(1)
		rs.Handler().ServeHTTP(w, r)
	}))
	defer front.Close()
	sec, used, err := OpenTCPVia(ctx, []string{front.URL}, b.id, am, echoServer(t))
	if err != nil {
		t.Fatal(err)
	}
	if used != relay.DirectLabel {
		t.Fatalf("won by %q, want %q", used, relay.DirectLabel)
	}
	echoes(t, ctx, sec)
	time.Sleep(DirectHeadStart() + 200*time.Millisecond)
	if n := dials.Load(); n != 0 {
		t.Fatalf("the relay was dialed %d times", n)
	}
	// a signed its addrs once: a second check with nothing changed signs nothing.
	before := a.d.mesh().Len()
	a.d.checkAddrs(ctx)
	if after := a.d.mesh().Len(); after != before {
		t.Fatalf("an unchanged address list signed a new record (%d -> %d records)", before, after)
	}
}

// The addrs record takes Tailscale addresses and the configured ones, never a LAN or link-local address that changes
// with the network (owner decision 2026-11-30), each with the listener's port.
func TestStableAddrsKeepsTailscaleAndConfiguredAddressesOnly(t *testing.T) {
	skipWildcardListenOnWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "[::]:0"
		o.DirectAddrs = []string{"192.168.7.7"}
		o.InterfaceAddrs = fakeInterfaces
	})
	_, port, _ := net.SplitHostPort(a.d.DirectAddr())
	// Not wwan0 (shared range, not Tailscale), utun7 (another VPN's MTU) or utun8 (Tailscale's MTU but no Tailscale
	// IPv6 address beside it).
	want := []string{"100.100.1.1:" + port, "100.64.0.7:" + port, "192.168.7.7:" + port, "[fd7a:115c:a1e0::1]:" + port}
	if got := a.d.stableAddrs(); !slices.Equal(got, want) {
		t.Fatalf("stable addrs %v, want %v", got, want)
	}
}

// fakeInterfaces is a machine with a LAN address, a Tailscale interface, a non-Tailscale interface in the shared
// 100.64.0.0/10 range, Tailscale's IPv6 range and a link-local address.
func fakeInterfaces() []IfaceAddr {
	a := netip.MustParseAddr
	return []IfaceAddr{
		{Name: "en0", MTU: 1500, Addr: a("192.168.1.5")}, {Name: "tailscale0", MTU: 1280, Addr: a("100.64.0.7")},
		{Name: "wwan0", MTU: 1500, Addr: a("100.70.1.1")}, {Name: "utun7", MTU: 1420, Addr: a("100.80.2.2")},
		{Name: "utun4", MTU: 1280, Addr: a("fd7a:115c:a1e0::1")}, {Name: "utun4", MTU: 1280, Addr: a("100.100.1.1")},
		{Name: "utun8", MTU: 1280, Addr: a("100.90.3.3")}, {Name: "en0", MTU: 1500, Addr: a("fe80::1")},
		{Name: "en0", MTU: 1500, Addr: a("10.0.0.2")},
	}
}

// A listener bound to one IP publishes that IP only: it serves no other.
func TestStableAddrsOfABoundListenerAreItsOwnIPOnly(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectAddrs = []string{"192.168.7.7", "127.0.0.1"}
		o.InterfaceAddrs = fakeInterfaces
	})
	if got, want := a.d.stableAddrs(), []string{a.d.DirectAddr()}; !slices.Equal(got, want) {
		t.Fatalf("stable addrs %v, want %v", got, want)
	}
}

// A node whose last signed addrs record the lineage's share evicted (the view no longer shows it) does not sign the
// unchanged list again: it compares with the list it recorded when it signed.
func TestAddrsAreNotSignedAgainAfterTheShareEvictedTheRecord(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	found, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	free, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	listen := free.Addr().String()
	free.Close()
	// Signed before, then evicted: the record is gone from the set, the recorded list stays.
	// Its record had counter 2 (the found is 1); the view shows no addrs record at all.
	if err := st.WriteJSON(addrsFile, signedAddrs{Mesh: found.MeshID, Addrs: []string{listen}, N: 2, Key: ident.B64.EncodeToString(id.SignPub)}, 0o600); err != nil {
		t.Fatal(err)
	}
	before := 0
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = listen
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
	if a.d.DirectAddr() != listen {
		t.Fatalf("listening on %q, want %q", a.d.DirectAddr(), listen)
	}
	before = a.d.mesh().Len()
	for range 3 {
		a.d.checkAddrs(ctx)
	}
	if after := a.d.mesh().Len(); after != before {
		t.Fatalf("an unchanged list was signed again after its record was gone (%d -> %d records)", before, after)
	}
	if self := memberNamed(t, a, "a"); len(self.Addrs) != 0 {
		t.Fatalf("view shows addrs %v; the test needs the record absent", self.Addrs)
	}
}

// Only addresses that lead to the member are dialed: never loopback, link-local, multicast or unspecified.
func TestDirectURLsSkipAddressesThatLeadBackToThisNode(t *testing.T) {
	m := mesh.Member{Addrs: []string{"127.0.0.1:1", "[::1]:1", "[fe80::1]:1", "0.0.0.0:1", "224.0.0.1:1", "169.254.1.1:1",
		"100.64.0.7:47021", "[fd7a:115c:a1e0::1]:47021", "192.168.1.5:47021"}}
	want := []string{"ws://100.64.0.7:47021", "ws://[fd7a:115c:a1e0::1]:47021", "ws://192.168.1.5:47021"}
	if got := directURLs(m); !slices.Equal(got, want) {
		t.Fatalf("direct candidates %v, want %v", got, want)
	}
}

// A direct candidate that answers with a redirect is not followed: the published address is the only place a direct
// dial sends a request, and the relay wins.
func TestPathRaceFollowsNoRedirectFromADirectCandidate(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	var hits atomic.Int32
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { hits.Add(1) }))
	defer target.Close()
	redirect := httptest.NewServer(http.RedirectHandler(target.URL+"/internal", http.StatusFound))
	defer redirect.Close()
	_, used, _ := tcpPaths(t, ctx, b, memberNamed(t, b, "a"), echoServer(t), []string{"ws" + redirect.URL[len("http"):]}, []string{rs.URL})
	if used != rs.URL {
		t.Fatalf("won by %q, want the relay", used)
	}
	if n := hits.Load(); n != 0 {
		t.Fatalf("the redirect was followed: the other host got %d requests", n)
	}
}

// A direct candidate that closes 4401 before message 2 is that candidate's failure: it may be a stale address or
// another host, so the relay still races and wins.
func TestPathRaceTreatsADirectRefusalAsThatCandidatesFailure(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	refuser := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		ws.Read(r.Context())
		ws.Close(websocket.StatusCode(wire.CodeNotAdmitted), "")
	}))
	defer refuser.Close()
	_, used, _ := tcpPaths(t, ctx, b, memberNamed(t, b, "a"), echoServer(t), []string{"ws" + refuser.URL[len("http"):]}, []string{rs.URL})
	if used != rs.URL {
		t.Fatalf("won by %q, want the relay", used)
	}
}

// Only a relay's close can be the race's answer: when every path fails, a direct candidate's 4401 (unauthenticated) is
// never returned, since a caller reads a refusal as the node's own (a push counts it as taken, and leave trusts that).
func TestARaceNeverAnswersWithADirectCandidatesClose(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	refuser := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		ws.Read(r.Context())
		ws.Close(websocket.StatusCode(wire.CodeNotAdmitted), "")
	}))
	defer refuser.Close()
	ln, _ := net.Listen("tcp", "127.0.0.1:0")
	deadRelay := "http://" + ln.Addr().String()
	ln.Close()
	am := memberNamed(t, b, "a")
	noise, err := ident.DecodeKey(am.NoisePub)
	if err != nil {
		t.Fatal(err)
	}
	direct := []string{"ws" + refuser.URL[len("http"):]}
	for _, relays := range [][]string{{deadRelay}, nil} {
		_, _, err := openMemberPathsVia(ctx, direct, relays, b.id, am.NodeID, noise, session.Payload{V: 1, Stream: "mesh"})
		if err == nil || nodeRefused(err) {
			t.Fatalf("relays %v: race answered %v; a direct close must never be the node's refusal", relays, err)
		}
	}
}

// A list signed in another mesh does not count in this one: a node that joined a new mesh publishes its addresses there.
func TestAddrsAreSignedInANewMeshEvenWhenTheListIsUnchanged(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	free, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	listen := free.Addr().String()
	free.Close()
	if err := st.WriteJSON(addrsFile, signedAddrs{Mesh: "an-earlier-mesh", Addrs: []string{listen}, Key: ident.B64.EncodeToString(id.SignPub)}, 0o600); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = listen
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
	for deadline := time.Now().Add(5 * time.Second); ; time.Sleep(20 * time.Millisecond) {
		if self := memberNamed(t, a, "a"); slices.Equal(self.Addrs, []string{listen}) {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("the node never published %s in its new mesh", listen)
		}
	}
}

// A list whose addrs.json write failed is still remembered: the file keeps the list signed before it, and the
// next checks compare with what was signed, so they do not sign the same list again.
func TestAddrsAreNotSignedAgainWhenTheirFileKeepsAnOlderList(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	found, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
	for deadline := time.Now().Add(5 * time.Second); len(memberNamed(t, a, "a").Addrs) == 0; time.Sleep(20 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("the node never published its address")
		}
	}
	// The node records the list right after signing it: wait for that write, so this test's write comes last.
	for deadline := time.Now().Add(5 * time.Second); ; time.Sleep(20 * time.Millisecond) {
		var f signedAddrs
		if ok, _ := st.ReadJSON(addrsFile, &f); ok && slices.Equal(f.Addrs, []string{a.d.DirectAddr()}) {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("the node never recorded the list it signed")
		}
	}
	// What a failed write leaves, then a restart: the file still holds the list signed before this one, and nothing is
	// in memory; the view's record is what shows the list was signed.
	if err := st.WriteJSON(addrsFile, signedAddrs{Mesh: found.MeshID, Addrs: []string{"127.0.0.1:1"}, N: 1, Key: ident.B64.EncodeToString(id.SignPub)}, 0o600); err != nil {
		t.Fatal(err)
	}
	a.d.addrsMu.Lock()
	a.d.addrsSigned, a.d.addrsOnFile = nil, false
	a.d.addrsMu.Unlock()
	before := a.d.mesh().Len()
	for range 3 {
		a.d.checkAddrs(ctx)
	}
	if after := a.d.mesh().Len(); after != before {
		t.Fatalf("the same list was signed again because the file held an older one (%d -> %d records)", before, after)
	}
}

// A 4401 close injected on a direct path after message 2 verified (close codes travel outside Noise, and a direct socket
// is plain ws) is never the member's refusal: a push does not report it refused, which leave would count as taken.
func TestAForgedCloseOnADirectPathIsNeverARefusal(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	dialLoopback.Store(true)
	defer dialLoopback.Store(false)
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	// On the path: passes the handshake both ways, then answers the client's key confirmation with a forged 4401.
	mitm := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		cws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		nws, _, err := websocket.Dial(r.Context(), directURL(a)+r.URL.Path, nil)
		if err != nil {
			cws.CloseNow()
			return
		}
		defer nws.CloseNow()
		_, m1, err := cws.Read(r.Context())
		if err != nil || nws.Write(r.Context(), websocket.MessageBinary, m1) != nil {
			return
		}
		_, m2, err := nws.Read(r.Context())
		if err != nil || cws.Write(r.Context(), websocket.MessageBinary, m2) != nil {
			return
		}
		cws.Read(r.Context()) // the key confirmation
		cws.Close(websocket.StatusCode(wire.CodeNotAdmitted), "")
	}))
	defer mitm.Close()
	am := memberNamed(t, b, "a")
	am.Addrs = []string{mitm.Listener.Addr().String()}
	if got := b.d.push(ctx, am, 10*time.Second); got == "refused" || got == "taken" {
		t.Fatalf("push over a path that forged 4401 reported %q", got)
	}
}

// A failed addrs.json write is retried at the next check.
func TestTheSignedAddrsAreWrittenOnceTheFileCanBe(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	found, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	// A directory with something in it where the file goes: writes fail (an empty one would just be replaced).
	if err := os.Mkdir(st.Path(addrsFile), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(st.Path(addrsFile), "x"), nil, 0o600); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
	for deadline := time.Now().Add(5 * time.Second); len(memberNamed(t, a, "a").Addrs) == 0; time.Sleep(20 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("the node never published its address")
		}
	}
	// The check holds addrsMu until it has tried the file: take it, so the first write has failed before this goes on.
	a.d.addrsMu.Lock()
	onFile := a.d.addrsOnFile
	a.d.addrsMu.Unlock()
	if onFile {
		t.Fatal("the first write did not fail; the test needs it to")
	}
	if err := os.RemoveAll(st.Path(addrsFile)); err != nil {
		t.Fatal(err)
	}
	a.d.checkAddrs(ctx)
	var f signedAddrs
	if ok, err := st.ReadJSON(addrsFile, &f); !ok || err != nil || f.Mesh != found.MeshID || !slices.Equal(f.Addrs, []string{a.d.DirectAddr()}) {
		t.Fatalf("addrs.json %+v (%v, %v) after the retry, want mesh %s and [%s]", f, ok, err, found.MeshID, a.d.DirectAddr())
	}
}

// The view is what a node published: a saved list that is older than the view (a restart after a failed recording)
// cannot keep a node from publishing an address it moved back to.
func TestAddrsFollowTheViewWhenTheSavedListIsStale(t *testing.T) {
	skipWildcardListenOnWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	found, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	var tsAddr atomic.Pointer[netip.Addr]
	x, y := netip.MustParseAddr("100.64.0.7"), netip.MustParseAddr("100.64.0.8")
	tsAddr.Store(&x)
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "[::]:0"
		o.InterfaceAddrs = func() []IfaceAddr { return []IfaceAddr{{Name: "tailscale0", MTU: 1280, Addr: *tsAddr.Load()}} }
	})
	_, port, _ := net.SplitHostPort(a.d.DirectAddr())
	published := func() []string { return memberNamed(t, a, "a").Addrs }
	waitFor := func(want string) {
		t.Helper()
		for deadline := time.Now().Add(5 * time.Second); !slices.Equal(published(), []string{want}); time.Sleep(20 * time.Millisecond) {
			if time.Now().After(deadline) {
				t.Fatalf("published %v, want [%s]", published(), want)
			}
		}
	}
	waitFor("100.64.0.7:" + port)
	tsAddr.Store(&y)
	settledNow(a)
	a.d.checkAddrs(ctx)
	waitFor("100.64.0.8:" + port)
	// A restart after the recording of Y failed: the file still says X and nothing is in memory.
	a.d.addrsMu.Lock()
	a.d.addrsSigned, a.d.addrsOnFile = nil, false
	err = st.WriteJSON(addrsFile, signedAddrs{Mesh: found.MeshID, Addrs: []string{"100.64.0.7:" + port}, N: 2, Key: ident.B64.EncodeToString(id.SignPub)}, 0o600)
	a.d.addrsMu.Unlock()
	if err != nil {
		t.Fatal(err)
	}
	tsAddr.Store(&x)
	settledNow(a)
	a.d.checkAddrs(ctx)
	waitFor("100.64.0.7:" + port)
}

// What a node published is its newest addrs record, by signer counter: the view's, or the recorded one when the share
// evicted newer ones from the view; an empty record (a withdrawal) counts as published.
func TestAddrsPublishedIsTheNewestRecord(t *testing.T) {
	for _, c := range []struct {
		name  string
		view  mesh.Member
		rec   signedAddrs
		ok    bool
		addrs []string
		n     uint64
	}{
		{"none anywhere", mesh.Member{}, signedAddrs{}, false, nil, 0},
		{"view only", mesh.Member{Addrs: []string{"x"}, AddrsN: 3}, signedAddrs{}, false, []string{"x"}, 3},
		{"newest evicted, an older one kept", mesh.Member{Addrs: []string{"x"}, AddrsN: 3}, signedAddrs{Addrs: []string{"y"}, N: 5}, true, []string{"y"}, 5},
		{"all evicted", mesh.Member{}, signedAddrs{Addrs: []string{"y"}, N: 5}, true, []string{"y"}, 5},
		{"saved list older than the view", mesh.Member{Addrs: []string{"x"}, AddrsN: 6}, signedAddrs{Addrs: []string{"y"}, N: 5}, true, []string{"x"}, 6},
		{"withdrawal newer than the saved list", mesh.Member{AddrsN: 6}, signedAddrs{Addrs: []string{"y"}, N: 5}, true, nil, 6},
	} {
		addrs, n := addrsPublished(c.view, c.rec, c.ok)
		if !slices.Equal(addrs, c.addrs) || n != c.n {
			t.Errorf("%s: published %v (n %d), want %v (n %d)", c.name, addrs, n, c.addrs, c.n)
		}
	}
}

// A node that withdrew its addresses and restarted with an older saved list publishes again when the address returns:
// the withdrawal is the newer record.
func TestAddrsArePublishedAgainAfterAWithdrawal(t *testing.T) {
	skipWildcardListenOnWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	found, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	x := netip.MustParseAddr("100.64.0.7")
	var up atomic.Bool
	up.Store(true)
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "[::]:0"
		o.InterfaceAddrs = func() []IfaceAddr {
			if !up.Load() {
				return nil
			}
			return []IfaceAddr{{Name: "tailscale0", MTU: 1280, Addr: x}}
		}
	})
	_, port, _ := net.SplitHostPort(a.d.DirectAddr())
	self := func() mesh.Member { return memberNamed(t, a, "a") }
	for deadline := time.Now().Add(5 * time.Second); len(self().Addrs) == 0; time.Sleep(20 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("never published")
		}
	}
	first := self().AddrsN
	up.Store(false)
	settledNow(a)
	a.d.checkAddrs(ctx)
	if m := self(); len(m.Addrs) != 0 || m.AddrsN <= first {
		t.Fatalf("after the withdrawal the view shows %v (n %d), want an empty record newer than %d", m.Addrs, m.AddrsN, first)
	}
	// A restart after the withdrawal's recording failed: the file still holds the first record.
	a.d.addrsMu.Lock()
	a.d.addrsSigned, a.d.addrsOnFile = nil, false
	err = st.WriteJSON(addrsFile, signedAddrs{Mesh: found.MeshID, Addrs: []string{"100.64.0.7:" + port}, N: first, Key: ident.B64.EncodeToString(id.SignPub)}, 0o600)
	a.d.addrsMu.Unlock()
	if err != nil {
		t.Fatal(err)
	}
	up.Store(true)
	settledNow(a)
	a.d.checkAddrs(ctx)
	if m := self(); !slices.Equal(m.Addrs, []string{"100.64.0.7:" + port}) {
		t.Fatalf("after the address returned the view shows %v, want it published again", m.Addrs)
	}
}

// A list saved by another key in the same mesh (a leave and a rejoin with a new identity) does not count for this one.
func TestAddrsSavedByAnotherKeyDoNotCount(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	found, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	free, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	listen := free.Addr().String()
	free.Close()
	other, _ := ident.Generate(nil)
	if err := st.WriteJSON(addrsFile, signedAddrs{Mesh: found.MeshID, Addrs: []string{listen}, N: 9, Key: ident.B64.EncodeToString(other.SignPub)}, 0o600); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = listen
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
	for deadline := time.Now().Add(5 * time.Second); !slices.Equal(memberNamed(t, a, "a").Addrs, []string{listen}); time.Sleep(20 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("this key never published %s; another key's saved list held it back", listen)
		}
	}
}

func TestZeroRelayDaemonStartsCleanlyAndCommunicatesDirectly(t *testing.T) {
	dialLoopback.Store(true)
	t.Cleanup(func() { dialLoopback.Store(false) })
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	stA := shortDir(t)
	idA := identity(t, stA, "", "a")
	storeA, err := mesh.FoundWithOwner(stA, idA, "a", "Alice", 1000)
	if err != nil {
		t.Fatal(err)
	}

	stB := shortDir(t)
	idB := identity(t, stB, "", "b")
	nonce := make([]byte, 16)
	nonce[0] = 7
	cardB, err := mesh.MakeCard(idB, storeA.MeshID, idA.NodeID(), ident.B64.EncodeToString(nonce), "b")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := storeA.Append(idA, mesh.TypeAdmit, 1001, mesh.Fields{Card: cardB}); err != nil {
		t.Fatal(err)
	}
	storeB, err := mesh.FromJoin(stB, storeA.MeshID, storeA.Records())
	if err != nil {
		t.Fatal(err)
	}
	if err := storeB.Save(); err != nil {
		t.Fatal(err)
	}

	startDirectOnly := func(st *state.Store) *Daemon {
		ready := make(chan struct{})
		d, err := New(Options{
			Store:          st,
			Logf:           t.Logf,
			HostKeyGlob:    "none",
			KnownHosts:     "none",
			SSHUser:        "none",
			DirectListen:   "127.0.0.1:0",
			DirectAddrs:    []string{"127.0.0.1"},
			InterfaceAddrs: noInterfaces,
			Ready:          func() { close(ready) },
		})
		if err != nil {
			t.Fatalf("New zero-relay daemon: %v", err)
		}
		done := make(chan error, 1)
		go func() { done <- d.Run(ctx) }()
		<-ready
		t.Cleanup(func() {
			d.Stop()
			if err := <-done; err != nil && !errors.Is(err, context.Canceled) {
				t.Errorf("daemon stop: %v", err)
			}
		})
		return d
	}

	dA := startDirectOnly(stA)
	dB := startDirectOnly(stB)

	var st Status
	if err := Call(stA, Request{Op: "status"}, &st); err != nil {
		t.Fatalf("status on zero-relay daemon: %v", err)
	}
	if st.Relay != "" || len(st.Relays) != 0 {
		t.Fatalf("zero-relay status relays = %q / %+v, want empty", st.Relay, st.Relays)
	}
	var ls LsReply
	if err := Call(stA, Request{Op: "ls"}, &ls); err != nil {
		t.Fatalf("ls on zero-relay daemon: %v", err)
	}
	if ls.Relay != "" || !ls.Locked {
		t.Fatalf("zero-relay ls: relay=%q locked=%v, want empty and true", ls.Relay, ls.Locked)
	}

	// Invite without any relay returns a clean error instead of panicking.
	var inv InviteReply
	if err := Call(stA, Request{Op: "invite"}, &inv); err == nil {
		t.Fatal("invite with zero relays succeeded, want clean error")
	}

	// Wait for dA to publish its direct address, merge into dB, then verify direct TCP stream with nil relays.
	var addrA string
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
		if m, ok := dA.view().MemberByNodeID(idA.NodeID()); ok && len(m.Addrs) > 0 {
			addrA = m.Addrs[0]
			break
		}
	}
	if addrA == "" {
		t.Fatal("zero-relay daemon never published its direct address")
	}
	if _, err := dB.mesh().Merge(dA.mesh().Records()); err != nil {
		t.Fatal(err)
	}
	dB.viewChanged()
	memberA, ok := dB.view().MemberByNodeID(idA.NodeID())
	if !ok {
		t.Fatal("member a not found in b's view")
	}
	sec, used, err := OpenTCPVia(ctx, nil, idB, memberA, echoServer(t))
	if err != nil {
		t.Fatalf("OpenTCPVia with zero relays failed: %v", err)
	}
	defer sec.Close(wire.CodeNormal)
	if used != relay.DirectLabel {
		t.Fatalf("zero-relay direct stream used %q, want %q", used, relay.DirectLabel)
	}
	payload := []byte("hello zero-relay tailscale mode")
	var got bytes.Buffer
	if err := stream.Splice(ctx, sec, bytes.NewReader(payload), &got, nil); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got.Bytes(), payload) {
		t.Fatalf("echoed %q, want %q", got.Bytes(), payload)
	}
}

func TestReconnectKeepsUplinksWhenConfigMissingAndClearsOnExplicitEmptyConfig(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	a := founder(t, ctx, rs, "a", nil)
	if err := os.Remove(a.st.Path("config.json")); err != nil {
		t.Fatal(err)
	}

	// Missing config.json must not wipe the running daemon's relays on reconnect.
	var st Status
	if err := Call(a.st, Request{Op: "reconnect"}, &st); err != nil {
		t.Fatalf("reconnect with missing config.json: %v", err)
	}
	if st.Relay != rs.URL || len(st.Relays) != 1 || st.Relays[0].URL != rs.URL {
		t.Fatalf("reconnect with missing config.json dropped relays: %+v", st)
	}

	// Explicit config.json with an empty relay list clears uplinks cleanly.
	if err := a.st.SaveConfig(state.Config{Name: "a"}); err != nil {
		t.Fatal(err)
	}
	if err := Call(a.st, Request{Op: "reconnect"}, &st); err != nil {
		t.Fatalf("reconnect with explicit empty relays: %v", err)
	}
	if st.Relay != "" || len(st.Relays) != 0 {
		t.Fatalf("reconnect with explicit empty relays kept uplinks: %+v", st)
	}
}

func TestDirectNodeEndpoint(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	res, err := http.Get("http://" + a.d.DirectAddr() + "/v1/node")
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		t.Fatalf("status %d", res.StatusCode)
	}
	if got := res.Header.Get("Content-Type"); got != "application/json" {
		t.Fatalf("content type %q", got)
	}
	var got struct {
		Node     string `json:"node"`
		NoisePub string `json:"noisePub"`
	}
	if err := json.NewDecoder(res.Body).Decode(&got); err != nil {
		t.Fatal(err)
	}
	if got.Node != a.d.NodeID() || got.NoisePub != ident.B64.EncodeToString(a.id.NoisePub) {
		t.Fatalf("unexpected node response: %+v", got)
	}
}
