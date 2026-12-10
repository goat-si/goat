package relay

import (
	"context"
	"errors"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Tunnels shares multiplexed client tunnels (contract "Multiplexed tunnel (v2)", GET /v2/tunnel/<nodeId>): one
// WebSocket per relay, node and channel carries every client session a dialer opens there, so a session after the
// first costs an OPEN frame instead of a new socket.
//
// Support is learned without slowing a dial: while a relay is not known to offer tunnels, Dial takes a socket of its
// own (/v1/client) and starts one background probe, a tunnel whose ping must be answered with pong. A relay that
// refuses the upgrade (404 while its feature switch is off), or upgrades but does not answer the ping, is probed again
// after UnsupportedFor. Once a probe passed, later dials there open tunnel sessions (the probe's tunnel among them).
//
// Dial uses a Tunnels only when its context carries one (WithTunnels): the phone client sets it, the node does not.
type Tunnels struct {
	// IdleClose is how long a tunnel without sessions stays open (TunnelIdleClose when zero).
	IdleClose time.Duration
	// UnsupportedFor is how long a relay that refused a tunnel is not probed again (TunnelUnsupportedFor when zero).
	UnsupportedFor time.Duration
	// ProbeTimeout bounds a probe (the upgrade and its pong) and the upgrade of a shared tunnel (DialRaceTimeout when
	// zero).
	ProbeTimeout time.Duration
	// Entitlement, when set, returns a signed relay entitlement JWT attached as
	// "Authorization: Bearer <token>" on /v2/tunnel WebSocket upgrades when ctx carries none.
	// Tokens are never placed in URL query strings.
	Entitlement func() string

	mu     sync.Mutex
	socks  map[string]*tunnelSock    // by socket URL
	relays map[string]*tunnelSupport // by relay URL
}

type tunnelSupport struct {
	supported  bool
	probing    bool
	retryAfter time.Time
}

const (
	TunnelIdleClose      = 30 * time.Second
	TunnelUnsupportedFor = time.Hour
	// tunnelStaleAfter: a tunnel that received nothing for this long (its relay answers the ping every PingInterval)
	// or across a device sleep takes no new session; a fresh one is dialed and the old one ends with its sessions.
	tunnelStaleAfter = PingInterval + 15*time.Second
	tunnelSleepGap   = 2 * time.Second
)

// NewTunnels makes an empty set of tunnels.
func NewTunnels() *Tunnels {
	return &Tunnels{socks: map[string]*tunnelSock{}, relays: map[string]*tunnelSupport{}}
}

type tunnelsKey struct{}

// WithTunnels returns ctx under which Dial opens client sessions on t's tunnels where the relay offers them.
func WithTunnels(ctx context.Context, t *Tunnels) context.Context {
	return context.WithValue(ctx, tunnelsKey{}, t)
}

func tunnelsOf(ctx context.Context) *Tunnels {
	t, _ := ctx.Value(tunnelsKey{}).(*Tunnels)
	return t
}

// Retire stops every open tunnel from taking new sessions; each ends once its sessions have. Call it when the network
// path changed: a socket on the old path may be dead without knowing it yet.
func (t *Tunnels) Retire() {
	t.mu.Lock()
	socks := make([]*tunnelSock, 0, len(t.socks))
	for k, s := range t.socks {
		delete(t.socks, k)
		socks = append(socks, s)
	}
	t.mu.Unlock()
	for _, s := range socks {
		s.retire()
	}
}

// Supported reports whether a probe found that relayURL offers tunnels.
func (t *Tunnels) Supported(relayURL string) bool {
	t.mu.Lock()
	defer t.mu.Unlock()
	st := t.relays[wire.RelayKey(relayURL)]
	return st != nil && st.supported
}

var errTunnelUnsupported = errors.New("relay: no multiplexed tunnel at this relay")

// tunnelDial, when set, replaces the tunnel client's dialer (tests).
var tunnelDial func(ctx context.Context, network, addr string) (net.Conn, error)

// tunnelHTTPClient makes the tunnel upgrade requests. Keep-alive is off: an upgraded socket leaves the pool anyway, and
// a refused one (404) leaves no idle connection behind.
func tunnelHTTPClient() *http.Client {
	tr := http.DefaultTransport.(*http.Transport).Clone()
	tr.DisableKeepAlives = true
	if TLSConfig != nil {
		tr.TLSClientConfig = TLSConfig
	}
	if tunnelDial != nil {
		tr.DialContext = tunnelDial
	}
	return &http.Client{
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		Transport:     tr,
	}
}

func (t *Tunnels) idleClose() time.Duration {
	if t.IdleClose > 0 {
		return t.IdleClose
	}
	return TunnelIdleClose
}

func (t *Tunnels) unsupportedFor() time.Duration {
	if t.UnsupportedFor > 0 {
		return t.UnsupportedFor
	}
	return TunnelUnsupportedFor
}

func (t *Tunnels) markUnsupported(relayURL string) {
	t.mu.Lock()
	st := t.support(relayURL)
	st.supported = false
	st.retryAfter = time.Now().Add(t.unsupportedFor())
	t.mu.Unlock()
}

// support is relayURL's entry; t.mu held.
func (t *Tunnels) support(relayURL string) *tunnelSupport {
	st := t.relays[wire.RelayKey(relayURL)]
	if st == nil {
		st = &tunnelSupport{}
		t.relays[wire.RelayKey(relayURL)] = st
	}
	return st
}

func (t *Tunnels) entitlementToken(ctx context.Context) string {
	if tok := EntitlementOf(ctx); tok != "" {
		return tok
	}
	if t != nil && t.Entitlement != nil {
		return strings.TrimSpace(t.Entitlement())
	}
	return ""
}

func (t *Tunnels) newSock(u, relayURL string) *tunnelSock {
	return &tunnelSock{t: t, key: u, relayURL: relayURL, ready: make(chan struct{}), done: make(chan struct{}),
		streams: map[uint32]*tunnelStream{}}
}

// probe opens a tunnel at relayURL in the background and keeps it (for IdleClose) when the relay answers its ping.
func (t *Tunnels) probe(u, relayURL, entitlement string) {
	s := t.newSock(u, relayURL)
	t.mu.Lock()
	if t.socks[u] != nil {
		t.support(relayURL).probing = false
		t.mu.Unlock()
		return
	}
	t.socks[u] = s
	t.mu.Unlock()
	timeout := t.ProbeTimeout
	if timeout <= 0 {
		timeout = DialRaceTimeout
	}
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	if entitlement != "" {
		ctx = WithEntitlement(ctx, entitlement)
	}
	s.connect(ctx, true)
	t.mu.Lock()
	st := t.support(relayURL)
	st.probing = false
	if s.setupErr == nil {
		st.supported = true
	} else if st.retryAfter.IsZero() || time.Now().After(st.retryAfter) {
		// Not refused (the relay was unreachable, busy or the node offline): try again on a later dial, not at once.
		st.retryAfter = time.Now().Add(PingInterval)
	}
	t.mu.Unlock()
	if s.setupErr == nil {
		s.armIdleIfEmpty()
	}
}

// open returns a new logical session to nodeID on a tunnel at relayURL, or errTunnelUnsupported when the relay is not
// known to offer one (the caller dials a socket instead; a probe may start). Any other error is the session's.
func (t *Tunnels) open(ctx context.Context, relayURL, nodeID string, control bool) (Conn, error) {
	u, err := wire.WebSocketURL(relayURL, "/v2/tunnel/"+nodeID)
	if err != nil {
		return nil, err
	}
	if control {
		u += "?" + wire.ChannelParam + "=" + wire.ChannelControl
	}
	for attempt := 0; attempt < 3; attempt++ {
		t.mu.Lock()
		st := t.support(relayURL)
		if !st.supported {
			if !st.probing && time.Now().After(st.retryAfter) {
				st.probing = true
				go t.probe(u, relayURL, t.entitlementToken(ctx))
			}
			t.mu.Unlock()
			return nil, errTunnelUnsupported
		}
		s := t.socks[u]
		if s == nil {
			s = t.newSock(u, relayURL)
			t.socks[u] = s
			t.mu.Unlock()
			go t.connectShared(ctx, s)
		} else {
			t.mu.Unlock()
		}
		select {
		case <-s.ready:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
		if err := ctx.Err(); err != nil {
			return nil, err // ready and given up at once: select picks either, the dial is over
		}
		if s.setupErr != nil {
			return nil, s.setupErr
		}
		if c, ok := s.openStream(); ok {
			return c, nil
		}
		// The tunnel ended or went stale between lookup and open: take or make another.
		t.mu.Lock()
		if t.socks[u] == s {
			delete(t.socks, u)
		}
		t.mu.Unlock()
	}
	// Tunnels here keep ending as soon as they open: this dial takes a socket of its own.
	return nil, errTunnelUnsupported
}

// connectShared dials s for every session that will wait on it, not only for the dial that created it: the upgrade
// keeps ctx's values (its entitlement) but not its cancellation, and has a deadline of its own (ProbeTimeout, else
// DialRaceTimeout). A creating dial that is given up (a path race the direct path won, a cancelled open) then no longer
// sends the other waiting sessions to client sockets of their own; each waiter still returns on its own context.
// Once up, the tunnel starts its idle close (or ends, if Retire came during the upgrade) unless a session took it:
// every dial that waited for it may have been given up meanwhile.
func (t *Tunnels) connectShared(ctx context.Context, s *tunnelSock) {
	timeout := t.ProbeTimeout
	if timeout <= 0 {
		timeout = DialRaceTimeout
	}
	dctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), timeout)
	defer cancel()
	s.connect(dctx, false)
	if s.setupErr == nil {
		s.armIdleIfEmpty()
	}
}

