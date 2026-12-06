package relayserver

import (
	"context"
	"crypto/ed25519"
	"encoding/binary"
	"fmt"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestPostAuthQuotasEnforceBytesFramesSessionsAndIsolateAccounts(t *testing.T) {
	t.Run("byte rate and refill with account isolation", func(t *testing.T) {
		lv := newLive(t, DefaultLimits())
		clk := &fakeClock{t: time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)}
		lv.s.traffic.now = clk.Now
		var endMu sync.Mutex
		var end4429 int
		lv.s.Hooks.OnEnd = func(role string, code uint16) {
			if role == "client" && code == wire.CodeCaps {
				endMu.Lock()
				end4429++
				endMu.Unlock()
			}
		}
		idA, idB, idC := newID(t), newID(t), newID(t)
		lv.s.Quota = Quota{
			BytesPerSec: 1000,
			BurstBytes:  2000,
			AccountOf: func(nodeID string) string {
				if nodeID == idA.NodeID() || nodeID == idB.NodeID() {
					return "acct-shared"
				}
				return "acct-other"
			},
		}
		nA := lv.uplink(idA, true)
		nB := lv.uplink(idB, true)
		nC := lv.uplink(idC, true)

		// Establish active sessions on A and B (same account) and C (isolated account).
		cA, sidA := lv.answered(t, nA, false, 500)
		cB, sidB := lv.answered(t, nB, false, 500)
		cC, sidC := lv.answered(t, nC, false, 500)

		// Shared account has spent 1000/2000 burst bytes across A and B.
		// Sending 1000 from A uses the rest of the burst cleanly.
		send(t, cA, 1000)
		nA.nextFrame(t, sidA)

		// Next byte from B exceeds the shared account's byte quota -> closes B with 4429.
		send(t, cB, 100)
		if got := readClose(t, cB); got != int(wire.CodeCaps) {
			t.Fatalf("over-quota session closed %d, want %d", got, wire.CodeCaps)
		}
		nB.wantClose(t, sidB, wire.CodeCaps)

		stats := lv.s.QuotaStats("acct-shared")
		if stats.ByteRejects != 1 || lv.s.QuotaRejects("acct-shared") != 1 {
			t.Fatalf("acct-shared stats = %+v, want 1 byte reject", stats)
		}
		endMu.Lock()
		gotEnd := end4429
		endMu.Unlock()
		if gotEnd == 0 {
			t.Fatal("Hooks.OnEnd was not notified with 4429 on quota violation")
		}

		// Isolated account C is completely unaffected.
		send(t, cC, 1200)
		if f := nC.nextFrame(t, sidC); f.Type != wire.FrameData || len(f.Payload) != 1200 {
			t.Fatalf("isolated account frame = %+v, want 1200 bytes", f)
		}
		if lv.s.QuotaRejects("acct-other") != 0 {
			t.Fatalf("acct-other rejects = %d, want 0", lv.s.QuotaRejects("acct-other"))
		}

		// Advancing clock refills acct-shared so A can send again.
		clk.Add(2 * time.Second)
		send(t, cA, 1500)
		if f := nA.nextFrame(t, sidA); f.Type != wire.FrameData || len(f.Payload) != 1500 {
			t.Fatalf("refilled account frame = %+v, want 1500 bytes", f)
		}
	})

	t.Run("frame rate and refill", func(t *testing.T) {
		lv := newLive(t, DefaultLimits())
		clk := &fakeClock{t: time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)}
		lv.s.traffic.now = clk.Now
		lv.s.Quota = Quota{FramesPerSec: 2, BurstFrames: 3}
		id := newID(t)
		n := lv.uplink(id, true)
		// First node answer consumes 1 frame token (remaining: 2).
		c, sid := lv.answered(t, n, false, 10)
		send(t, c, 10)
		n.nextFrame(t, sid)
		send(t, c, 10)
		n.nextFrame(t, sid)
		// 4th frame exceeds burst of 3 -> 4429.
		send(t, c, 10)
		if got := readClose(t, c); got != int(wire.CodeCaps) {
			t.Fatalf("over-frame-quota session closed %d, want %d", got, wire.CodeCaps)
		}
		if st := lv.s.QuotaStats(id.NodeID()); st.FrameRejects != 1 {
			t.Fatalf("frame rejects = %+v, want 1", st)
		}
		clk.Add(2 * time.Second)
		c2, sid2 := lv.answered(t, n, false, 10)
		send(t, c2, 10)
		if f := n.nextFrame(t, sid2); f.Type != wire.FrameData {
			t.Fatalf("after refill got %+v, want DATA", f)
		}
	})

	t.Run("session quota charged on active promotion not anonymous opens", func(t *testing.T) {
		lv := newLive(t, DefaultLimits())
		clk := &fakeClock{t: time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)}
		lv.s.traffic.now = clk.Now
		lv.s.Quota = Quota{SessionsPerSec: 1, BurstSessions: 2}
		id := newID(t)
		n := lv.uplink(id, true)

		// 20 anonymous unanswered OPENs must NOT burn any session quota tokens.
		for range 20 {
			anon := lv.dialChannel(t, n, false)
			sid := n.nextOpen(t)
			anon.Close(websocket.StatusNormalClosure, "")
			n.wantClose(t, sid, wire.CodeNormal)
		}
		if st := lv.s.QuotaStats(id.NodeID()); st.SessionRejects != 0 {
			t.Fatalf("anonymous unanswered opens burned quota: %+v", st)
		}

		// Two answered (promoted) sessions consume the burst of 2 cleanly.
		c1, _ := lv.answered(t, n, false, 16)
		c2, _ := lv.answered(t, n, false, 16)

		// 3rd session is rejected with 4429 when the node answers (active promotion).
		c3 := lv.dialChannel(t, n, false)
		sid3 := n.nextOpen(t)
		n.data(t, sid3, 16)
		if got := readClose(t, c3); got != int(wire.CodeCaps) {
			t.Fatalf("3rd promoted session closed %d, want %d", got, wire.CodeCaps)
		}
		n.wantClose(t, sid3, wire.CodeCaps)
		if st := lv.s.QuotaStats(id.NodeID()); st.SessionRejects != 1 {
			t.Fatalf("session rejects = %+v, want 1", st)
		}

		// Refill allows another promoted session.
		clk.Add(2 * time.Second)
		c4, _ := lv.answered(t, n, false, 16)

		// Idle account with 0 rejects is pruned automatically on room release.
		idleID := newID(t)
		idleNode := lv.uplink(idleID, true)
		idleNode.ws.Close(websocket.StatusNormalClosure, "")
		c1.CloseNow()
		c2.CloseNow()
		c4.CloseNow()
		n.ws.CloseNow()
		// Wait for all rooms to clear.
		for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
			if lv.s.Rooms() == 0 {
				break
			}
		}
		if lv.s.Rooms() != 0 {
			t.Fatalf("rooms = %d, want 0", lv.s.Rooms())
		}
		// Advance clock so buckets refill and prune remaining idle entries.
		clk.Add(10 * time.Second)
		lv.s.PruneQuotas()
		if got := lv.s.QuotaAccounts(); got != 0 {
			t.Fatalf("quota accounts after prune = %d, want 0", got)
		}
	})
}

