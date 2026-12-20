package relay

import (
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// DirectLabel names the path of a session that came in on the direct listener (where a relay session names its
// relay URL): traffic, phone slots and the seen-on path read it.
const DirectLabel = "direct"

// The direct listener's caps (contract "Direct listener", v1.4): the relay's caps for one node, since a direct listener
// stands where the relay stood. DirectMaxConns and DirectMaxPerAddr bound TCP connections from accept, before any
// request is read, in all and per IP address (an IPv6 /64), so plain HTTP that never upgrades is bounded too. One
// member machine may hold every session (terminals, GOAT, ssh), so one address may hold all of them plus the pending
// ones; the rest stays for other addresses.
const (
	DirectMaxPending = 64
	// DirectMaxPendingPerAddr keeps one address from holding every pending slot.
	DirectMaxPendingPerAddr = DirectMaxPending / 2
	DirectMaxSessions       = 512
	DirectMaxConns          = 1024
	DirectMaxPerAddr        = DirectMaxSessions + DirectMaxPendingPerAddr
	DirectPendingTimeout    = 10 * time.Second
	// DirectFirstMessageTimeout bounds how long an upgraded socket may stay silent before the client's first message
	// (its Noise message 1, which a dialer sends at once): a silent socket gives its pending slot back after it.
	DirectFirstMessageTimeout = 3 * time.Second
	DirectIdleTimeout         = 90 * time.Second
	DirectWriteTimeout        = 10 * time.Second
	DirectCloseWait           = 2 * time.Second
	DirectFirstMessage        = 4096
	// DirectPingInterval, DirectPongTimeout, DirectLivenessTick and DirectLivenessStallThreshold pace the
	// listener's LivenessClock on an answered session: a WebSocket ping (RFC 6455 control frame, which every
	// client's WebSocket stack answers while it reads) every DirectPingInterval, anchored on the first unanswered
	// probe and ticked every DirectLivenessTick with local-stall exemption for monotonic or wall jumps >=
	// DirectLivenessStallThreshold. A dead direct link is detected in 3-4 s and torn down with TCP RST.
	DirectPingInterval           = 1 * time.Second
	DirectPongTimeout            = 3 * time.Second
	DirectLivenessTick           = 500 * time.Millisecond
	DirectLivenessStallThreshold = 1 * time.Second
)

// Handshakes are rate limited (owner decision 2026-12-04, default listener): each upgrade takes a token from its
// address's bucket (an IPv4 address, an IPv6 /64) and from the listener's, before any Noise work, and only a confirmed
// session whose key the node admits on its own terms gives both back (Authenticated; an account session, which any key
// may open, does not). So a peer that keeps handshaking without such a key gets HTTP 429 once its bucket is empty,
// while a paired client opening many sessions is never held back.
const (
	DirectHandshakeBurst       = 64
	DirectHandshakeRate        = 16 // tokens per second, per address
	DirectGlobalHandshakeBurst = 256
	DirectGlobalHandshakeRate  = 64 // tokens per second, in all
	// directMaxBuckets bounds the per-address buckets; past it a full (idle) bucket is forgotten for a new address,
	// and with none full the new address is refused.
	directMaxBuckets = 1024
)

// tokenBucket refills rate tokens per second up to burst.
type tokenBucket struct {
	tokens float64
	at     time.Time
}

func (b *tokenBucket) refill(now time.Time, burst, rate float64) {
	if d := now.Sub(b.at).Seconds(); d > 0 {
		b.tokens = min(burst, b.tokens+d*rate)
	}
	b.at = now
}

// DirectServer serves a node's direct listener: the client path of a relay (/v1/client/<nodeId>) for this node only,
// each WebSocket one session, so a client dials it exactly as it dials a relay where the node is online. Sessions go to
// Accept like an uplink's. The Noise layer authenticates: the listener admits sockets, never members.
type DirectServer struct {
	NodeID   string
	NoisePub string
	Accept   chan<- Conn
	// Ctx ends every socket and handoff when it is done (the daemon's run).
	Ctx context.Context
	// Logf, when set, logs refused sockets.
	Logf func(format string, args ...any)
	// PrivatePeersOnly closes, at accept and before any request is read, every TCP connection from a peer outside
	// the private networks (PrivatePeer).
	PrivatePeersOnly bool

	mu      sync.Mutex
	pending int
	active  int
	// live counts the goroutines a socket runs (its read loop, its close); Wait waits for none. stopping refuses
	// new sockets once Ctx is done, so nothing joins after Wait starts.
	live     int
	liveDone *sync.Cond
	stopping bool
	// upgraded, when set, runs right after a socket's upgrade, before it is registered (tests).
	upgraded func()
	// Now, when set, replaces time.Now for the handshake buckets (tests).
	Now func() time.Time
	// PingInterval and PongTimeout replace DirectPingInterval and DirectPongTimeout when above zero (tests).
	PingInterval, PongTimeout time.Duration
	// livenessTime replaces the system monotonic/wall clock and timers for direct-link liveness (tests).
	livenessTime livenessTimeSource

	// pendingByAddr counts pending sockets per address key (under mu).
	pendingByAddr map[string]int
	// buckets and global rate limit unanswered handshakes (under mu).
	buckets map[string]*tokenBucket
	global  *tokenBucket
}

func (s *DirectServer) now() time.Time {
	if s.Now != nil {
		return s.Now()
	}
	return time.Now()
}

func (s *DirectServer) keepalive() (every, wait time.Duration) {
	every, wait = DirectPingInterval, DirectPongTimeout
	if s.PingInterval > 0 {
		every = s.PingInterval
	}
	if s.PongTimeout > 0 {
		wait = s.PongTimeout
	}
	return every, wait
}

func (s *DirectServer) livenessClockSource() livenessTimeSource {
	if s.livenessTime != nil {
		return s.livenessTime
	}
	return newSystemLivenessTime()
}

// takeHandshake takes one token from key's bucket and the listener's; false (nothing taken) when either is empty.
func (s *DirectServer) takeHandshake(key string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := s.now()
	if s.global == nil {
		s.global = &tokenBucket{tokens: DirectGlobalHandshakeBurst, at: now}
		s.buckets = map[string]*tokenBucket{}
	}
	s.global.refill(now, DirectGlobalHandshakeBurst, DirectGlobalHandshakeRate)
	b := s.buckets[key]
	if b == nil {
		if len(s.buckets) >= directMaxBuckets && !s.forgetFullBucketLocked(now) {
			return false
		}
		b = &tokenBucket{tokens: DirectHandshakeBurst, at: now}
		s.buckets[key] = b
	}
	b.refill(now, DirectHandshakeBurst, DirectHandshakeRate)
	if b.tokens < 1 || s.global.tokens < 1 {
		return false
	}
	b.tokens--
	s.global.tokens--
	return true
}

// giveBackHandshake returns the token of a socket whose session the node authenticated (directConn.Authenticated).
func (s *DirectServer) giveBackHandshake(key string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.global != nil {
		s.global.tokens = min(DirectGlobalHandshakeBurst, s.global.tokens+1)
	}
	if b := s.buckets[key]; b != nil {
		b.tokens = min(DirectHandshakeBurst, b.tokens+1)
	}
}

// forgetFullBucketLocked drops one bucket that has refilled to its burst (an address that is idle); false if none has.
func (s *DirectServer) forgetFullBucketLocked(now time.Time) bool {
	for k, b := range s.buckets {
		b.refill(now, DirectHandshakeBurst, DirectHandshakeRate)
		if b.tokens >= DirectHandshakeBurst {
			delete(s.buckets, k)
			return true
		}
	}
	return false
}

// enter counts one request's upgrade as live from before the upgrade until leave, so Wait also waits for a socket
// the HTTP server already let go (hijacked) and that is not registered yet; false once the server is stopping.
func (s *DirectServer) enter() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.stopping || s.Ctx != nil && s.Ctx.Err() != nil {
		return false
	}
	s.live++
	return true
}