type tunnelSock struct {
	t        *Tunnels
	key      string
	relayURL string

	ready    chan struct{} // closes when connect finished (setupErr says how)
	setupErr error

	ws     *websocket.Conn
	ctx    context.Context
	cancel context.CancelFunc
	done   chan struct{} // closes when the reader ended
	pong   chan struct{}

	mu       sync.Mutex
	streams  map[uint32]*tunnelStream
	nextSID  uint32
	ended    bool  // the socket is gone
	retired  bool  // takes no new session
	endErr   error // what ended it
	lastRecv time.Time
	idle     *time.Timer
}

// connect dials the tunnel socket. ctx bounds the dial only; the socket lives until it idles out or fails.
func (s *tunnelSock) connect(ctx context.Context, verify bool) {
	defer close(s.ready)
	fail := func(err error) {
		s.setupErr = err
		s.t.mu.Lock()
		if s.t.socks[s.key] == s {
			delete(s.t.socks, s.key)
		}
		s.t.mu.Unlock()
	}
	opts := &websocket.DialOptions{CompressionMode: websocket.CompressionDisabled, HTTPClient: tunnelHTTPClient()}
	if canSendEntitlementToWS(s.key) {
		if tok := s.t.entitlementToken(ctx); tok != "" {
			opts.HTTPHeader = http.Header{"Authorization": {"Bearer " + tok}}
		}
	}
	ws, res, err := websocket.Dial(ctx, s.key, opts)
	if err != nil {
		if res != nil && res.StatusCode >= 400 && res.StatusCode < 500 &&
			res.StatusCode != http.StatusTooManyRequests &&
			res.StatusCode != http.StatusUnauthorized &&
			res.StatusCode != http.StatusForbidden {
			// 404 while the relay's switch is off; auth (401/403) and rate-limit (429) refusals are transient.
			s.t.markUnsupported(s.relayURL)
			fail(errTunnelUnsupported)
			return
		}
		// The relay could not be reached at all: a socket per session would not do better, but it decides.
		fail(errTunnelUnsupported)
		return
	}
	ws.SetReadLimit(wire.MaxMessage + 64)
	s.ws = ws
	s.ctx, s.cancel = context.WithCancel(context.Background())
	s.pong = make(chan struct{}, 1)
	s.lastRecv = time.Now()
	go s.readLoop()
	go pinger(s.ctx, ws, PingInterval)
	defer s.endIfRetiredAndEmpty()
	if !verify {
		return
	}
	// The first tunnel at a relay proves the relay speaks the contract's tunnel: ping is answered with pong.
	if err := ws.Write(ctx, websocket.MessageText, []byte("ping")); err == nil {
		select {
		case <-s.pong:
			return
		case <-s.done:
		case <-ctx.Done():
			// Upgraded but no pong in time: not the contract's tunnel (or not usable), probed again after UnsupportedFor.
			s.t.markUnsupported(s.relayURL)
			s.end(wire.CodeNormal, ctx.Err())
			fail(ctx.Err())
			return
		}
	}
	select {
	case <-s.done:
	case <-ctx.Done():
		s.end(wire.CodeNormal, ctx.Err())
		fail(ctx.Err())
		return
	}
	if code := CodeOf(s.endErr); code == wire.CodeOffline {
		// A tunnel to an offline node closes 4404 at once: the contract's answer, and the session's.
		fail(&CloseError{Code: code})
		return
	}
	s.t.markUnsupported(s.relayURL)
	fail(errTunnelUnsupported)
}