func dialTunnel(t *testing.T, lv *live, nodeID string, control bool) *websocket.Conn {
	t.Helper()
	u, _ := wire.WebSocketURL(lv.url, "/v2/tunnel/"+nodeID)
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

func sendFrame(t *testing.T, ws *websocket.Conn, f wire.Frame) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	if err := ws.Write(ctx, websocket.MessageBinary, f.Encode()); err != nil {
		t.Fatal(err)
	}
}

func readFrame(t *testing.T, ws *websocket.Conn) wire.Frame {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	typ, p, err := ws.Read(ctx)
	if err != nil {
		t.Fatalf("readFrame: %v", err)
	}
	if typ != websocket.MessageBinary {
		t.Fatalf("readFrame: got text %q, want binary", p)
	}
	f, err := wire.DecodeFrame(p)
	if err != nil {
		t.Fatalf("decodeFrame: %v", err)
	}
	return f
}

func TestV2TunnelRoutingAndValidation(t *testing.T) {
	lv := newLive(t, DefaultLimits())
	id := newID(t)
	n := id.NodeID()

	// Feature switch is off by default: /v2/tunnel/<nodeId> MUST return HTTP 404.
	res, err := http.Get(lv.url + "/v2/tunnel/" + n)
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
	if res.StatusCode != http.StatusNotFound {
		t.Fatalf("/v2/tunnel disabled: status %d, want 404", res.StatusCode)
	}
	u, _ := wire.WebSocketURL(lv.url, "/v2/tunnel/"+n)
	if ws, wsRes, err := websocket.Dial(context.Background(), u, nil); err == nil {
		ws.CloseNow()
		t.Fatal("/v2/tunnel upgraded while EnableV2Tunnel is false")
	} else if wsRes == nil || wsRes.StatusCode != http.StatusNotFound {
		t.Fatalf("/v2/tunnel ws disabled: res=%v err=%v, want 404", wsRes, err)
	}

	// Enable the feature switch and verify full routing/validation.
	lv.s.EnableV2Tunnel = true
	for path, want := range map[string]int{
		"/v2/tunnel/" + strings.ToUpper(n): http.StatusBadRequest,
		"/v2/tunnel/" + n + "x":            http.StatusBadRequest,
		"/v2/tunnel/" + n:                  http.StatusUpgradeRequired,
		"/v2/node/" + n:                    http.StatusNotFound,
	} {
		res, err := http.Get(lv.url + path)
		if err != nil {
			t.Fatal(err)
		}
		res.Body.Close()
		if res.StatusCode != want {
			t.Fatalf("%s: status %d, want %d", path, res.StatusCode, want)
		}
	}
	// Offline node closes tunnel with 4404.
	ws := dialTunnel(t, lv, n, false)
	if got := readClose(t, ws); got != int(wire.CodeOffline) {
		t.Fatalf("offline tunnel closed %d, want %d", got, wire.CodeOffline)
	}
}