func (s *DirectServer) leave() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.live--
	if s.live == 0 && s.liveDone != nil {
		s.liveDone.Broadcast()
	}
}

// goLive runs f as one of the server's socket goroutines; false (f not run) once Wait has started, and for a new
// socket (fresh) also once Ctx is done.
func (s *DirectServer) goLive(fresh bool, f func()) bool {
	s.mu.Lock()
	if s.stopping || fresh && s.Ctx != nil && s.Ctx.Err() != nil {
		s.mu.Unlock()
		return false
	}
	s.live++
	s.mu.Unlock()
	go func() {
		defer func() {
			s.mu.Lock()
			s.live--
			if s.live == 0 && s.liveDone != nil {
				s.liveDone.Broadcast()
			}
			s.mu.Unlock()
		}()
		f()
	}()
	return true
}

// Wait stops taking sockets and returns once every socket's goroutines have ended; call it after Ctx is done (each
// socket then closes within DirectCloseWait).
func (s *DirectServer) Wait() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.stopping = true
	if s.liveDone == nil {
		s.liveDone = sync.NewCond(&s.mu)
	}
	for s.live > 0 {
		s.liveDone.Wait()
	}
}

// Listen caps the TCP connections ln hands out (DirectMaxConns in all, DirectMaxPerAddr per address), counted from
// accept until the connection closes, hijacked WebSockets included.
func (s *DirectServer) Listen(ln net.Listener) net.Listener {
	return &directListener{Listener: ln, perAddr: map[string]int{}, privateOnly: s.PrivatePeersOnly}
}

