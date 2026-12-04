package mobile

import (
	"bytes"
	"context"
	"crypto/rand"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// fakeDualNode answers on both a direct listener and a cloud relay for the same node identity.
func fakeDualNode(t *testing.T, ctx context.Context, rs *relaytest.Server, secret []byte) (node *ident.Identity, directAddr string) {
	t.Helper()
	var err error
	node, err = ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	psk, err := session.ServicePSK(secret, node.NodeID(), node.NoisePub, "goat2")
	if err != nil {
		t.Fatal(err)
	}
	inviteID := session.ServiceInviteID(secret)
	var mu sync.Mutex
	var paired []byte

	handleConn := func(conn relay.Conn) {
		sec, err := session.Respond(ctx, conn, node, node.NodeID(), func(kind byte, remote []byte, p session.Payload) ([]byte, error) {
			mu.Lock()
			defer mu.Unlock()
			switch {
			case kind == session.KindJoin && p.Stream == "service-pair" && p.Invite == inviteID && p.Name == "goat2":
				paired = append([]byte(nil), remote...)
				return psk, nil
			case kind == session.KindSession && p.Stream == "service" && bytes.Equal(remote, paired):
				return nil, nil
			}
			return nil, &relay.CloseError{Code: wire.CodeNotAdmitted}
		})
		if err != nil {
			return
		}
		r, w := io.Pipe()
		stream.Splice(ctx, sec, r, w, w.Close) // echo
	}

	// Cloud relay uplink.
	up := relay.NewUplink(rs.URL, node)
	go up.Run(ctx)
	if err := rs.WaitOnline(ctx, node.NodeID()); err != nil {
		t.Fatal(err)
	}
	go func() {
		for {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			go handleConn(conn)
		}
	}()

	// Direct LAN/overlay listener on loopback (enabled via allowLoopbackDirect in tests).
	accept := make(chan relay.Conn, 16)
	ds := &relay.DirectServer{NodeID: node.NodeID(), Accept: accept, Ctx: ctx}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() {
		srv.Close()
		ln.Close()
	})
	go func() {
		for {
			select {
			case <-ctx.Done():
				return
			case conn := <-accept:
				go handleConn(conn)
			}
		}
	}()

	return node, ln.Addr().String()
}

func TestDirectAddressValidationAndCanonicalization(t *testing.T) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	nid := id.NodeID()
	pub := ident.B64.EncodeToString(id.NoisePub)

	// Valid RFC1918, IPv6 ULA, overlay CGNAT 100.64.0.0/10, overlay IPv6 fd7a:115c:a1e0::/48,
	// ws:// and wss:// forms, plus duplicates and blank lines.
	validRaw := strings.Join([]string{
		"",
		"  10.0.0.5:47021  ",
		"172.16.1.2:47021",
		"192.168.1.10:47021",
		"ws://192.168.1.10:47021", // duplicate of above
		"wss://100.64.1.2:47021",
		"[fd00::1]:47021",
		"[fd7a:115c:a1e0::1]:47021",
		"ws://[fd7a:115c:a1e0::1]:47021", // duplicate
	}, "\n")
	node, err := NewNodeWithDirect(nid, pub, validRaw, "")
	if err != nil {
		t.Fatalf("valid direct addrs rejected: %v", err)
	}
	wantLines := []string{
		"ws://10.0.0.5:47021",
		"ws://172.16.1.2:47021",
		"ws://192.168.1.10:47021",
		"wss://100.64.1.2:47021",
		"ws://[fd00::1]:47021",
		"ws://[fd7a:115c:a1e0::1]:47021",
	}
	if got := node.DirectAddrs(); got != strings.Join(wantLines, "\n") {
		t.Fatalf("DirectAddrs() =\n%s\nwant:\n%s", got, strings.Join(wantLines, "\n"))
	}

	// Clearing direct addrs when no relays are configured is refused.
	if err := node.SetDirectAddrs(""); err == nil {
		t.Fatal("clearing direct addrs with zero relays succeeded, want error")
	}

	// Dynamic update with SetDirectAddrs works and caps candidates at maxDirectCandidates (16).
	var many []string
	for i := 1; i <= 25; i++ {
		many = append(many, fmt.Sprintf("192.168.1.%d:47021", i))
	}
	if err := node.SetDirectAddrs(strings.Join(many, "\n")); err != nil {
		t.Fatalf("SetDirectAddrs(25): %v", err)
	}
	if got := strings.Split(node.DirectAddrs(), "\n"); len(got) != maxDirectCandidates {
		t.Fatalf("got %d candidates, want cap %d", len(got), maxDirectCandidates)
	}

	// Empty direct + empty relays is rejected.
	if _, err := NewNodeWithDirect(nid, pub, "\n  \n", "  "); err == nil {
		t.Fatal("node with neither direct nor relay was accepted")
	}

	// Invalid / non-LAN/non-overlay endpoints must be rejected (loopback hook is off).
	rejected := []string{
		"198.51.100.9:47021",
		"[2001:db8::1]:47021",
		"8.8.8.8:47021",
		"127.0.0.1:47021",
		"[::1]:47021",
		"[::ffff:127.0.0.1]:47021",
		"0.0.0.0:47021",
		"[::]:47021",
		"169.254.1.1:47021",
		"[fe80::1]:47021",
		"[fe80::1%en0]:47021",
		"224.0.0.1:47021",
		"[ff02::1]:47021",
		"192.168.1.10:0",
		"http://192.168.1.10:47021",
		"ws://192.168.1.10:47021/path",
		"ws://192.168.1.10:47021?x=1",
		"not-an-ip:47021",
	}
	for _, bad := range rejected {
		if _, err := NewNodeWithDirect(nid, pub, bad, "https://relay.example"); err == nil {
			t.Errorf("direct address %q was accepted, want rejection", bad)
		}
	}
}

