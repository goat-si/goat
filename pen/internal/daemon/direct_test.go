package daemon

import (
	"bytes"
	"context"
	"crypto/rand"
	"errors"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"net"
	"net/http"
	"net/http/httptest"
	"net/http/httputil"
	"net/url"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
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
	n := startWith(t, ctx, rs, st, func(o *Options) { o.DirectListen = "127.0.0.1:0" })
	if n.d.DirectAddr() == "" {
		t.Fatal("the direct listener did not start")
	}
	return n
}

func directURL(n *node) string { return "ws://" + n.d.DirectAddr() }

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

// At most DirectMaxPending sockets wait for the node's answer; one more is refused before the upgrade, and a slot
// comes back when a pending socket closes.
func TestDirectListenerCapsPendingSockets(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	url := directURL(a) + "/v1/client/" + a.d.NodeID()
	var held []*websocket.Conn
	for range relay.DirectMaxPending {
		ws, _, err := websocket.Dial(ctx, url, nil)
		if err != nil {
			t.Fatal(err)
		}
		held = append(held, ws)
	}
	if _, res, err := websocket.Dial(ctx, url, nil); err == nil || res == nil || res.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("socket %d: %v (%v), want HTTP 429", relay.DirectMaxPending+1, err, res)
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
	time.Sleep(DirectHeadStart + 200*time.Millisecond)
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
	old := DirectHeadStart
	DirectHeadStart = time.Hour
	defer func() { DirectHeadStart = old }()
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
	old := DirectHeadStart
	DirectHeadStart = time.Hour // only the direct path's failure can let the relay in
	defer func() { DirectHeadStart = old }()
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
	if d := time.Since(start); d < DirectHeadStart {
		t.Fatalf("the relay won after %v, before the direct head start of %v", d, DirectHeadStart)
	}
	echoes(t, ctx, sec)
}