func (s *tunnelSock) readLoop() {
	defer close(s.done)
	// As clientConn.readLoop: a tunnel the network cut is closed here, since the pool drops it without a Close.
	defer s.ws.CloseNow()
	defer s.cancel()
	var ack acker
	for {
		typ, p, err := s.ws.Read(s.ctx)
		if err != nil {
			s.fail(relayRefusal(err))
			return
		}
		s.mu.Lock()
		s.lastRecv = time.Now()
		s.mu.Unlock()
		if typ != websocket.MessageBinary {
			if string(p) == "pong" {
				select {
				case s.pong <- struct{}{}:
				default:
				}
			}
			continue
		}
		if a, ok := ack.add(len(p)); ok {
			if err := s.write(websocket.MessageText, []byte(a)); err != nil {
				s.fail(&CloseError{Code: 1006})
				return
			}
		}
		f, err := wire.DecodeFrame(p)
		if err != nil || (f.Type != wire.FrameData && f.Type != wire.FrameClose) {
			// The relay never sends OPEN or a reserved type to a client: a protocol error ends the tunnel.
			s.end(wire.CodeRelayProtocol, &CloseError{Code: wire.CodeRelayProtocol})
			return
		}
		s.mu.Lock()
		st := s.streams[f.SID]
		s.mu.Unlock()
		if st == nil {
			continue // a frame for a session this side already closed
		}
		if f.Type == wire.FrameClose {
			st.closedByPeer(f.CloseCode())
			continue
		}
		if !st.in.push(f.Payload) {
			st.Close(wire.CodeTimeout)
			st.in.drop(&CloseError{Code: wire.CodeTimeout})
		}
	}
}