func TestMobileDirectWinsOverCloudRelayAndNeverDialsRelay(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)

	nid, directAddr := fakeDualNode(t, ctx, rs, secret)
	var relayDials atomic.Int32
	front := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		relayDials.Add(1)
		rs.Handler().ServeHTTP(w, r)
	}))
	defer front.Close()

	node, err := NewNodeWithDirect(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), directAddr, front.URL)
	if err != nil {
		t.Fatal(err)
	}
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}

	s, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	if s.Path() != relay.DirectLabel {
		t.Fatalf("pair Path() = %q, want %q", s.Path(), relay.DirectLabel)
	}
	roundTrip(t, s, "paired-direct")
	s.Close()

	d, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	if d.Path() != relay.DirectLabel {
		t.Fatalf("dial Path() = %q, want %q", d.Path(), relay.DirectLabel)
	}
	roundTrip(t, d, "dial-direct")
	d.Close()

	time.Sleep(pathrace.DirectHeadStart() + 100*time.Millisecond)
	if n := relayDials.Load(); n != 0 {
		t.Fatalf("cloud relay was dialed %d times when direct succeeded within head-start", n)
	}
}

func TestMobileFallsBackToCloudRelayWhenDirectUnreachableOrBlackholed(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)

	nid, _ := fakeNode(t, ctx, rs, secret)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}

	// Dead / refused direct address -> falls back immediately to cloud relay.
	deadLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	deadAddr := deadLn.Addr().String()
	deadLn.Close()

	node, err := NewNodeWithDirect(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), deadAddr, rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	s, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	if s.Path() != rs.URL {
		t.Fatalf("dead direct fallback Path() = %q, want %q", s.Path(), rs.URL)
	}
	roundTrip(t, s, "fallback-refused")
	s.Close()

	// Blackholed direct listener (accepts TCP and stays silent) -> falls back after head-start.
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
			go func(conn net.Conn) {
				<-ctx.Done()
				conn.Close()
			}(c)
		}
	}()
	defer pathrace.SetDirectHeadStart(50 * time.Millisecond)()
	if err := node.SetDirectAddrs(silent.Addr().String()); err != nil {
		t.Fatal(err)
	}
	d, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	if d.Path() != rs.URL {
		t.Fatalf("blackholed direct fallback Path() = %q, want %q", d.Path(), rs.URL)
	}
	roundTrip(t, d, "fallback-blackhole")
	d.Close()
}

func TestMobileFallsBackToCloudRelayOnDirectPathError(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)

	nid, directAddr := fakeDualNode(t, ctx, rs, secret)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, err := NewNodeWithDirect(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), directAddr, rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	// Pair first so phone is admitted on both direct and relay.
	p, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	p.Close()

	// Force the winning direct connection to fail Confirm(), producing *pathrace.DirectPathError.
	var tripped atomic.Bool
	hook := func(c relay.Conn) {
		if tripped.CompareAndSwap(false, true) {
			c.Close(wire.CodeNormal)
		}
	}
	afterHandshakeHook.Store(&hook)
	defer afterHandshakeHook.Store(nil)

	d, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatalf("Dial did not fall back after DirectPathError: %v", err)
	}
	if !tripped.Load() {
		t.Fatal("DirectPathError hook was never triggered")
	}
	if d.Path() != rs.URL {
		t.Fatalf("fallback Path() = %q, want cloud relay %q", d.Path(), rs.URL)
	}
	roundTrip(t, d, "after-direct-path-error")
	d.Close()
}

func TestMobilePathRaceZeroGoroutineLeaks(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.SetDirectHeadStart(40 * time.Millisecond)()

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)

	nid, directAddr := fakeDualNode(t, ctx, rs, secret)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, err := NewNodeWithDirect(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), directAddr, rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	p, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	p.Close()

	deadLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	deadAddr := deadLn.Addr().String()
	deadLn.Close()

	// Warm up runtime and capture baseline goroutine count.
	runtime.GC()
	time.Sleep(50 * time.Millisecond)
	base := runtime.NumGoroutine()

	for i := range 10 {
		if i%2 == 0 {
			// The previous round's relay win would start the relay together with the live direct path (pathrace's
			// relay-winner rule), and on loopback either may answer first; this test is about leaks, so each live
			// round starts from no remembered relay win and the direct path keeps its head start.
			pathrace.ForgetRelayWinners()
			if err := node.SetDirectAddrs(directAddr); err != nil {
				t.Fatal(err)
			}
		} else {
			if err := node.SetDirectAddrs(deadAddr); err != nil {
				t.Fatal(err)
			}
		}
		d, err := Dial(phone, node, "goat2", 10000)
		if err != nil {
			t.Fatalf("round %d: %v", i, err)
		}
		wantPath := relay.DirectLabel
		if i%2 == 1 {
			wantPath = rs.URL
		}
		if d.Path() != wantPath {
			d.Close()
			t.Fatalf("round %d: Path() = %q, want %q", i, d.Path(), wantPath)
		}
		roundTrip(t, d, fmt.Sprintf("round-%d", i))
		d.Close()
	}

	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		runtime.GC()
		if runtime.NumGoroutine() <= base+1 {
			return
		}
		time.Sleep(25 * time.Millisecond)
	}
	t.Fatalf("goroutine leak detected: got %d, baseline %d", runtime.NumGoroutine(), base)
}