var (
	carrierGradeNAT = netip.MustParsePrefix("100.64.0.0/10")
)

// PrivatePeer reports a peer address on a private network: loopback, RFC 1918 and fc00::/7 (Tailscale's
// fd7a:115c:a1e0::/48 included), link-local, and 100.64.0.0/10 (Tailscale's IPv4 range).
func PrivatePeer(remote string) bool {
	ap, err := netip.ParseAddrPort(remote)
	if err != nil {
		return false
	}
	ip := ap.Addr().WithZone("").Unmap()
	return ip.IsLoopback() || ip.IsPrivate() || ip.IsLinkLocalUnicast() || carrierGradeNAT.Contains(ip)
}

// Server is the HTTP server for a listener from Listen: bounded headers and request reads and writes, no keep-alive
// (each request is one upgrade or one answer). An upgraded socket keeps its own idle and write timeouts.
func (s *DirectServer) Server() *http.Server {
	srv := &http.Server{
		Handler:           s,
		ReadHeaderTimeout: DirectPendingTimeout,
		ReadTimeout:       DirectPendingTimeout,
		WriteTimeout:      DirectWriteTimeout,
		IdleTimeout:       DirectPendingTimeout,
		MaxHeaderBytes:    8 << 10,
	}
	srv.SetKeepAlivesEnabled(false)
	// Each request knows its TCP connection, so a session's close can cut the socket itself (directConn.Close).
	srv.ConnContext = func(ctx context.Context, c net.Conn) context.Context {
		return context.WithValue(ctx, rawConnKey{}, c)
	}
	return srv
}

type rawConnKey struct{}

