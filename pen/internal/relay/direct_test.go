package relay

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const directTestNode = "aaaaaaaaaaaaaaaaaaaaaaaaaa"

// directStand runs a DirectServer on loopback the way the daemon does and returns it, its client URL and the sessions
// it hands over.
func directStand(t *testing.T, ctx context.Context) (*DirectServer, string, chan Conn) {
	t.Helper()
	accept := make(chan Conn, 64)
	ds := &DirectServer{NodeID: directTestNode, Accept: accept, Ctx: ctx, Logf: t.Logf}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() { srv.Close() })
	return ds, "ws://" + ln.Addr().String() + "/v1/client/" + directTestNode, accept
}

func waitCounts(t *testing.T, ds *DirectServer, pending, active int) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
		if p, a := ds.Counts(); p == pending && a == active {
			return
		}
	}
	p, a := ds.Counts()
	t.Fatalf("counts pending %d active %d, want %d %d", p, a, pending, active)
}

// open dials one session, sends its first message and returns both ends once the node side has it.
func open(t *testing.T, ctx context.Context, url string, accept chan Conn) (*websocket.Conn, Conn) {
	t.Helper()
	ws, _, err := websocket.Dial(ctx, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := ws.Write(ctx, websocket.MessageBinary, []byte("m1")); err != nil {
		t.Fatal(err)
	}
	select {
	case c := <-accept:
		if p, err := c.Recv(ctx); err != nil || string(p) != "m1" {
			t.Fatalf("node read %q %v", p, err)
		}
		return ws, c
	case <-time.After(5 * time.Second):
		t.Fatal("no session handed over")
	}
	return nil, nil
}

// At most DirectMaxSessions sessions are answered; the node's answer on one more closes it 4429, and every slot comes
// back whichever side closes.
func TestDirectCapsAnsweredSessionsAndGivesEverySlotBack(t *testing.T) {
	// The contract's numbers ("Direct listener"); a change here is a contract change.
	if DirectMaxSessions != 512 || DirectMaxPending != 64 || DirectMaxPendingPerAddr != 32 || DirectMaxPerAddr != 544 || DirectMaxConns != 1024 || DirectHandshakeBurst != 64 || DirectGlobalHandshakeBurst != 256 || DirectFirstMessage != 4096 {
		t.Fatal("the direct listener's caps differ from the contract")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, accept := directStand(t, ctx)
	type pair struct {
		ws *websocket.Conn
		c  Conn
	}
	var live []pair
	for range DirectMaxSessions {
		ws, c := open(t, ctx, url, accept)
		if err := c.Send([]byte("m2")); err != nil {
			t.Fatal(err)
		}
		if _, p, err := ws.Read(ctx); err != nil || string(p) != "m2" {
			t.Fatalf("client read %q %v", p, err)
		}
		// The daemon authenticates a member's confirmed session, which gives its handshake token back (direct_rate_test).
		c.(interface{ Authenticated() }).Authenticated()
		live = append(live, pair{ws, c})
	}
	waitCounts(t, ds, 0, DirectMaxSessions)
	ws, c := open(t, ctx, url, accept)
	if err := c.Send([]byte("m2")); CodeOf(err) != wire.CodeCaps {
		t.Fatalf("answer %d: %v, want 4429", DirectMaxSessions+1, err)
	}
	if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeCaps) {
		t.Fatalf("client of the refused answer got %v, want close 4429", err)
	}
	waitCounts(t, ds, 0, DirectMaxSessions)
	// Half closed by the node, half by the client.
	for i, l := range live {
		if i%2 == 0 {
			l.c.Close(wire.CodeNormal)
			go l.ws.Read(ctx)
		} else {
			l.ws.Close(websocket.StatusNormalClosure, "")
		}
	}
	waitCounts(t, ds, 0, 0)
}

// The node's Close gives the slot back at once even when the client never answers the close handshake.
func TestDirectCloseDoesNotWaitForThePeer(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, accept := directStand(t, ctx)
	_, c := open(t, ctx, url, accept) // the client never reads again
	start := time.Now()
	c.Close(wire.CodeNotAdmitted)
	if d := time.Since(start); d > 100*time.Millisecond {
		t.Fatalf("Close took %v", d)
	}
	if p, a := ds.Counts(); p != 0 || a != 0 {
		t.Fatalf("after Close: pending %d active %d, want 0 0", p, a)
	}
}

// What the client sent before it closed stays readable, then its close code.
func TestDirectKeepsTheClientsLastMessagesAfterItCloses(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	_, url, accept := directStand(t, ctx)
	ws, c := open(t, ctx, url, accept)
	if err := c.Send([]byte("m2")); err != nil {
		t.Fatal(err)
	}
	ws.Read(ctx)
	ws.Write(ctx, websocket.MessageBinary, []byte("last"))
	ws.Close(websocket.StatusNormalClosure, "")
	if p, err := c.Recv(ctx); err != nil || string(p) != "last" {
		t.Fatalf("node read %q %v, want the client's last message", p, err)
	}
	if _, err := c.Recv(ctx); CodeOf(err) != wire.CodeNormal {
		t.Fatalf("then %v, want close 1000", err)
	}
}

// An empty binary message closes the session 4400 (no Noise message is empty), and a first message over 4096 bytes
// passes the read limit and closes the socket 1009.
func TestDirectRefusesEmptyAndOversizedFirstMessages(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, _ := directStand(t, ctx)
	ws, _, err := websocket.Dial(ctx, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	ws.Write(ctx, websocket.MessageBinary, nil)
	if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeCrypto) {
		t.Fatalf("empty message: %v, want close 4400", err)
	}
	ws, _, err = websocket.Dial(ctx, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	ws.Write(ctx, websocket.MessageBinary, make([]byte, DirectFirstMessage+1))
	if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusMessageTooBig {
		t.Fatalf("oversized first message: %v, want close 1009", err)
	}
	waitCounts(t, ds, 0, 0)
}

// TCP connections are capped per address from accept, upgraded or not.
func TestDirectCapsConnectionsPerAddressBeforeAnyRequest(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	_, url, _ := directStand(t, ctx)
	addr := url[len("ws://"):]
	addr = addr[:len(addr)-len("/v1/client/"+directTestNode)]
	var held []net.Conn
	defer func() {
		for _, c := range held {
			c.Close()
		}
	}()
	for range DirectMaxPerAddr {
		c, err := net.Dial("tcp", addr)
		if err != nil {
			t.Fatal(err)
		}
		held = append(held, c)
	}
	// Each held connection is accepted before the next dial is checked.
	time.Sleep(100 * time.Millisecond)
	c, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	c.SetReadDeadline(time.Now().Add(5 * time.Second))
	if _, err := c.Read(make([]byte, 1)); err == nil || errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("connection %d: read %v, want it closed at accept", DirectMaxPerAddr+1, err)
	}
	var ne net.Error
	if errors.As(err, &ne) && ne.Timeout() {
		t.Fatalf("connection %d stayed open", DirectMaxPerAddr+1)
	}
	res, err := http.Get("http://" + addr + "/healthz")
	if err == nil {
		res.Body.Close()
		t.Fatal("a request past the address cap was served")
	}
}

// Ending the server's context closes its sockets.
func TestDirectSocketsEndWithTheServer(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	ds, url, accept := directStand(t, ctx)
	ws, c := open(t, ctx, url, accept)
	c.Send([]byte("m2"))
	ws.Read(context.Background())
	cancel()
	rctx, rcancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer rcancel()
	if _, _, err := ws.Read(rctx); err == nil || errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("client read %v after the server ended, want its socket closed", err)
	}
	waitCounts(t, ds, 0, 0)
}