func TestV2TunnelMultiplexingLifecycleAndTeardown(t *testing.T) {
	lv := newLive(t, DefaultLimits())
	lv.s.EnableV2Tunnel = true
	id := newID(t)
	n := lv.uplink(id, true)
	tun := dialTunnel(t, lv, id.NodeID(), false)

	// Ping/pong works on the tunnel WebSocket.
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	if err := tun.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if typ, p, err := tun.Read(ctx); err != nil || typ != websocket.MessageText || string(p) != "pong" {
		t.Fatalf("ping reply = %v %q %v, want pong", typ, p, err)
	}

	// Open 3 concurrent logical streams with arbitrary clientSIDs.
	clientSIDs := []uint32{10, 20, 30}
	roomSIDs := map[uint32]uint32{}
	for _, csid := range clientSIDs {
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: csid})
		roomSIDs[csid] = n.nextOpen(t)
	}

	// Node answers all 3 streams; verify roomSID -> clientSID translation and cumulative acks.
	var totalRecv uint64
	for _, csid := range clientSIDs {
		payload := []byte(fmt.Sprintf("hello-%d", csid))
		n.ws.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameData, SID: roomSIDs[csid], Payload: payload}.Encode())
		got := readFrame(t, tun)
		if got.Type != wire.FrameData || got.SID != csid || string(got.Payload) != string(payload) {
			t.Fatalf("tunnel got %+v, want DATA/%d/%q", got, csid, payload)
		}
		totalRecv += uint64(wire.HeaderLen + len(got.Payload))
	}
	if err := tun.Write(ctx, websocket.MessageText, []byte(wire.FormatAck(totalRecv))); err != nil {
		t.Fatal(err)
	}

	// Client sends DATA on streams 10 and 20; verify clientSID -> roomSID translation.
	sendFrame(t, tun, wire.Frame{Type: wire.FrameData, SID: 10, Payload: []byte("from-10")})
	if f := n.nextFrame(t, roomSIDs[10]); f.Type != wire.FrameData || string(f.Payload) != "from-10" {
		t.Fatalf("uplink stream 10 got %+v", f)
	}
	sendFrame(t, tun, wire.Frame{Type: wire.FrameData, SID: 20, Payload: []byte("from-20")})
	if f := n.nextFrame(t, roomSIDs[20]); f.Type != wire.FrameData || string(f.Payload) != "from-20" {
		t.Fatalf("uplink stream 20 got %+v", f)
	}

	// Client closes ONLY stream 10 -> uplink gets CLOSE for roomSIDs[10], streams 20 & 30 stay alive.
	sendFrame(t, tun, wire.CloseFrame(10, 4000))
	n.wantClose(t, roomSIDs[10], 4000)

	// Node closes ONLY stream 20 -> tunnel gets CLOSE for clientSID 20, stream 30 stays alive.
	n.ws.Write(ctx, websocket.MessageBinary, wire.CloseFrame(roomSIDs[20], 4001).Encode())
	if got := readFrame(t, tun); got.Type != wire.FrameClose || got.SID != 20 || got.CloseCode() != 4001 {
		t.Fatalf("tunnel close = %+v, want CLOSE/20/4001", got)
	}

	// Stream 30 still carries traffic both ways.
	sendFrame(t, tun, wire.Frame{Type: wire.FrameData, SID: 30, Payload: []byte("still-alive")})
	if f := n.nextFrame(t, roomSIDs[30]); f.Type != wire.FrameData || string(f.Payload) != "still-alive" {
		t.Fatalf("stream 30 uplink got %+v", f)
	}

	// Disconnecting the tunnel closes stream 30 toward the uplink with zero leaks.
	tun.Close(websocket.StatusNormalClosure, "")
	n.wantClose(t, roomSIDs[30], wire.CodeNormal)

	// Open a second tunnel with two streams, then drop uplink -> tunnel closes 4404 cleanly.
	tun2 := dialTunnel(t, lv, id.NodeID(), false)
	sendFrame(t, tun2, wire.Frame{Type: wire.FrameOpen, SID: 100})
	n.nextOpen(t)
	sendFrame(t, tun2, wire.Frame{Type: wire.FrameOpen, SID: 200})
	n.nextOpen(t)
	n.ws.CloseNow()
	if got := readClose(t, tun2); got != int(wire.CodeOffline) {
		t.Fatalf("tunnel after uplink drop closed %d, want %d", got, wire.CodeOffline)
	}

	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
		if lv.s.Rooms() == 0 {
			break
		}
	}
	if lv.s.Rooms() != 0 || lv.s.Queued() != 0 || lv.s.Reading() != 0 {
		t.Fatalf("leaks after teardown: rooms=%d queued=%d reading=%d", lv.s.Rooms(), lv.s.Queued(), lv.s.Reading())
	}
}