// ServeHTTP answers node discovery and health requests and upgrades this node's client path.
func (s *DirectServer) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	switch r.URL.Path {
	case "/v1/node":
		if r.Method != http.MethodGet {
			w.Header().Set("Allow", http.MethodGet)
			http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]string{"node": s.NodeID, "noisePub": s.NoisePub})
		return
	case "/healthz":
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]any{"ok": true, "direct": true})
		return
	case "/v1/client/" + s.NodeID:
	default:
		http.NotFound(w, r)
		return
	}
	if r.Header.Get("Upgrade") == "" {
		http.Error(w, "websocket only", http.StatusUpgradeRequired)
		return
	}
	key := addrKey(r.RemoteAddr)
	if !s.takeHandshake(key) {
		s.logf("direct: refused a socket from %s (handshake rate)", key)
		http.Error(w, "busy", http.StatusTooManyRequests)
		return
	}
	if !s.enter() {
		http.Error(w, "stopping", http.StatusServiceUnavailable)
		return
	}
	if !s.reserve(key) {
		// Not counted while it logs and answers: a slow log or client never holds up Wait.
		s.leave()
		s.logf("direct: refused a socket from %s (busy)", addrKey(r.RemoteAddr))
		http.Error(w, "busy", http.StatusTooManyRequests)
		return
	}
	defer s.leave()
	ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{
		CompressionMode: websocket.CompressionDisabled,
		// No browser reaches a node's direct port with a page of its own; the Noise layer authenticates.
		InsecureSkipVerify: true,
	})
	if err != nil {
		s.mu.Lock()
		s.unpendLocked(key)
		s.mu.Unlock()
		return
	}
	// Until the node answers, a client may send one message of DirectFirstMessage bytes at most.
	ws.SetReadLimit(DirectFirstMessage)
	if s.upgraded != nil {
		s.upgraded()
	}
	base := s.Ctx
	if base == nil {
		base = context.Background()
	}
	ctx, cancel := context.WithCancel(base)
	raw, _ := r.Context().Value(rawConnKey{}).(net.Conn)
	c := &directConn{s: s, ws: ws, raw: raw, key: key, in: newInbox(), ctx: ctx, cancel: cancel, done: make(chan struct{}), pingStop: make(chan struct{}), state: directPending}
	c.idle.Store(time.AfterFunc(DirectIdleTimeout, func() { c.Close(wire.CodeTimeout) }))
	c.wait.Store(time.AfterFunc(DirectPendingTimeout, func() {
		if c.isPending() {
			c.Close(wire.CodeTimeout)
		}
	}))
	c.first.Store(time.AfterFunc(DirectFirstMessageTimeout, func() {
		if c.isPending() {
			c.Close(wire.CodeTimeout)
		}
	}))
	context.AfterFunc(ctx, func() { c.Close(wire.CodeOffline) })
	if !s.goLive(true, c.readLoop) {
		// The node is stopping: this socket never starts.
		close(c.done)
		c.ended()
		return
	}
	handoff := time.NewTimer(DirectPendingTimeout)
	defer handoff.Stop()
	select {
	case s.Accept <- c:
	case <-c.done:
	case <-ctx.Done():
	case <-handoff.C:
		c.Close(wire.CodeTimeout)
	}
	// The handler returns at once; the hijacked socket lives on in c.
}

func (s *DirectServer) logf(format string, args ...any) {
	if s.Logf != nil {
		s.Logf(format, args...)
	}
}

// reserve takes a pending slot for one new socket.
func (s *DirectServer) reserve(key string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.pending >= DirectMaxPending || s.pendingByAddr[key] >= DirectMaxPendingPerAddr {
		return false
	}
	if s.pendingByAddr == nil {
		s.pendingByAddr = map[string]int{}
	}
	s.pending++
	s.pendingByAddr[key]++
	return true
}

// unpendLocked gives back one pending slot of key's (the caller holds s.mu).
func (s *DirectServer) unpendLocked(key string) {
	s.pending--
	if s.pendingByAddr[key]--; s.pendingByAddr[key] <= 0 {
		delete(s.pendingByAddr, key)
	}
}

// Counts reports the pending and answered sockets (tests).
func (s *DirectServer) Counts() (pending, active int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.pending, s.active
}

// addrKey is a remote address's IP without its zone, or its /64 for IPv6.
func addrKey(remote string) string {
	host, _, err := net.SplitHostPort(remote)
	if err != nil {
		host = remote
	}
	if i := strings.IndexByte(host, '%'); i >= 0 {
		host = host[:i]
	}
	ip := net.ParseIP(host)
	if ip == nil {
		return host
	}
	if ip4 := ip.To4(); ip4 != nil {
		return ip4.String()
	}
	return ip.Mask(net.CIDRMask(64, 128)).String() + "/64"
}

type directListener struct {
	net.Listener
	mu          sync.Mutex
	total       int
	perAddr     map[string]int
	privateOnly bool
}