// fail ends every session of the tunnel with err (the socket's close code, 1006 when it dropped).
func (s *tunnelSock) fail(err error) {
	s.mu.Lock()
	if s.endErr == nil {
		s.endErr = err
	}
	s.ended = true
	streams := s.streams
	s.streams = map[uint32]*tunnelStream{}
	if s.idle != nil {
		s.idle.Stop()
	}
	s.mu.Unlock()
	for _, st := range streams {
		st.in.fail(err)
	}
	s.t.mu.Lock()
	if s.t.socks[s.key] == s {
		delete(s.t.socks, s.key)
	}
	s.t.mu.Unlock()
}

// tunnelWriteTimeout bounds one write on a tunnel (the contract's limit for one write, "Relay limits"). Every session
// shares the socket's writer, so a write that stalls (a blackholed network) would hold up all of them.
var tunnelWriteTimeout = 10 * time.Second

// write sends one message; a write that does not finish in time ends the tunnel at once, so every session on it fails
// (and releases its waiters and the node's slots) instead of waiting behind the stalled writer.
func (s *tunnelSock) write(typ websocket.MessageType, p []byte) error {
	// The tunnel fails with 4408 before its socket is cut, so every session sees the stall, not the cut.
	stall := time.AfterFunc(tunnelWriteTimeout, func() {
		s.fail(&CloseError{Code: wire.CodeTimeout})
		_ = s.ws.CloseNow()
		s.cancel()
	})
	err := s.ws.Write(s.ctx, typ, p)
	stall.Stop()
	return err
}

// end closes the socket with code and fails its sessions with err.
// end fails every session of the tunnel and takes it out of the pool at once; the WebSocket close handshake runs
// behind it. That handshake waits up to 5 s for its write and 5 s for the relay's answer, and a tunnel that sat through
// a background stay usually answers nothing: Retire (the phone's EvictTunnelSessions on every foreground resume), a
// dial that finds a stale tunnel and the close of a retired tunnel's last session must not wait for it.
func (s *tunnelSock) end(code uint16, err error) {
	s.fail(err)
	go func() {
		_ = s.ws.Close(websocket.StatusCode(code), "")
		s.cancel()
	}()
}

func (s *tunnelSock) retire() {
	s.mu.Lock()
	s.retired = true
	s.mu.Unlock()
	select {
	case <-s.ready:
		if s.setupErr == nil {
			s.endIfRetiredAndEmpty()
		}
	default:
		// Still connecting: connect (and connectShared's idle arm after it) sees retired and ends it once the socket
		// is up. Marked first, so an upgrade finishing in between is ended by one side or the other.
	}
}

func (s *tunnelSock) endIfRetiredAndEmpty() {
	s.mu.Lock()
	endNow := s.retired && !s.ended && len(s.streams) == 0
	s.mu.Unlock()
	if endNow {
		s.end(wire.CodeNormal, ErrClosed)
	}
}