func TestV2TunnelProtocolErrorsCapsQuotasAndMetering(t *testing.T) {
	t.Run("duplicate open and bad frames close 4402 and notify uplink", func(t *testing.T) {
		lv := newLive(t, DefaultLimits())
		lv.s.EnableV2Tunnel = true
		id := newID(t)
		n := lv.uplink(id, true)

		tun := dialTunnel(t, lv, id.NodeID(), false)
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 7})
		rsid := n.nextOpen(t)
		// Duplicate open on SID 7 -> protocol error 4402.
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 7})
		if got := readClose(t, tun); got != int(wire.CodeRelayProtocol) {
			t.Fatalf("duplicate open closed %d, want %d", got, wire.CodeRelayProtocol)
		}
		n.wantClose(t, rsid, wire.CodeRelayProtocol)

		// Malformed short frame -> 4402.
		tun2 := dialTunnel(t, lv, id.NodeID(), false)
		ctx := context.Background()
		tun2.Write(ctx, websocket.MessageBinary, []byte{1, 2})
		if got := readClose(t, tun2); got != int(wire.CodeRelayProtocol) {
			t.Fatalf("short frame closed %d, want %d", got, wire.CodeRelayProtocol)
		}

		// Bad ack -> 4402.
		tun3 := dialTunnel(t, lv, id.NodeID(), false)
		tun3.Write(ctx, websocket.MessageText, []byte("a:999"))
		if got := readClose(t, tun3); got != int(wire.CodeRelayProtocol) {
			t.Fatalf("bad ack closed %d, want %d", got, wire.CodeRelayProtocol)
		}
	})

	t.Run("per-tunnel stream cap, quota, and metering", func(t *testing.T) {
		lv, _ := meterLive(t, 1000)
		lv.s.EnableV2Tunnel = true
		lv.s.MaxTunnelStreams = 2
		lv.s.Quota = Quota{BytesPerSec: 100, BurstBytes: 600}
		id := newID(t)
		n := lv.uplink(id, true)
		ctx := context.Background()

		tun := dialTunnel(t, lv, id.NodeID(), false)
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 1})
		rsid1 := n.nextOpen(t)
		n.ws.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameData, SID: rsid1, Payload: make([]byte, 100)}.Encode())
		readFrame(t, tun)

		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 2})
		rsid2 := n.nextOpen(t)
		n.ws.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameData, SID: rsid2, Payload: make([]byte, 100)}.Encode())
		readFrame(t, tun)

		// 3rd concurrent stream hits MaxTunnelStreams=2 -> logical CLOSE 4429 while tunnel stays alive!
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 3})
		if got := readFrame(t, tun); got.Type != wire.FrameClose || got.SID != 3 || got.CloseCode() != wire.CodeCaps {
			t.Fatalf("3rd stream got %+v, want CLOSE/3/4429", got)
		}

		// Stream 1 exceeds byte quota (remaining 400 < 500) -> only stream 1 closes 4429, stream 2 stays alive!
		sendFrame(t, tun, wire.Frame{Type: wire.FrameData, SID: 1, Payload: make([]byte, 500)})
		if got := readFrame(t, tun); got.Type != wire.FrameClose || got.SID != 1 || got.CloseCode() != wire.CodeCaps {
			t.Fatalf("over-quota stream got %+v, want CLOSE/1/4429", got)
		}
		n.wantClose(t, rsid1, wire.CodeCaps)

		// Stream 2 still works!
		sendFrame(t, tun, wire.Frame{Type: wire.FrameData, SID: 2, Payload: make([]byte, 100)})
		if f := n.nextFrame(t, rsid2); f.Type != wire.FrameData || len(f.Payload) != 100 {
			t.Fatalf("stream 2 got %+v, want 100-byte DATA", f)
		}

		// Control tunnel works even if metered streams hit cap later.
		ctlTun := dialTunnel(t, lv, id.NodeID(), true)
		sendFrame(t, ctlTun, wire.Frame{Type: wire.FrameOpen, SID: 1})
		ctlRSID := n.nextOpen(t)
		n.ws.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameData, SID: ctlRSID, Payload: make([]byte, 50)}.Encode())
		if got := readFrame(t, ctlTun); got.Type != wire.FrameData || got.SID != 1 || len(got.Payload) != 50 {
			t.Fatalf("control tunnel got %+v, want 50-byte DATA", got)
		}
	})
}

