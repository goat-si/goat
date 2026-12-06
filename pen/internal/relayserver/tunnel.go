package relayserver

import (
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// DefaultMaxTunnelStreams is the default cap on concurrent logical streams multiplexed over a
	// single /v2/tunnel/<nodeId> WebSocket when Server.MaxTunnelStreams is 0 and
	// Server.MaxActivePerNode is not raised above it.
	DefaultMaxTunnelStreams = ActiveMax
	// DefaultMaxTunnelRejectedOpens is the burst cap on rejected or self-evicted stream opens per
	// tunnel socket before the relay closes the tunnel with 4429 to stop OPEN/CLOSE churn.
	DefaultMaxTunnelRejectedOpens = 16
	// DefaultTunnelRejectedOpensPerSec is the refill rate (tokens/s) of each tunnel's rejected-open
	// decay bucket so sparse transient rejections never kill a healthy long-lived tunnel.
	DefaultTunnelRejectedOpensPerSec = 1
	// DefaultTunnelOpensPerSec and DefaultTunnelOpenBurst bound how fast a single tunnel socket
	// may send FrameOpen; past the bucket the tunnel closes with 4429.
	DefaultTunnelOpensPerSec = 64
	DefaultTunnelOpenBurst   = 128
)

func (s *Server) maxTunnelStreams() int {
	if s.MaxTunnelStreams > 0 {
		return s.MaxTunnelStreams
	}
	return max(DefaultMaxTunnelStreams, s.maxActivePerNode())
}

func (s *Server) maxTunnelRejectedOpens() int {
	return orDefault(s.MaxTunnelRejectedOpens, DefaultMaxTunnelRejectedOpens)
}

func (s *Server) tunnelOpenRate() (rate, burst float64) {
	rate = s.TunnelOpensPerSec
	if rate <= 0 {
		rate = DefaultTunnelOpensPerSec
	}
	burst = s.TunnelOpenBurst
	if burst <= 0 {
		burst = DefaultTunnelOpenBurst
	}
	return rate, burst
}

func (rm *room) allowTunnelOpen(t *sock) bool {
	rate, burst := rm.srv.tunnelOpenRate()
	now := rm.srv.traffic.clock()
	t.openBucket.refill(now, rate, burst)
	if t.openBucket.tokens < 1 {
		return false
	}
	t.openBucket.tokens--
	return true
}

func (rm *room) consumeTunnelReject(t *sock) bool {
	burst := float64(rm.srv.maxTunnelRejectedOpens())
	now := rm.srv.traffic.clock()
	t.rejectBucket.refill(now, DefaultTunnelRejectedOpensPerSec, burst)
	if t.rejectBucket.tokens < 1 {
		return false
	}
	t.rejectBucket.tokens--
	return true
}

// acceptTunnel admits a /v2/tunnel/<nodeId> WebSocket, or closes it 4404 when the node is offline.
func (rm *room) acceptTunnel(t *sock) bool {
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if t.closed {
		return false
	}
	if rm.uplink == nil {
		t.closed = true
		rm.srv.ended(t, wire.CodeOffline)
		t.out.close(wire.CodeOffline)
		return false
	}
	if !rm.checkClientAccount(t) {
		return false
	}
	t.streams = map[uint32]*sock{}
	if rm.tunnels == nil {
		rm.tunnels = map[*sock]struct{}{}
	}
	rm.tunnels[t] = struct{}{}
	rm.armIdle(t)
	rm.armJWTExpiry(t)
	if !rm.armEntitlementExpiry(t) {
		return false
	}
	return true
}