func (l *directListener) Accept() (net.Conn, error) {
	for {
		c, err := l.Listener.Accept()
		if err != nil {
			return nil, err
		}
		if l.privateOnly && !PrivatePeer(c.RemoteAddr().String()) {
			c.Close()
			continue
		}
		key := addrKey(c.RemoteAddr().String())
		l.mu.Lock()
		full := l.total >= DirectMaxConns || l.perAddr[key] >= DirectMaxPerAddr
		if !full {
			l.total++
			l.perAddr[key]++
		}
		l.mu.Unlock()
		if full {
			c.Close()
			continue
		}
		return &directTCP{Conn: c, l: l, key: key}, nil
	}
}

type directTCP struct {
	net.Conn
	l    *directListener
	key  string
	once sync.Once
}

func (c *directTCP) Close() error {
	c.once.Do(func() {
		c.l.mu.Lock()
		c.l.total--
		if c.l.perAddr[c.key]--; c.l.perAddr[c.key] <= 0 {
			delete(c.l.perAddr, c.key)
		}
		c.l.mu.Unlock()
	})
	return c.Conn.Close()
}

// SetLinger forwards SO_LINGER to the underlying TCP connection so dead-link teardown can emit TCP RST.
func (c *directTCP) SetLinger(sec int) error {
	if lc, ok := c.Conn.(lingerSetter); ok {
		return lc.SetLinger(sec)
	}
	return nil
}

// Unwrap exposes the underlying net.Conn to wrapper walkers (e.g. abortConnRST).
func (c *directTCP) Unwrap() net.Conn { return c.Conn }

type directState int

const (
	directPending directState = iota
	directActive
	directReleased
)

// directConn is one direct session: the node's side of a client socket. Its slot state changes only under s.mu, so
// a socket gives back exactly the slot it holds, once, whatever closes it.
type directConn struct {
	s  *DirectServer
	ws *websocket.Conn
	// raw is the TCP connection under ws (nil only when the server was not made by Server).
	raw net.Conn
	// key is the client's address key (addrKey), whose handshake token the node's answer gives back.
	key    string
	in     *inbox
	ctx    context.Context
	cancel context.CancelFunc
	// done closes when the read loop has ended.
	done chan struct{}
	// pingStop closes inside stopTimers so graceful Close stops pinger immediately without sending pings.
	pingStop     chan struct{}
	pingStopOnce sync.Once
	// idle, wait and first are set before the timers can fire and read from their own callbacks too, hence atomic.
	idle atomic.Pointer[time.Timer]
	wait atomic.Pointer[time.Timer]
	// first closes a socket whose client sent nothing within DirectFirstMessageTimeout; its first message stops it.
	first atomic.Pointer[time.Timer]

	state     directState // under s.mu
	got       int         // the client's messages before the node answered; read loop only
	closeOnce sync.Once
	authOnce  sync.Once
}

// Authenticated gives the socket's handshake token back, once: the node calls it for a confirmed session whose key it
// admitted on its own terms (a member, a listed client, a pairing or join with its invite's psk). An account session,
// which any key may open, keeps its token spent, so a peer cannot win tokens back by finishing handshakes.
func (c *directConn) Authenticated() {
	c.authOnce.Do(func() { c.s.giveBackHandshake(c.key) })
}

func (c *directConn) isPending() bool {
	c.s.mu.Lock()
	defer c.s.mu.Unlock()
	return c.state == directPending
}

// answer moves the socket from pending to active once; false when it is released or the active cap is reached.
func (c *directConn) answer() (ok, first bool) {
	c.s.mu.Lock()
	defer c.s.mu.Unlock()
	switch c.state {
	case directActive:
		return true, false
	case directReleased:
		return false, false
	}
	if c.s.active >= DirectMaxSessions {
		return false, true
	}
	c.state = directActive
	c.s.unpendLocked(c.key)
	c.s.active++
	return true, true
}

// release gives back the socket's slot; only the first call does anything.
func (c *directConn) release() {
	c.s.mu.Lock()
	defer c.s.mu.Unlock()
	switch c.state {
	case directPending:
		c.s.unpendLocked(c.key)
	case directActive:
		c.s.active--
	default:
		return
	}
	c.state = directReleased
}