func TestV2TunnelNonReadingSpammerStaysWithinBudgetAndCloses4429(t *testing.T) {
	t.Run("stalled non-reading tunnel spamming OPEN stays strictly within MaxQueuedPerSource", func(t *testing.T) {
		s := New(DefaultLimits())
		s.EnableV2Tunnel = true
		s.MaxQueued = 4096
		s.MaxQueuedPerSource = 2048
		s.MaxTunnelRejectedOpens = 1000 // let the memory budget trip first
		s.TunnelOpenBurst = 1000

		rm := &room{
			srv:            s,
			nodeID:         "spam-node",
			clients:        map[uint32]*sock{},
			pendingClients: map[uint32]*sock{},
			meteredClients: map[uint32]*sock{},
		}
		up := testSock(s, rm, roleNode, 0, "192.0.2.1", fastWS{})
		tun := &sock{
			srv:     s,
			room:    rm,
			nodeID:  rm.nodeID,
			ip:      "198.51.100.77",
			role:    roleTunnel,
			budget:  testBudget(s, "198.51.100.77"),
			streams: map[uint32]*sock{},
		}
		tun.out = newOutq(stalled(t), time.Hour, tun.budget)
		rm.tunnels = map[*sock]struct{}{tun: {}}

		var endedCode uint16
		s.Hooks.OnEnd = func(role string, code uint16) {
			if role == "tunnel" {
				endedCode = code
			}
		}

		rm.mu.Lock()
		for csid := uint32(1); csid <= 500; csid++ {
			if tun.closed {
				break
			}
			rm.onTunnelFrame(tun, wire.Frame{Type: wire.FrameOpen, SID: csid}.Encode())
			if q := s.Queued(); q > s.maxQueued() {
				rm.mu.Unlock()
				t.Fatalf("global queued %d exceeded MaxQueued %d on open %d", q, s.maxQueued(), csid)
			}
			if srcHeld := tun.budget.src.held.Load(); srcHeld > s.maxPerSource() {
				rm.mu.Unlock()
				t.Fatalf("source queued %d exceeded MaxQueuedPerSource %d on open %d", srcHeld, s.maxPerSource(), csid)
			}
		}
		closed := tun.closed
		rm.mu.Unlock()
		if !closed || endedCode != wire.CodeCaps {
			t.Fatalf("non-reading spammer closed=%v code=%d, want true / %d", closed, endedCode, wire.CodeCaps)
		}
		tun.out.ws.CloseNow()
		tun.out.wait()
		up.out.close(wire.CodeNormal)
		up.out.wait()
		if got := s.Queued(); got != 0 {
			t.Fatalf("queued after tunnel teardown = %d, want 0", got)
		}
	})

	t.Run("rejected/evicted open flood closes tunnel 4429 at DefaultMaxTunnelRejectedOpens", func(t *testing.T) {
		lv := newLive(t, DefaultLimits())
		lv.s.EnableV2Tunnel = true
		// Keep pending cap well below DefaultTunnelOpenBurst (128) so this subtest specifically
		// exercises DefaultMaxTunnelRejectedOpens rather than hitting the OPEN burst rate cap first.
		const testPendingCap = 8
		lv.s.MaxPendingPerNode = testPendingCap
		id := newID(t)
		n := lv.uplink(id, true)

		tun := dialTunnel(t, lv, id.NodeID(), false)
		// Spam OPEN frames without ever reading from tun or answering on n:
		// first testPendingCap (8) become pending, then each next OPEN evicts one until > 16 -> 4429.
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		for csid := uint32(1); csid <= uint32(testPendingCap+DefaultMaxTunnelRejectedOpens+10); csid++ {
			if err := tun.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameOpen, SID: csid}.Encode()); err != nil {
				break
			}
		}
		if got := readClose(t, tun); got != int(wire.CodeCaps) {
			t.Fatalf("spamming tunnel closed %d, want %d", got, wire.CodeCaps)
		}
		n.ws.CloseNow()
		for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
			if lv.s.Rooms() == 0 {
				break
			}
		}
		if lv.s.Rooms() != 0 || lv.s.Queued() != 0 || lv.s.Reading() != 0 {
			t.Fatalf("leaks after spammer teardown: rooms=%d queued=%d reading=%d", lv.s.Rooms(), lv.s.Queued(), lv.s.Reading())
		}
	})

	t.Run("OPEN/CLOSE churn rate cap closes tunnel 4429", func(t *testing.T) {
		lv := newLive(t, DefaultLimits())
		lv.s.EnableV2Tunnel = true
		lv.s.TunnelOpensPerSec = 5
		lv.s.TunnelOpenBurst = 10
		clk := &fakeClock{t: time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)}
		lv.s.traffic.now = clk.Now
		id := newID(t)
		n := lv.uplink(id, true)

		tun := dialTunnel(t, lv, id.NodeID(), false)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		for csid := uint32(1); csid <= 20; csid++ {
			if err := tun.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameOpen, SID: csid}.Encode()); err != nil {
				break
			}
			_ = tun.Write(ctx, websocket.MessageBinary, wire.CloseFrame(csid, wire.CodeNormal).Encode())
		}
		if got := readClose(t, tun); got != int(wire.CodeCaps) {
			t.Fatalf("churning tunnel closed %d, want %d", got, wire.CodeCaps)
		}
		n.ws.CloseNow()
	})
}

