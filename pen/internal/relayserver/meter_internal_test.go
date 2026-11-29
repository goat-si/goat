package relayserver

import (
	"context"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// meterLive is a live relay that meters with cap and a small control allowance (4000 bytes,
// refilled at 1000 bytes a second by the injected clock).
func meterLive(t *testing.T, cap uint64) (*live, *fakeClock) {
	lv := newLive(t, DefaultLimits())
	clk := &fakeClock{t: time.Date(2026, 11, 30, 12, 0, 0, 0, time.UTC)}
	lv.s.traffic.now = clk.Now
	lv.s.Meter = Meter{Cap: cap, ControlRate: 1000, ControlBurst: 4000}
	return lv, clk
}

// dialChannel dials a client socket to n, declaring a control session when control is set.
func (lv *live) dialChannel(t *testing.T, n *liveNode, control bool) *websocket.Conn {
	t.Helper()
	u, _ := wire.WebSocketURL(lv.url, "/v1/client/"+n.id.NodeID())
	if control {
		u += "?" + wire.ChannelParam + "=" + wire.ChannelControl
	}
	ws, _, err := websocket.Dial(context.Background(), u, nil)
	if err != nil {
		t.Fatal(err)
	}
	ws.SetReadLimit(-1)
	t.Cleanup(func() { ws.CloseNow() })
	return ws
}

// answered opens a session to n and has the node answer it with size bytes, which the client reads.
func (lv *live) answered(t *testing.T, n *liveNode, control bool, size int) (*websocket.Conn, uint32) {
	t.Helper()
	c := lv.dialChannel(t, n, control)
	sid := n.nextOpen(t)
	n.data(t, sid, size)
	receive(t, c, size)
	return c, sid
}

// readClose reads c until the relay closes it and returns the close code.
func readClose(t *testing.T, c *websocket.Conn) int {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	for {
		if _, _, err := c.Read(ctx); err != nil {
			return int(websocket.CloseStatus(err))
		}
	}
}

// wantClose waits for the node's CLOSE of sid, skipping its DATA frames.
func (n *liveNode) wantClose(t *testing.T, sid uint32, code uint16) {
	t.Helper()
	for {
		f := n.nextFrame(t, sid)
		if f.Type == wire.FrameClose {
			if f.CloseCode() != code {
				t.Fatalf("node got CLOSE %d for session %d, want %d", f.CloseCode(), sid, code)
			}
			return
		}
	}
}

func usage(t *testing.T, s *Server, n *liveNode) Usage {
	t.Helper()
	u, ok := s.Usage(n.id.NodeID())
	if !ok {
		t.Fatalf("no account for %s", n.id.NodeID())
	}
	return u
}

// Done criterion (R-B): over the cap only the metered sessions close, and control keeps working.
func TestOverTheCapOnlyMeteredSessionsCloseAndControlKeepsWorking(t *testing.T) {
	lv, _ := meterLive(t, 10000)
	n := lv.uplink(newID(t), true)
	m1, sid1 := lv.answered(t, n, false, 100)
	m2, sid2 := lv.answered(t, n, false, 100)
	ctl, csid := lv.answered(t, n, true, 10)
	send(t, m1, 6000)
	n.nextFrame(t, sid1)
	if u := usage(t, lv.s, n); u.Used != 6200 || u.ToNode != 6000 || u.FromNode != 200 || u.ControlFree != 10 {
		t.Fatalf("usage %+v, want 6200 used (6000 to the node, 200 from it) and 10 free control bytes", u)
	}
	// 5000 more reach the cap: they still go, then that session and every other metered one end 4430.
	n.data(t, sid2, 5000)
	receive(t, m2, 5000)
	if got := readClose(t, m2); got != int(wire.CodeOverCap) {
		t.Fatalf("the session past the cap closed %d, want %d", got, wire.CodeOverCap)
	}
	if got := readClose(t, m1); got != int(wire.CodeOverCap) {
		t.Fatalf("the account's other metered session closed %d, want %d", got, wire.CodeOverCap)
	}
	n.wantClose(t, sid1, wire.CodeOverCap)
	if u := usage(t, lv.s, n); u.Used != 11200 {
		t.Fatalf("%d used, want 11200", u.Used)
	}
	// The control session still carries data both ways.
	send(t, ctl, 1000)
	if f := n.nextFrame(t, csid); f.Type != wire.FrameData || len(f.Payload) != 1000 {
		t.Fatalf("control data toward the node: %+v", f)
	}
	n.data(t, csid, 1000)
	receive(t, ctl, 1000)
	// A new metered session is refused before the node hears of it; a new control session opens.
	if got := readClose(t, lv.dialChannel(t, n, false)); got != int(wire.CodeOverCap) {
		t.Fatalf("a new metered session closed %d, want %d", got, wire.CodeOverCap)
	}
	lv.answered(t, n, true, 10)
	n.mu.Lock()
	opens := len(n.opens)
	n.mu.Unlock()
	if opens != 4 {
		t.Fatalf("the node saw %d OPENs, want 4 (the refused metered session never reached it)", opens)
	}
	if u := usage(t, lv.s, n); u.Used != 11200 || u.ControlFree != 2020 {
		t.Fatalf("usage %+v, want 11200 used and 2020 free control bytes", u)
	}
}

// Control is free within its allowance; bytes past it count as metered (and are counted and logged
// as a control overrun), and a control session that sends past its allowance once the cap is
// reached ends like a metered one (owner decision 2026-11-30: mislabeled bulk never rides free).
func TestControlPastItsAllowanceCountsAsMetered(t *testing.T) {
	lv, clk := meterLive(t, 10000)
	id := newID(t)
	log := &lineLog{srv: lv.s}
	lv.s.TrafficLog = log
	lv.s.TrafficNodes = map[string]bool{id.NodeID(): true}
	n := lv.uplink(id, true)
	ctl, sid := lv.answered(t, n, true, 3000)
	n.data(t, sid, 3000)
	receive(t, ctl, 3000)
	if u := usage(t, lv.s, n); u.ControlFree != 4000 || u.Used != 2000 || u.FromNode != 2000 || u.ControlOver != 2000 {
		t.Fatalf("usage %+v, want 4000 free and 2000 metered from the node, all of it a control overrun", u)
	}
	clk.Add(2 * time.Second)
	send(t, ctl, 2000)
	n.nextFrame(t, sid)
	if u := usage(t, lv.s, n); u.ControlFree != 6000 || u.Used != 2000 {
		t.Fatalf("usage %+v, want the refilled allowance to cover 2000 more", u)
	}
	n.data(t, sid, 9000)
	receive(t, ctl, 9000)
	if u := usage(t, lv.s, n); u.Used != 11000 {
		t.Fatalf("%d used, want 11000", u.Used)
	}
	n.data(t, sid, 1)
	if got := readClose(t, ctl); got != int(wire.CodeOverCap) {
		t.Fatalf("control past its allowance and the cap closed %d, want %d", got, wire.CodeOverCap)
	}
	// The session ran past its allowance twice and is logged once; the relay totals count it.
	if got := onlyLine(t, log, "control-over"); got["node"] != prefix(id.NodeID()) {
		t.Fatalf("control-over line %v", got)
	}
	lv.s.Summarize()
	if got := onlyLine(t, log, "relay"); got["controlOver"] != float64(1) {
		t.Fatalf("relay line %v, want controlOver 1", got)
	}
}

// A session's bytes count once the node answers: a client's first message before that is free,
// so strangers dialing a node cannot spend its account.
func TestBytesBeforeTheNodeAnswersAreNotCharged(t *testing.T) {
	lv, _ := meterLive(t, 10000)
	n := lv.uplink(newID(t), true)
	c := lv.dialChannel(t, n, false)
	sid := n.nextOpen(t)
	send(t, c, FirstMessageMax)
	n.nextFrame(t, sid)
	if u := usage(t, lv.s, n); u.Used != 0 {
		t.Fatalf("%d bytes counted before the node answered", u.Used)
	}
	n.data(t, sid, 10)
	receive(t, c, 10)
	if u := usage(t, lv.s, n); u.Used != 10 {
		t.Fatalf("%d bytes counted, want the node's 10-byte answer", u.Used)
	}
}

// The cap is per UTC calendar month.
func TestANewMonthOpensMeteredSessionsAgain(t *testing.T) {
	lv, clk := meterLive(t, 100)
	n := lv.uplink(newID(t), true)
	lv.answered(t, n, false, 100)
	if got := readClose(t, lv.dialChannel(t, n, false)); got != int(wire.CodeOverCap) {
		t.Fatalf("a metered session at the cap closed %d, want %d", got, wire.CodeOverCap)
	}
	clk.Add(36 * time.Hour) // 2026-12-02 00:00 UTC
	lv.answered(t, n, false, 100)
	if u := usage(t, lv.s, n); u.Month != "2026-12" || u.Used != 100 {
		t.Fatalf("usage %+v, want 100 used in 2026-12", u)
	}
}

// An account's counts outlive its node's sockets, so reconnecting resets neither the cap nor the
// Review round 2 P2: node ids are free to mint, so the account map can be filled with accounts
// that metered a byte. A full map then refuses new nodes' metered sessions (4429) but scans for
// idle accounts at most once per PruneEvery, so new rooms never each scan it under the relay lock.
func TestAFullAccountMapIsScannedAtMostOncePerPruneInterval(t *testing.T) {
	lv, clk := meterLive(t, 1<<20)
	lv.s.maxAccounts = 2
	for range 2 {
		lv.answered(t, lv.uplink(newID(t), true), false, 1)
	}
	for range 5 {
		n := lv.uplink(newID(t), true)
		if got := readClose(t, lv.dialChannel(t, n, false)); got != int(wire.CodeCaps) {
			t.Fatalf("a metered session with no room for its account closed %d, want %d", got, wire.CodeCaps)
		}
		lv.answered(t, n, true, 1)
	}
	lv.s.meterMu.Lock()
	prunes := lv.s.prunes
	lv.s.meterMu.Unlock()
	if prunes != 1 {
		t.Fatalf("%d scans of the full map within one interval, want 1", prunes)
	}
	clk.Add(PruneEvery)
	lv.uplink(newID(t), true)
	lv.s.meterMu.Lock()
	prunes = lv.s.prunes
	lv.s.meterMu.Unlock()
	if prunes != 2 {
		t.Fatalf("%d scans after the interval, want 2", prunes)
	}
}

// An account's counts outlive its node's sockets, so reconnecting resets neither the cap nor the
// control allowance; an account that used nothing is forgotten once its node's sockets are gone.
func TestUsageOutlivesTheNodesSockets(t *testing.T) {
	lv, _ := meterLive(t, 100)
	id, quiet, unused := newID(t), newID(t), newID(t)
	n := lv.uplink(id, true)
	c, _ := lv.answered(t, n, false, 60)
	q := lv.uplink(quiet, true)
	qc, _ := lv.answered(t, q, true, 10)
	u := lv.uplink(unused, true)
	for _, ws := range []*websocket.Conn{c, n.ws, qc, q.ws, u.ws} {
		ws.Close(websocket.StatusNormalClosure, "")
	}
	lv.socketsDone(t, 5)
	if r := lv.s.Rooms(); r != 0 {
		t.Fatalf("%d rooms left", r)
	}
	if _, ok := lv.s.Usage(unused.NodeID()); ok {
		t.Fatal("an account that used nothing was kept after its sockets ended")
	}
	if got, ok := lv.s.Usage(quiet.NodeID()); !ok || got.ControlFree != 10 {
		t.Fatalf("an account with its control allowance in use was dropped (%+v, %v)", got, ok)
	}
	n = lv.uplink(id, true)
	c = lv.dialChannel(t, n, false)
	sid := n.nextOpen(t)
	n.data(t, sid, 60)
	if got := readClose(t, c); got != int(wire.CodeOverCap) {
		t.Fatalf("after reconnecting, a session past the cap closed %d, want %d", got, wire.CodeOverCap)
	}
}