func (c *directConn) readLoop() {
	defer close(c.done)
	for {
		typ, p, err := c.ws.Read(c.ctx)
		if err != nil {
			// The client closed or the socket dropped: what it sent before stays readable, then its close code.
			c.in.fail(&CloseError{Code: statusCode(err)})
			c.ended()
			return
		}
		c.idle.Load().Reset(DirectIdleTimeout)
		if typ != websocket.MessageBinary {
			if string(p) == "ping" {
				if c.write(websocket.MessageText, []byte("pong")) != nil {
					c.in.fail(&CloseError{Code: 1006})
					c.ended()
					return
				}
				continue
			}
			if _, ok := wire.ParseAck(string(p)); ok {
				// The client's acks pace a relay's window; here TCP does that.
				continue
			}
			c.in.drop(&CloseError{Code: 1003})
			c.Close(1003)
			return
		}
		if len(p) == 0 {
			// No Noise message is empty; an empty one would cost the queue nothing per entry.
			c.in.drop(&CloseError{Code: wire.CodeCrypto})
			c.Close(wire.CodeCrypto)
			return
		}
		if c.isPending() {
			// The relay's rule: before the node answers, one message (the read limit holds it to 4096 bytes).
			if c.got++; c.got > 1 {
				c.in.drop(&CloseError{Code: wire.CodeTimeout})
				c.Close(wire.CodeTimeout)
				return
			}
			c.first.Load().Stop()
		}
		if !c.in.push(p) {
			c.in.drop(&CloseError{Code: wire.CodeTimeout})
			c.Close(wire.CodeTimeout)
			return
		}
	}
}

// write sends one message, failing when a write stalls past DirectWriteTimeout.
func (c *directConn) write(typ websocket.MessageType, p []byte) error {
	ctx, cancel := context.WithTimeout(c.ctx, DirectWriteTimeout)
	defer cancel()
	return c.ws.Write(ctx, typ, p)
}

func (c *directConn) Send(p []byte) error {
	ok, first := c.answer()
	if !ok {
		if first {
			c.Close(wire.CodeCaps)
			return &CloseError{Code: wire.CodeCaps}
		}
		return ErrClosed
	}
	if first {
		c.wait.Load().Stop()
		c.ws.SetReadLimit(wire.MaxMessage)
		// Answered: from now on the listener checks the client is still there. Counted as one of the socket's
		// goroutines, so Wait waits for it; it ends with the socket's context.
		c.s.goLive(false, c.pinger)
	}
	if err := c.write(websocket.MessageBinary, p); err != nil {
		c.Close(wire.CodeTimeout)
		return &CloseError{Code: wire.CodeOffline}
	}
	return nil
}

func (c *directConn) Recv(ctx context.Context) ([]byte, error) { return c.in.recv(ctx) }