func TestScale1000PlusConnectionsStreamsAndO1RoomIndices(t *testing.T) {
	// Verify O(1) activeCount, pendingClients, and meteredClients with 1,200 sessions in one room
	// plus 1,000 rooms created and torn down with zero leaks.
	s := New(DefaultLimits())
	s.MaxActivePerNode = 1500
	s.MaxQueued = 512 << 20
	s.MaxQueuedPerSource = 512 << 20
	q := DefaultQuota()
	q.BurstSessions = 2000
	s.Quota = q

	rm := &room{
		srv:            s,
		nodeID:         "scale-node",
		clients:        map[uint32]*sock{},
		pendingClients: map[uint32]*sock{},
		meteredClients: map[uint32]*sock{},
	}
	up := testSock(s, rm, roleNode, 0, "192.0.2.1", fastWS{})

	const totalActive = 1200
	const controlCount = 200
	rm.mu.Lock()
	for i := range totalActive {
		c := &sock{
			srv:     s,
			room:    rm,
			nodeID:  rm.nodeID,
			role:    roleClient,
			ip:      fmt.Sprintf("198.51.100.%d", i%200+1),
			sid:     rm.nextSid(),
			control: i < controlCount,
			held:    up,
			budget:  testBudget(s, "198.51.100.1"),
		}
		c.out = newOutq(fastWS{}, time.Hour, c.budget)
		rm.order++
		c.order = rm.order
		rm.addPending(c)
		// Immediately promote to active in O(1).
		rm.toClient(c, []byte("ok"))
		if c.closed || c.pending {
			rm.mu.Unlock()
			t.Fatalf("session %d failed to activate (closed=%v pending=%v)", i, c.closed, c.pending)
		}
	}
	if rm.activeCount != totalActive {
		rm.mu.Unlock()
		t.Fatalf("activeCount = %d, want %d", rm.activeCount, totalActive)
	}
	if len(rm.pendingClients) != 0 {
		rm.mu.Unlock()
		t.Fatalf("pendingClients = %d, want 0", len(rm.pendingClients))
	}
	if len(rm.meteredClients) != totalActive-controlCount {
		rm.mu.Unlock()
		t.Fatalf("meteredClients = %d, want %d", len(rm.meteredClients), totalActive-controlCount)
	}

	// Churn 2,000 pending admissions while 1,200 active sessions exist: makePendingRoom scans only
	// rm.pendingClients (<= PendingMax=8), never rm.clients.
	for i := range 2000 {
		ip := fmt.Sprintf("203.0.113.%d", i%4+1)
		rm.makePendingRoom(ip)
		p := &sock{
			srv:    s,
			room:   rm,
			nodeID: rm.nodeID,
			role:   roleClient,
			ip:     ip,
			sid:    rm.nextSid(),
			budget: testBudget(s, ip),
		}
		p.out = newOutq(fastWS{}, time.Hour, p.budget)
		rm.order++
		p.order = rm.order
		rm.addPending(p)
		if len(rm.pendingClients) > PendingMax {
			rm.mu.Unlock()
			t.Fatalf("pendingClients grew to %d > %d", len(rm.pendingClients), PendingMax)
		}
	}

	// overCap closes ONLY metered sessions; all 200 control sessions stay open and activeCount stays exact.
	rm.overCap()
	if len(rm.meteredClients) != 0 {
		rm.mu.Unlock()
		t.Fatalf("meteredClients after overCap = %d, want 0", len(rm.meteredClients))
	}
	if rm.activeCount != controlCount {
		rm.mu.Unlock()
		t.Fatalf("activeCount after overCap = %d, want %d control sessions", rm.activeCount, controlCount)
	}
	// Close remaining sessions and verify all indices return to 0.
	for _, c := range rm.clients {
		rm.closeSock(c, wire.CodeNormal)
	}
	if len(rm.clients) != 0 || rm.activeCount != 0 || len(rm.pendingClients) != 0 || len(rm.meteredClients) != 0 {
		rm.mu.Unlock()
		t.Fatalf("non-empty room after cleanup: clients=%d active=%d pending=%d metered=%d",
			len(rm.clients), rm.activeCount, len(rm.pendingClients), len(rm.meteredClients))
	}
	rm.mu.Unlock()
	up.out.close(wire.CodeNormal)
	up.out.wait()

	// Verify 1,000+ rooms reserve/release cleanly with zero leaked maps.
	const totalRooms = 1100
	s2 := New(DefaultLimits())
	s2.MaxSockets = 4096
	s2.MaxPerIP = 4096
	s2.Quota = DefaultQuota()
	socks := make([]*sock, 0, totalRooms)
	for i := range totalRooms {
		var raw [16]byte
		binary.LittleEndian.PutUint64(raw[:8], uint64(i+1))
		nodeID := fmt.Sprintf("n%031x", i+1)
		_ = ident.ValidNodeID(nodeID)
		k := &sock{srv: s2, nodeID: nodeID, ip: fmt.Sprintf("198.51.100.%d", i%250+1)}
		ok, _ := s2.reserve(k, false)
		if !ok {
			t.Fatalf("reserve failed at %d", i)
		}
		s2.mu.Lock()
		s2.socks[k] = struct{}{}
		r := &room{srv: s2, nodeID: nodeID, refs: 1, clients: map[uint32]*sock{}, quota: s2.acquireQuotaLocked(nodeID)}
		s2.rooms[nodeID] = r
		k.room = r
		s2.mu.Unlock()
		socks = append(socks, k)
	}
	if s2.Rooms() != totalRooms {
		t.Fatalf("rooms = %d, want %d", s2.Rooms(), totalRooms)
	}
	for _, k := range socks {
		s2.release(k)
		s2.handlers.Done()
	}
	s2.mu.Lock()
	leftRooms, leftSocks, leftPerIP, leftShares, leftTotal := len(s2.rooms), len(s2.socks), len(s2.perIP), len(s2.shares), s2.total
	s2.mu.Unlock()
	if leftRooms != 0 || leftSocks != 0 || leftPerIP != 0 || leftShares != 0 || leftTotal != 0 || s2.QuotaAccounts() != 0 {
		t.Fatalf("leaks after 1100 rooms: rooms=%d socks=%d perIP=%d shares=%d total=%d quotas=%d",
			leftRooms, leftSocks, leftPerIP, leftShares, leftTotal, s2.QuotaAccounts())
	}
}