// openStream admits one session on the tunnel: a fresh clientSID and its OPEN frame.
func (s *tunnelSock) openStream() (Conn, bool) {
	s.mu.Lock()
	now := time.Now()
	since := now.Sub(s.lastRecv)
	wall := now.Round(0).Sub(s.lastRecv.Round(0))
	if s.ended || s.retired || since > tunnelStaleAfter || wall-since > tunnelSleepGap {
		s.retired = true
		s.mu.Unlock()
		s.endIfRetiredAndEmpty()
		return nil, false
	}
	for {
		s.nextSID++
		if s.nextSID != 0 && s.streams[s.nextSID] == nil {
			break
		}
	}
	st := &tunnelStream{sock: s, sid: s.nextSID, in: newInbox()}
	s.streams[st.sid] = st
	if s.idle != nil {
		s.idle.Stop()
		s.idle = nil
	}
	s.mu.Unlock()
	if err := s.write(websocket.MessageBinary, wire.Frame{Type: wire.FrameOpen, SID: st.sid}.Encode()); err != nil {
		s.forget(st)
		return nil, false
	}
	return st, true
}

// forget drops st from the tunnel; the last session gone starts the tunnel's idle close (or ends a retired tunnel).
func (s *tunnelSock) forget(st *tunnelStream) {
	s.mu.Lock()
	if s.streams[st.sid] == st {
		delete(s.streams, st.sid)
	}
	s.mu.Unlock()
	s.armIdleIfEmpty()
}

// armIdleIfEmpty starts the idle close of a tunnel without sessions (a retired one ends at once).
func (s *tunnelSock) armIdleIfEmpty() {
	s.mu.Lock()
	if len(s.streams) > 0 || s.ended {
		s.mu.Unlock()
		return
	}
	if s.retired {
		s.mu.Unlock()
		s.end(wire.CodeNormal, ErrClosed)
		return
	}
	if s.idle != nil {
		s.idle.Stop()
	}
	s.idle = time.AfterFunc(s.t.idleClose(), func() {
		s.mu.Lock()
		quiet := len(s.streams) == 0 && !s.ended
		if quiet {
			s.retired = true
		}
		s.mu.Unlock()
		if quiet {
			s.t.mu.Lock()
			if s.t.socks[s.key] == s {
				delete(s.t.socks, s.key)
			}
			s.t.mu.Unlock()
			s.end(wire.CodeNormal, ErrClosed)
		}
	})
	s.mu.Unlock()
}

// tunnelStream is one client session on a tunnel: a Conn like a client socket.
type tunnelStream struct {
	sock *tunnelSock
	sid  uint32
	in   *inbox

	mu     sync.Mutex
	closed bool
}

func (c *tunnelStream) Send(p []byte) error {
	c.mu.Lock()
	closed := c.closed
	c.mu.Unlock()
	if closed {
		return ErrClosed
	}
	if ce, ok := c.in.terminal().(*CloseError); ok {
		// The node or the relay already closed this session.
		return ce
	}
	if err := c.sock.write(websocket.MessageBinary, wire.Frame{Type: wire.FrameData, SID: c.sid, Payload: p}.Encode()); err != nil {
		return c.closedWith()
	}
	return nil
}

// closedWith is the close a failed write ran into: the session's own close, or the tunnel's.
func (c *tunnelStream) closedWith() error {
	select {
	case <-c.sock.done:
	case <-time.After(time.Second):
	}
	if ce, ok := c.in.terminal().(*CloseError); ok {
		return ce
	}
	return &CloseError{Code: 1006}
}

func (c *tunnelStream) Recv(ctx context.Context) ([]byte, error) { return c.in.recv(ctx) }

func (c *tunnelStream) SetQueueLimit(n int) { c.in.setLimit(n) }

// closedByPeer ends the session with the code the node or the relay closed it with.
func (c *tunnelStream) closedByPeer(code uint16) {
	c.in.fail(&CloseError{Code: code})
	c.sock.forget(c)
}

// Close ends this session only (CLOSE on the tunnel); the tunnel and its other sessions stay.
func (c *tunnelStream) Close(code uint16) error {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return nil
	}
	c.closed = true
	c.mu.Unlock()
	c.in.drop(ErrClosed)
	s := c.sock
	s.mu.Lock()
	live := !s.ended && s.streams[c.sid] == c
	s.mu.Unlock()
	if live {
		_ = s.write(websocket.MessageBinary, wire.CloseFrame(c.sid, code).Encode())
	}
	s.forget(c)
	return nil
}