func TestDirectAddrKeyDropsTheZone(t *testing.T) {
	if a, b := addrKey("[fe80::1%en0]:5"), addrKey("[fe80::2%en1]:6"); a != b || a != "fe80::/64" {
		t.Fatalf("got %q and %q, want both fe80::/64", a, b)
	}
}

// A session the node never answers closes 4408 after DirectPendingTimeout and gives its slot back (run under -race:
// the timer's callback and the handler share the session).
func TestDirectUnansweredSessionExpires(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, accept := directStand(t, ctx)
	ws, _ := open(t, ctx, url, accept)
	rctx, rcancel := context.WithTimeout(ctx, DirectPendingTimeout+5*time.Second)
	defer rcancel()
	if _, _, err := ws.Read(rctx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeTimeout) {
		t.Fatalf("unanswered session: %v, want close 4408", err)
	}
	waitCounts(t, ds, 0, 0)
}

// The node's close cuts the TCP connection of a client that never finishes the close handshake within
// DirectCloseWait, so it no longer counts against the listener's caps.
func TestDirectCloseCutsASilentClientsConnection(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	accept := make(chan Conn, 4)
	ds := &DirectServer{NodeID: directTestNode, Accept: accept, Ctx: ctx, Logf: t.Logf}
	tcp, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ln := ds.Listen(tcp)
	srv := ds.Server()
	go srv.Serve(ln)
	defer srv.Close()
	// A client that upgrades by hand, sends its first message and then never reads: no WebSocket library answers
	// the close handshake for it.
	raw, err := net.Dial("tcp", tcp.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer raw.Close()
	fmt.Fprintf(raw, "GET /v1/client/%s HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"+
		"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n", directTestNode)
	br := bufio.NewReader(raw)
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			t.Fatal(err)
		}
		if line == "\r\n" {
			break
		}
	}
	// One masked binary frame "m1" (mask 0).
	raw.Write([]byte{0x82, 0x82, 0, 0, 0, 0, 'm', '1'})
	var c Conn
	select {
	case c = <-accept:
	case <-time.After(5 * time.Second):
		t.Fatal("no session handed over")
	}
	c.Close(wire.CodeNotAdmitted)
	dl := ln.(*directListener)
	for deadline := time.Now().Add(DirectCloseWait + 3*time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
		dl.mu.Lock()
		n := dl.total
		dl.mu.Unlock()
		if n == 0 {
			return
		}
	}
	t.Fatalf("the silent client's TCP connection still counts %v after the close", DirectCloseWait+3*time.Second)
}