func TestEntitlementBoundQuotaAndV2TunnelOverCapSiblings(t *testing.T) {
	lv := newLive(t, DefaultLimits())
	now := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	clk := &fakeClock{t: now}
	lv.s.traffic.now = clk.Now
	pub, priv := genEd25519(t)
	lv.s.Entitlements = &EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Now:          clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	// Quota.AccountOf is nil so rooms must automatically bind to their entitlement AccountID.
	lv.s.Quota = Quota{BytesPerSec: 500, BurstBytes: 1500}

	sign := func(accountID, nodeID string, capBytes uint64) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			Room:         "mesh_test",
			AccountID:    accountID,
			NodeID:       nodeID,
			RelayAllowed: true,
			CapBytes:     capBytes,
			ExpiresAt:    now.Add(time.Hour).Unix(),
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	idA, idB, idC := newID(t), newID(t), newID(t)
	tokA := sign("acct-ent-shared", idA.NodeID(), 3000)
	tokB := sign("acct-ent-shared", idB.NodeID(), 3000)
	tokC := sign("acct-ent-other", idC.NodeID(), 3000)
	nA := lv.uplinkWithAuth(t, idA, "Authorization", "Bearer "+tokA, "")
	nB := lv.uplinkWithAuth(t, idB, "Authorization", "Bearer "+tokB, "")
	nC := lv.uplinkWithAuth(t, idC, "Authorization", "Bearer "+tokC, "")

	if got := lv.s.RoomAccount(idA.NodeID()); got != "acct-ent-shared" {
		t.Fatalf("RoomAccount(A) = %q, want acct-ent-shared", got)
	}
	if got := lv.s.RoomAccount(idB.NodeID()); got != "acct-ent-shared" {
		t.Fatalf("RoomAccount(B) = %q, want acct-ent-shared", got)
	}
	// Pre-auth node-scoped placeholder buckets must have been released on entitlement rebind.
	if got := lv.s.QuotaAccounts(); got != 2 {
		t.Fatalf("QuotaAccounts after entitlement rebind = %d, want 2", got)
	}

	dialAuthClient := func(n *liveNode, tok string, size int) (*websocket.Conn, uint32) {
		t.Helper()
		u, _ := wire.WebSocketURL(lv.url, "/v1/client/"+n.id.NodeID())
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		c, _, err := websocket.Dial(ctx, u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
		})
		if err != nil {
			t.Fatalf("auth client dial %s: %v", n.id.NodeID(), err)
		}
		t.Cleanup(func() { c.CloseNow() })
		sid := n.nextOpen(t)
		n.data(t, sid, size)
		receive(t, c, size)
		return c, sid
	}
	dialAuthTunnel := func(nodeID, tok string) *websocket.Conn {
		t.Helper()
		u, _ := wire.WebSocketURL(lv.url, "/v2/tunnel/"+nodeID)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		ws, _, err := websocket.Dial(ctx, u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
		})
		if err != nil {
			t.Fatalf("auth tunnel dial %s: %v", nodeID, err)
		}
		t.Cleanup(func() { ws.CloseNow() })
		return ws
	}

	// 1) Shared post-auth byte quota across A and B bound via entitlement AccountID.
	cA, sidA := dialAuthClient(nA, tokA, 500)
	cB, sidB := dialAuthClient(nB, tokB, 500)
	cC, sidC := dialAuthClient(nC, tokC, 500)

	// Shared account has spent 1000/1500 burst bytes; A spends the remaining 500 cleanly.
	send(t, cA, 500)
	nA.nextFrame(t, sidA)

	// B's next 100 bytes exceed the entitlement-shared quota -> 4429.
	send(t, cB, 100)
	if got := readClose(t, cB); got != int(wire.CodeCaps) {
		t.Fatalf("over-quota session on B closed %d, want %d", got, wire.CodeCaps)
	}
	nB.wantClose(t, sidB, wire.CodeCaps)
	if st := lv.s.QuotaStats("acct-ent-shared"); st.ByteRejects != 1 {
		t.Fatalf("acct-ent-shared quota stats = %+v, want 1 byte reject", st)
	}
	// Isolated account C is unaffected.
	send(t, cC, 500)
	nC.nextFrame(t, sidC)
	if lv.s.QuotaRejects("acct-ent-other") != 0 {
		t.Fatalf("acct-ent-other rejects = %d, want 0", lv.s.QuotaRejects("acct-ent-other"))
	}
	cA.CloseNow()
	cC.CloseNow()

	// 2) Refill quota bucket and verify metered /v2/tunnel streams across sibling rooms end 4402
	// when the shared P10 entitlement CapBytes (3000, already 1500 used) is reached.
	clk.Add(10 * time.Second)
	tunA := dialAuthTunnel(idA.NodeID(), tokA)
	tunB := dialAuthTunnel(idB.NodeID(), tokB)
	sendFrame(t, tunA, wire.Frame{Type: wire.FrameOpen, SID: 1})
	upSidA := nA.nextOpen(t)
	nA.data(t, upSidA, 500) // total metered = 2000
	if f := readFrame(t, tunA); f.Type != wire.FrameData || f.SID != 1 || len(f.Payload) != 500 {
		t.Fatalf("tunA initial frame = %+v, want DATA sid=1 len=500", f)
	}

	sendFrame(t, tunB, wire.Frame{Type: wire.FrameOpen, SID: 1})
	upSidB := nB.nextOpen(t)
	nB.data(t, upSidB, 500) // total metered = 2500
	if f := readFrame(t, tunB); f.Type != wire.FrameData || f.SID != 1 || len(f.Payload) != 500 {
		t.Fatalf("tunB initial frame = %+v, want DATA sid=1 len=500", f)
	}

	// Sending 500 bytes on tunA reaches 3000/3000 CapBytes -> closes BOTH tunA and sibling tunB 4402.
	sendFrame(t, tunA, wire.Frame{Type: wire.FrameData, SID: 1, Payload: make([]byte, 500)})
	nA.nextFrame(t, upSidA)

	closeA := readFrame(t, tunA)
	if closeA.Type != wire.FrameClose || closeA.SID != 1 || closeA.CloseCode() != wire.CodeOverCap {
		t.Fatalf("tunA close = %+v (code %d), want CLOSE sid=1 code=%d", closeA, closeA.CloseCode(), wire.CodeOverCap)
	}
	closeB := readFrame(t, tunB)
	if closeB.Type != wire.FrameClose || closeB.SID != 1 || closeB.CloseCode() != wire.CodeOverCap {
		t.Fatalf("sibling tunB close = %+v (code %d), want CLOSE sid=1 code=%d", closeB, closeB.CloseCode(), wire.CodeOverCap)
	}

	// Clean teardown leaves zero rooms and zero quota buckets after refill + prune.
	tunA.CloseNow()
	tunB.CloseNow()
	nA.ws.CloseNow()
	nB.ws.CloseNow()
	nC.ws.CloseNow()
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
		if lv.s.Rooms() == 0 {
			break
		}
	}
	if lv.s.Rooms() != 0 {
		t.Fatalf("rooms after teardown = %d, want 0", lv.s.Rooms())
	}
	clk.Add(10 * time.Second)
	lv.s.PruneQuotas()
	if got := lv.s.QuotaAccounts(); got != 0 {
		t.Fatalf("QuotaAccounts after prune = %d, want 0", got)
	}
}