// onTunnelFrame processes one binary mux frame received from a /v2/tunnel/<nodeId> client.
// rm.mu held.
func (rm *room) onTunnelFrame(t *sock, b []byte) {
	f, err := wire.DecodeFrame(b)
	if err != nil {
		rm.closeTunnel(t, wire.CodeRelayProtocol, "relay", true)
		return
	}
	switch f.Type {
	case wire.FrameOpen:
		rm.openTunnelStream(t, f.SID)
	case wire.FrameData:
		if st := t.streams[f.SID]; st != nil {
			rm.onClientData(st, f.Payload)
		}
	case wire.FrameClose:
		st := t.streams[f.SID]
		if st == nil {
			return
		}
		code := f.CloseCode()
		if st.endedBy == "" {
			st.endedBy, st.endCode = "client", code
		}
		rm.closeTunnelStream(st, sendable(code), false)
		if code < 1000 || code > 4999 {
			code = 1000
		}
		if rm.uplink != nil {
			rm.sendClose(st, code)
		}
	default:
		rm.closeTunnel(t, wire.CodeRelayProtocol, "relay", true)
	}
}

// openTunnelStream admits one logical stream on tunnel t for clientSID. Every outbound FrameClose
// on t.out is reserved and charged against global/per-source memory budgets before admission or
// rejection. rm.mu held.
func (rm *room) openTunnelStream(t *sock, clientSID uint32) {
	if clientSID == 0 {
		rm.closeTunnel(t, wire.CodeRelayProtocol, "relay", true)
		return
	}
	if _, exists := t.streams[clientSID]; exists {
		rm.closeTunnel(t, wire.CodeRelayProtocol, "relay", true)
		return
	}
	if rm.uplink == nil {
		rm.closeTunnel(t, wire.CodeOffline, "uplink", false)
		return
	}
	if !rm.allowTunnelOpen(t) {
		rm.closeTunnel(t, wire.CodeCaps, "relay", true)
		return
	}
	// Reserve room for this stream's eventual CLOSE frame on the tunnel's own outbound queue
	// (charged to MaxQueued / MaxQueuedPerSource and bounded by SocketWindow+RelayHeadroom).
	if t.sent-t.acked+t.closeWire+closeFrameWire > SocketWindow+RelayHeadroom || !t.out.reserve(sessionFrameCost) {
		rm.closeTunnel(t, wire.CodeCaps, "relay", true)
		return
	}
	if len(t.streams) >= rm.srv.maxTunnelStreams() {
		rm.rejectTunnelStreamReserved(t, clientSID, wire.CodeCaps)
		return
	}
	if ok, code := rm.admit(t.control); !ok {
		rm.rejectTunnelStreamReserved(t, clientSID, code)
		return
	}
	up := rm.uplink
	if up.sent-up.acked+up.closeWire+sessionFrameWire > SocketWindow+RelayHeadroom || !up.out.reserve(2*sessionFrameCost) {
		rm.rejectTunnelStreamReserved(t, clientSID, wire.CodeCaps)
		return
	}
	evictedOwn := rm.makePendingRoomFor(t.ip, t)
	for range evictedOwn {
		if !rm.consumeTunnelReject(t) {
			up.out.unreserve(2 * sessionFrameCost)
			t.out.unreserve(sessionFrameCost)
			rm.closeTunnel(t, wire.CodeCaps, "relay", true)
			return
		}
	}
	roomSID := rm.nextSid()
	st := &sock{
		srv:        rm.srv,
		room:       rm,
		nodeID:     rm.nodeID,
		ip:         t.ip,
		role:       roleClient,
		out:        t.out,
		budget:     t.budget,
		tunnel:     t,
		clientSID:  clientSID,
		tunnelHeld: true,
		sid:        roomSID,
		held:       up,
		admitted:   rm.srv.traffic.clock(),
		control:    t.control,
	}
	up.closeWire += closeFrameWire
	t.closeWire += closeFrameWire
	rm.srv.trafficStart()
	rm.srv.trackTunnelStream(st, up)
	rm.order++
	st.order = rm.order
	rm.addPending(st)
	t.streams[clientSID] = st
	st.deadline = rm.afterPending(st)
	open := wire.Frame{Type: wire.FrameOpen, SID: roomSID}.Encode()
	up.out.pushReserved(open, sessionFrameCost)
	up.sent += uint64(len(open))
}