// Wait also waits for a socket between its upgrade and its registration: the HTTP server no longer tracks it there.
func TestDirectWaitWaitsForAnUpgradeInFlight(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	accept := make(chan Conn, 4)
	ds := &DirectServer{NodeID: directTestNode, Accept: accept, Ctx: ctx, Logf: t.Logf}
	paused, resume := make(chan struct{}), make(chan struct{})
	release := sync.OnceFunc(func() { close(resume) })
	t.Cleanup(release)
	ds.upgraded = func() {
		close(paused)
		<-resume
	}
	tcp, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ln := ds.Listen(tcp)
	srv := ds.Server()
	go srv.Serve(ln)
	defer srv.Close()
	dialed := make(chan error, 1)
	go func() {
		_, _, err := websocket.Dial(ctx, "ws://"+tcp.Addr().String()+"/v1/client/"+directTestNode, nil)
		dialed <- err
	}()
	select {
	case <-paused:
	case err := <-dialed:
		if err != nil {
			t.Fatalf("the dial failed before the upgrade paused: %v", err)
		}
		// The 101 goes out before the hook runs, so a dial may finish first; the pause still comes.
		select {
		case <-paused:
		case <-time.After(5 * time.Second):
			t.Fatal("the upgrade never reached the pause")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the upgrade never reached the pause")
	}
	cancel()
	srv.Close()
	waited := make(chan struct{})
	go func() {
		ds.Wait()
		close(waited)
	}()
	select {
	case <-waited:
		t.Fatal("Wait returned while an upgraded socket was not registered yet")
	case <-time.After(200 * time.Millisecond):
	}
	release()
	select {
	case <-waited:
	case <-time.After(DirectCloseWait + 3*time.Second):
		t.Fatal("Wait did not return after the upgrade was cleaned up")
	}
	dl := ln.(*directListener)
	dl.mu.Lock()
	open := dl.total
	dl.mu.Unlock()
	if p, a := ds.Counts(); p != 0 || a != 0 || open != 0 {
		t.Fatalf("after Wait: pending %d active %d tcp %d, want 0 0 0", p, a, open)
	}
}

// A refused socket is not counted while the refusal is logged and answered: a log that blocks never holds up Wait.
func TestDirectWaitDoesNotWaitForABlockedRefusalLog(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	accept := make(chan Conn, 16)
	blocked, unblock := make(chan struct{}, 1), make(chan struct{})
	t.Cleanup(sync.OnceFunc(func() { close(unblock) }))
	ds := &DirectServer{NodeID: directTestNode, Accept: accept, Ctx: ctx, Logf: func(string, ...any) {
		select {
		case blocked <- struct{}{}:
		default:
		}
		<-unblock
	}}
	tcp, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(tcp))
	defer srv.Close()
	url := "ws://" + tcp.Addr().String() + "/v1/client/" + directTestNode
	// One address holds at most DirectMaxPendingPerAddr pending sockets: the next one is refused and logged.
	for range DirectMaxPendingPerAddr {
		ws, _, err := websocket.Dial(ctx, url, nil)
		if err != nil {
			t.Fatal(err)
		}
		defer ws.CloseNow()
	}
	go websocket.Dial(ctx, url, nil) // refused: its log blocks
	select {
	case <-blocked:
	case <-time.After(5 * time.Second):
		t.Fatal("the refusal was never logged")
	}
	cancel()
	srv.Close()
	waited := make(chan struct{})
	go func() {
		ds.Wait()
		close(waited)
	}()
	select {
	case <-waited:
	case <-time.After(DirectCloseWait + 3*time.Second):
		t.Fatal("Wait is held up by a refusal whose log blocks")
	}
}