func TestV2TunnelRejectBucketDecaysAndSparesNodePromotionRejections(t *testing.T) {
	lv := newLive(t, DefaultLimits())
	clk := &fakeClock{t: time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)}
	lv.s.traffic.now = clk.Now
	lv.s.EnableV2Tunnel = true
	lv.s.MaxActivePerNode = 1
	lv.s.MaxTunnelStreams = 2
	lv.s.MaxTunnelRejectedOpens = 3

	id := newID(t)
	n := lv.uplink(id, true)
	tun := dialTunnel(t, lv, id.NodeID(), false)

	// Stream 1 becomes active and holds the single MaxActivePerNode slot.
	sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 1})
	up1 := n.nextOpen(t)
	n.data(t, up1, 16)
	if f := readFrame(t, tun); f.Type != wire.FrameData || f.SID != 1 {
		t.Fatalf("stream 1 initial frame = %+v, want DATA sid=1", f)
	}

	// 10 node-side promotion rejections (far past MaxTunnelRejectedOpens=3) must NOT kill the tunnel.
	for csid := uint32(10); csid < 20; csid++ {
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: csid})
		upSID := n.nextOpen(t)
		n.data(t, upSID, 8)
		if f := readFrame(t, tun); f.Type != wire.FrameClose || f.SID != csid || f.CloseCode() != wire.CodeCaps {
			t.Fatalf("promotion reject sid=%d got %+v (code %d), want CLOSE 4429", csid, f, f.CloseCode())
		}
		n.wantClose(t, upSID, wire.CodeCaps)
	}

	// Stream 1 is still healthy.
	sendFrame(t, tun, wire.Frame{Type: wire.FrameData, SID: 1, Payload: []byte("alive")})
	if f := n.nextFrame(t, up1); f.Type != wire.FrameData || string(f.Payload) != "alive" {
		t.Fatalf("stream 1 after promotion rejects = %+v, want DATA alive", f)
	}

	// Hold a second stream pending so MaxTunnelStreams=2 is full, then trigger 3 immediate
	// admission rejections (draining the burst of 3 without killing the tunnel).
	sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 2})
	_ = n.nextOpen(t)
	for csid := uint32(30); csid < 33; csid++ {
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: csid})
		if f := readFrame(t, tun); f.Type != wire.FrameClose || f.SID != csid || f.CloseCode() != wire.CodeCaps {
			t.Fatalf("burst reject sid=%d got %+v (code %d), want CLOSE 4429", csid, f, f.CloseCode())
		}
	}

	// Advancing the clock refills the reject bucket so spread-out rejections do not kill the tunnel.
	clk.Add(5 * time.Second)
	for csid := uint32(40); csid < 43; csid++ {
		sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: csid})
		if f := readFrame(t, tun); f.Type != wire.FrameClose || f.SID != csid || f.CloseCode() != wire.CodeCaps {
			t.Fatalf("post-decay reject sid=%d got %+v (code %d), want CLOSE 4429", csid, f, f.CloseCode())
		}
	}

	// One more immediate rejected open past the refilled burst closes the tunnel 4429.
	sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 43})
	if got := readClose(t, tun); got != int(wire.CodeCaps) {
		t.Fatalf("tunnel close past reject burst = %d, want %d", got, wire.CodeCaps)
	}
}