// rejectTunnelStreamReserved consumes the caller's sessionFrameCost reservation on t.out to emit
// a logical FrameClose, or unreserves and closes the tunnel 4429 once rejected opens exhaust the
// tunnel's decaying reject bucket. rm.mu held.
func (rm *room) rejectTunnelStreamReserved(t *sock, clientSID uint32, code uint16) {
	if !rm.consumeTunnelReject(t) {
		t.out.unreserve(sessionFrameCost)
		rm.closeTunnel(t, wire.CodeCaps, "relay", true)
		return
	}
	if f := rm.srv.Hooks.OnEnd; f != nil {
		f("client", code)
	}
	if t.closed {
		t.out.unreserve(sessionFrameCost)
		return
	}
	f := wire.CloseFrame(clientSID, code).Encode()
	t.out.pushReserved(f, sessionFrameCost)
	t.sent += uint64(len(f))
}

// closeTunnelStream tears down one logical stream on its tunnel, either emitting its reserved
// CLOSE frame toward the tunnel client or returning the reservation to t.out. rm.mu held.
func (rm *room) closeTunnelStream(st *sock, code uint16, notifyTunnel bool) {
	if st.closed {
		return
	}
	st.closed = true
	if st.deadline != nil {
		st.deadline.Stop()
	}
	rm.removeClient(st)
	t := st.tunnel
	if t != nil {
		delete(t.streams, st.clientSID)
	}
	st.endedAt = rm.srv.traffic.clock()
	if st.endedBy == "" {
		st.endedBy, st.endCode = "relay", code
	}
	rm.finishTunnelStreamTally(st)
	rm.srv.ended(st, code)
	if t == nil {
		return
	}
	if st.tunnelHeld {
		st.tunnelHeld = false
		t.closeWire -= closeFrameWire
		if notifyTunnel && !t.closed {
			f := wire.CloseFrame(st.clientSID, code).Encode()
			t.out.pushReserved(f, sessionFrameCost)
			t.sent += uint64(len(f))
		} else {
			t.out.unreserve(sessionFrameCost)
		}
	}
}

func (rm *room) finishTunnelStreamTally(st *sock) {
	t := st.tally
	if t != nil {
		st.tally = nil
		t.answered, t.admitted, t.ended, t.by, t.code = st.answered, st.admitted, st.endedAt, st.endedBy, st.endCode
	}
	if q := st.tallyQ; q != nil {
		st.tallyQ = nil
		q.endSession(st.sid)
	}
	if t != nil {
		if st.tunnel != nil {
			st.tunnel.out.endSession(st.sid)
		}
		t.release()
	}
}

func (s *Server) trackTunnelStream(st, up *sock) {
	if s.TrafficLog == nil {
		return
	}
	t := &sessionTally{srv: s, node: prefix(st.nodeID), listed: s.TrafficNodes[st.nodeID]}
	t.refs.Store(1)
	st.tally = t
	st.tunnel.out.track(st.sid, t)
	if up.out.track(st.sid, t) {
		st.tallyQ = up.out
	}
}

// closeTunnel tears down a /v2/tunnel socket and all of its open logical streams. rm.mu held.
func (rm *room) closeTunnel(t *sock, code uint16, by string, notifyUplink bool) {
	rm.closeTunnelWithUplinkCode(t, code, code, by, notifyUplink)
}

func (rm *room) closeTunnelWithUplinkCode(t *sock, closeCode, uplinkCode uint16, by string, notifyUplink bool) {
	if t.closed {
		return
	}
	t.closed = true
	if t.idle != nil {
		t.idle.Stop()
	}
	if t.entExpiry != nil {
		t.entExpiry.Stop()
	}
	if t.jwtExpiry != nil {
		t.jwtExpiry.Stop()
	}
	delete(rm.tunnels, t)
	for _, st := range t.streams {
		if !st.closed && st.endedBy == "" {
			st.endedBy, st.endCode = by, closeCode
		}
		rm.closeTunnelStream(st, closeCode, false)
		if notifyUplink && rm.uplink != nil {
			rm.sendClose(st, uplinkCode)
		}
	}
	clear(t.streams)
	rm.srv.ended(t, closeCode)
	t.out.close(closeCode)
}