// pinger drives LivenessClock on an answered direct session: sends a WebSocket ping every DirectPingInterval,
// anchors on the first unanswered probe, ticks every DirectLivenessTick while ignoring local stalls >= 1 s,
// and aborts a confirmed dead link with TCP RST (4408) without waiting for a graceful close handshake.
func (c *directConn) pinger() {
	every, wait := c.s.keepalive()
	tick := livenessTickInterval(wait)
	ts := c.s.livenessClockSource()
	lc := NewLivenessClock(wait, DirectLivenessStallThreshold)

	for {
		waitCh, stopWait := ts.After(every)
		select {
		case <-c.pingStop:
			stopWait()
			return
		case <-c.ctx.Done():
			stopWait()
			return
		case <-waitCh:
			stopWait()
		}

		mono, wall := ts.Now()
		lc.OnProbeSent(mono, wall)

		pingCtx, pingCancel := context.WithCancel(c.ctx)
		pongCh := make(chan error, 1)
		go func() { pongCh <- c.ws.Ping(pingCtx) }()

		answered := false
		pingActive := pongCh
		for !answered {
			tickCh, stopTick := ts.After(tick)
			select {
			case <-c.done:
				stopTick()
				pingCancel()
				if pingActive != nil {
					<-pingActive
				}
				return
			case <-c.pingStop:
				stopTick()
				pingCancel()
				if pingActive != nil {
					<-pingActive
				}
				return
			case <-c.ctx.Done():
				stopTick()
				pingCancel()
				if pingActive != nil {
					<-pingActive
				}
				return
			case err := <-pingActive:
				stopTick()
				pingCancel()
				pingActive = nil
				if err == nil {
					m, w := ts.Now()
					lc.OnPong(m, w)
					answered = true
					continue
				}
				// If coder/websocket already closed the connection (peer graceful Close or local Close),
				// return without abortDead so readLoop preserves unread frames and the peer's close code.
				if isPingConnClosed(err) {
					return
				}
				// For any other write error, wait for readLoop (c.done) to deliver buffered frames/close
				// code while LivenessClock continues bounding a wedged socket until cutoff.
			case <-tickCh:
				stopTick()
				m, w := ts.Now()
				if dead, _ := lc.Tick(m, w); dead {
					if c.ctx.Err() == nil {
						c.s.logf("direct: a session from %s did not answer a ping within %v; aborting with RST", c.key, wait)
						// Emit TCP RST BEFORE cancelling pingCtx so coder/websocket cannot close with FIN first.
						c.abortDead(wire.CodeTimeout)
					}
					pingCancel()
					if pingActive != nil {
						<-pingActive
					}
					return
				}
			}
		}
	}
}

func (c *directConn) SetQueueLimit(n int) { c.in.setLimit(n) }

// Relay is DirectLabel: this session came in on the direct listener.
func (c *directConn) Relay() string { return DirectLabel }

// PeerKey is the client's address key (IPv4 address or IPv6 /64) for per-source admission bounds.
func (c *directConn) PeerKey() string { return c.key }

func (c *directConn) stopTimers() {
	c.pingStopOnce.Do(func() {
		if c.pingStop != nil {
			close(c.pingStop)
		}
	})
	if t := c.idle.Load(); t != nil {
		t.Stop()
	}
	if t := c.wait.Load(); t != nil {
		t.Stop()
	}
	if t := c.first.Load(); t != nil {
		t.Stop()
	}
}

// cut closes the TCP connection and ends the read loop's context.
func (c *directConn) cut() {
	if c.raw != nil {
		c.raw.Close()
	} else {
		c.ws.CloseNow()
	}
	c.cancel()
}

// cutRST aborts the underlying TCP connection immediately with TCP RST (SO_LINGER=0) and ends the context.
func (c *directConn) cutRST() {
	if c.raw != nil {
		_ = abortConnRST(c.raw)
	} else {
		c.ws.CloseNow()
	}
	c.cancel()
}

// abortDead tears down a confirmed dead link immediately: releases the slot, stamps the terminal error before
// closing so readLoop waking on RST cannot report 1006, stops timers, and sends TCP RST instead of FIN.
func (c *directConn) abortDead(code uint16) {
	c.closeOnce.Do(func() {
		c.release()
		c.in.drop(&CloseError{Code: code})
		c.stopTimers()
		c.cutRST()
	})
}

// ended gives the slot back after the socket itself ended, keeping what the client sent before for the node to read.
func (c *directConn) ended() {
	c.closeOnce.Do(func() {
		c.release()
		c.stopTimers()
		c.cut()
	})
}

// Close gives the slot back at once and closes the socket in the background: the close frame with code goes out, and
// a peer that does not finish the close handshake within DirectCloseWait is cut, so no caller waits on a peer.
func (c *directConn) Close(code uint16) error {
	c.closeOnce.Do(func() {
		c.release()
		c.in.drop(ErrClosed)
		c.stopTimers()
		closing := func() {
			// The library's own close waits for the peer and its CloseNow waits for that close, so the cut closes the
			// TCP connection under it, which also gives back its place in the listener's caps.
			cut := time.AfterFunc(DirectCloseWait, c.cut)
			c.ws.Close(websocket.StatusCode(code), "")
			cut.Stop()
			c.cut()
		}
		if !c.s.goLive(false, closing) {
			// The server is past Wait's start: cut now.
			c.cut()
		}
	})
	return nil
}
