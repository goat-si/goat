package relay

import (
	"bytes"
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// PingInterval is the keepalive period for uplink and client sockets.
const PingInterval = 30 * time.Second

// TLSConfig, when set, replaces the system TLS settings for relay sockets (tests with a private CA).
var TLSConfig *tls.Config

func dialWS(ctx context.Context, wsURL string) (*websocket.Conn, error) {
	return dialWSWith(ctx, wsURL, nil)
}

// noRedirect makes an HTTP client stop at a redirect: the upgrade then fails, so a direct dial never sends a request
// anywhere but the published address.
var noRedirect = newDirectClient(nil)

// newDirectClient builds the direct listener's HTTP client; dial, when set, replaces its dialer (tests).
func newDirectClient(dial func(ctx context.Context, network, addr string) (net.Conn, error)) *http.Client {
	t := http.DefaultTransport.(*http.Transport).Clone()
	// No proxy either (HTTP_PROXY and friends): the request goes to the published address itself or nowhere.
	t.Proxy = nil
	// No idle pool: every direct dial is one WebSocket on its own connection, so a connection is never reused, and a
	// connect that finishes after its dial was cancelled (a path race loser) is closed instead of kept idle for the
	// transport's idle timeout. Go sends no "Connection: close" on an Upgrade request, so the upgrade is unchanged.
	t.DisableKeepAlives = true
	if dial != nil {
		t.DialContext = dial
	}
	return &http.Client{
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		Transport:     t,
	}
}

// relayHTTP is the HTTP client of relay sockets (a phone's or member's client sockets and a node's uplinks) when the
// caller names none: http.DefaultClient's transport (proxies from the environment, default redirects) without an idle
// pool. Every relay socket is one WebSocket on its own connection, so nothing is reused, and a connect that finishes
// after its dial was cancelled (a race loser) is closed instead of kept idle for the transport's idle timeout.
var relayHTTP = newRelayClient(nil)

// newRelayClient builds relayHTTP; dial, when set, replaces its dialer (tests).
func newRelayClient(dial func(ctx context.Context, network, addr string) (net.Conn, error)) *http.Client {
	t := http.DefaultTransport.(*http.Transport).Clone()
	t.DisableKeepAlives = true
	if dial != nil {
		t.DialContext = dial
	}
	t.DialContext = countHandshakes(t.DialContext)
	return &http.Client{
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		Transport:     t,
	}
}

func dialWSWith(ctx context.Context, wsURL string, client *http.Client) (*websocket.Conn, error) {
	return dialWSWithHeaders(ctx, wsURL, client, nil)
}

func dialWSWithHeaders(ctx context.Context, wsURL string, client *http.Client, headers http.Header) (*websocket.Conn, error) {
	c, _, err := dialWSWithHeadersStatus(ctx, wsURL, client, headers)
	return c, err
}

func dialWSWithHeadersStatus(ctx context.Context, wsURL string, client *http.Client, headers http.Header) (*websocket.Conn, int, error) {
	if client == nil {
		client = relayHTTP
		if TLSConfig != nil {
			client = &http.Client{
				CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
				Transport: &http.Transport{TLSClientConfig: TLSConfig, DisableKeepAlives: true,
					DialContext: countHandshakes((&net.Dialer{}).DialContext)},
			}
		}
	}
	opts := &websocket.DialOptions{CompressionMode: websocket.CompressionDisabled, HTTPClient: client}
	if len(headers) > 0 {
		opts.HTTPHeader = headers.Clone()
	}
	c, resp, err := websocket.Dial(ctx, wsURL, opts)
	status := 0
	if resp != nil {
		status = resp.StatusCode
	}
	if err != nil {
		if resp != nil && resp.Body != nil {
			b, _ := io.ReadAll(io.LimitReader(resp.Body, 256))
			resp.Body.Close()
			if bytes.Contains(bytes.ToLower(b), []byte("not-live-member")) {
				return nil, status, ErrNotLiveMember
			}
		}
		return nil, status, err
	}
	c.SetReadLimit(wire.MaxMessage + 64)
	return c, status, nil
}

// acker counts received relay bytes on arrival and acks every AckEvery bytes.
type acker struct {
	total, last uint64
}

func (a *acker) add(n int) (string, bool) {
	a.total += uint64(n)
	if a.total-a.last >= wire.AckEvery {
		a.last = a.total
		return wire.FormatAck(a.total), true
	}
	return "", false
}

// clientPingInterval is the clientConn keepalive ping period (overridden in tests).
var clientPingInterval = PingInterval

func pinger(ctx context.Context, c *websocket.Conn, every time.Duration) {
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			if err := c.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
				return
			}
		}
	}
}

// statusCode maps a websocket read error to a close code (1006 when the socket dropped).
func statusCode(err error) uint16 {
	if s := websocket.CloseStatus(err); s != -1 {
		return uint16(s)
	}
	return 1006
}

// maxCloseReason bounds a relay's close reason kept for messages (a WebSocket close reason is at
// most 123 bytes).
const maxCloseReason = 123

// relayRefusal maps a client or tunnel socket's read error to its close. The relay forwards a
// node's close with the code alone; a close that carries a reason is the relay refusing the
// socket itself at the upgrade (a missing, invalid or non-relaying entitlement), which relays send
// as 4401. That 4401 is not the node's "not admitted" (contract "Relay entitlement"): it is
// reported as 4403, so a path race goes on to the other relays and a joiner never reads it as a
// member's refusal (issue #4252).
func relayRefusal(err error) *CloseError {
	var ce websocket.CloseError
	if !errors.As(err, &ce) {
		return &CloseError{Code: statusCode(err)}
	}
	out := &CloseError{Code: uint16(ce.Code)}
	if ce.Reason == "" || out.Code != wire.CodeNotAdmitted {
		return out
	}
	out.Code, out.Reason = wire.CodeRelayAuth, printableReason(ce.Reason)
	return out
}

// printableReason keeps a relay's close reason for messages: printable ASCII only, bounded.
func printableReason(s string) string {
	b := make([]byte, 0, min(len(s), maxCloseReason))
	for i := 0; i < len(s) && len(b) < maxCloseReason; i++ {
		if c := s[i]; c >= 0x20 && c < 0x7f {
			b = append(b, c)
		}
	}
	if len(b) == 0 {
		return "refused"
	}
	return string(b)
}

// DialRaceTimeout bounds a whole race, whatever the caller's context allows.
const DialRaceTimeout = 15 * time.Second

// Trace receives one stage of a race: what happened, on which relay, and how long after the race
// started. Events: ws (socket connected), pong, answer (message 2 verified), bad answer (message 2
// did not verify), closed <code>, failed, winner, confirmed, loser closed, remembered offline (not dialed:
// pathrace.OfflineMemory).
type Trace func(event, relayURL string, since time.Duration)

type traceKey struct{}

// WithTrace returns ctx carrying t for the races run under it.
func WithTrace(ctx context.Context, t Trace) context.Context {
	return context.WithValue(ctx, traceKey{}, t)
}

// TraceOf returns the trace ctx carries, or nil.
func TraceOf(ctx context.Context) Trace {
	t, _ := ctx.Value(traceKey{}).(Trace)
	return t
}

type controlKey struct{}

// WithControl returns ctx under which Dial declares a control session to the relay (contract
// "Relay metering"): mesh sync, joins, account sessions and the GOAT 2 control services. Every
// other session is metered.
func WithControl(ctx context.Context) context.Context {
	return context.WithValue(ctx, controlKey{}, true)
}

// IsControl reports whether ctx declares a control session.
func IsControl(ctx context.Context) bool {
	on, _ := ctx.Value(controlKey{}).(bool)
	return on
}

type entitlementKey struct{}

// WithEntitlement returns ctx carrying a signed relay entitlement JWT to attach as
// "Authorization: Bearer <token>" on relay client and tunnel WebSocket upgrades.
// Tokens are never placed in URL query strings and are never sent on direct (DialDirect) dials.
func WithEntitlement(ctx context.Context, token string) context.Context {
	token = strings.TrimSpace(token)
	if token == "" {
		return ctx
	}
	return context.WithValue(ctx, entitlementKey{}, token)
}

// canSendEntitlementToWS reports whether wsURL is safe to receive a Bearer entitlement JWT:
// wss:// anywhere, or ws:// strictly on loopback (127.0.0.1, ::1, localhost) for local tests.
func canSendEntitlementToWS(wsURL string) bool {
	u, err := url.Parse(wsURL)
	if err != nil {
		return false
	}
	switch strings.ToLower(u.Scheme) {
	case "wss":
		return u.Hostname() != ""
	case "ws":
		host := u.Hostname()
		if strings.EqualFold(host, "localhost") {
			return true
		}
		ip := net.ParseIP(host)
		return ip != nil && ip.IsLoopback()
	default:
		return false
	}
}

// EntitlementOf returns the trimmed entitlement token carried by ctx, or "".
func EntitlementOf(ctx context.Context) string {
	if ctx == nil {
		return ""
	}
	tok, _ := ctx.Value(entitlementKey{}).(string)
	return strings.TrimSpace(tok)
}

// Tracer stamps events with the time since it was made; a nil Trace makes it a no-op.
func Tracer(t Trace) func(event, relayURL string) {
	start := time.Now()
	return func(event, relayURL string) {
		if t != nil {
			t(event, relayURL, time.Since(start))
		}
	}
}

// ClosedEvent names how a relay socket ended for a trace.
func ClosedEvent(err error) string {
	if code := CodeOf(err); code != 0 {
		return fmt.Sprintf("closed %d", code)
	}
	return "failed"
}

// DialEvent names a dial that did not connect: "cancelled" when the race had already ended
// (another relay won or the caller gave up), "failed" otherwise.
func DialEvent(ctx context.Context) string {
	if ctx.Err() != nil {
		return "cancelled"
	}
	return "failed"
}

// Racer holds one dialer's race options; the zero value uses the defaults.
type Racer struct {
	// Timeout bounds a whole race (DialRaceTimeout when zero).
	Timeout time.Duration
	// Settled, when set, is called once every socket of a race is resolved, with the relays whose
	// sockets connected and were closed with 1000.
	Settled func(closed []string)
	// Trace, when set, sees each stage of the race; when nil the context's trace (WithTrace) does.
	Trace Trace
}

var errLost = errors.New("relay: another relay answered first")

// DialRace races relays with the default options.
func DialRace(ctx context.Context, relays []string, nodeID string) (Conn, string, error) {
	return Racer{}.Dial(ctx, relays, nodeID)
}

// Dial opens one client socket per relay in parallel, sends ping on each and keeps the first
// that answers pong; every other socket that connects is closed with 1000 before any other byte.
// A relay where the node is offline closes 4404 before any pong, so it never wins. Losers finish
// their dial (an aborted handshake would reach the node as 1006) within the race's timeout.
func (rc Racer) Dial(ctx context.Context, relays []string, nodeID string) (Conn, string, error) {
	if len(relays) == 0 {
		return nil, "", errors.New("relay: no relays")
	}
	settled := rc.Settled
	timeout := rc.Timeout
	if timeout <= 0 {
		timeout = DialRaceTimeout
	}
	trace := rc.Trace
	if trace == nil {
		trace = TraceOf(ctx)
	}
	emit := Tracer(trace)
	type result struct {
		c   *clientConn
		url string
		err error
	}
	rctx, cancel := context.WithTimeout(ctx, timeout)
	decided := make(chan struct{})
	results := make(chan result, len(relays))
	for _, u := range relays {
		go func() {
			// The race pings each socket itself, so it always dials sockets of its own (never a tunnel session).
			// Watchdog starts only on the winning socket after DialRace completes.
			c, err := dialSocket(rctx, u, nodeID, nil, false)
			if err != nil {
				emit(DialEvent(rctx), u)
				results <- result{url: u, err: err}
				return
			}
			emit("ws", u)
			cc := c.(*clientConn)
			if err := cc.ws.Write(rctx, websocket.MessageText, []byte("ping")); err != nil {
				// A relay with no uplink for the node may close 4404 before the ping goes out;
				// report that close, as Send does.
				err := cc.closedWith()
				emit(ClosedEvent(err), u)
				results <- result{c: cc, url: u, err: err}
				return
			}
			select {
			case <-cc.pong:
				emit("pong", u)
				results <- result{c: cc, url: u}
			case <-cc.done:
				err := cc.in.terminal()
				if err == nil {
					err = &CloseError{Code: 1006}
				}
				emit(ClosedEvent(err), u)
				results <- result{url: u, err: err}
			case <-decided:
				results <- result{c: cc, url: u, err: errLost}
			case <-rctx.Done():
				results <- result{c: cc, url: u, err: rctx.Err()}
			}
		}()
	}
	finish := func(left int, closed []string) {
		for range left {
			if r := <-results; r.c != nil {
				r.c.Close(wire.CodeNormal)
				emit("loser closed", r.url)
				closed = append(closed, r.url)
			}
		}
		cancel()
		if settled != nil {
			settled(closed)
		}
	}
	var errs []error
	var closed []string
	for i := range relays {
		r := <-results
		if r.err == nil {
			emit("winner", r.url)
			close(decided)
			if r.c != nil {
				r.c.startWatchdog(clientPingInterval)
			}
			go finish(len(relays)-i-1, closed)
			return r.c, r.url, nil
		}
		if r.c != nil {
			r.c.Close(wire.CodeNormal)
			closed = append(closed, r.url)
		}
		errs = append(errs, r.err)
	}
	finish(0, closed)
	for _, err := range errs {
		if CodeOf(err) == wire.CodeOffline {
			return nil, "", err
		}
	}
	return nil, "", errs[len(errs)-1]
}

// Dial opens a client session to nodeID through the relay: on a shared tunnel when ctx carries Tunnels (WithTunnels)
// and the relay offers one, otherwise on a client socket of its own.
func Dial(ctx context.Context, relayURL, nodeID string) (Conn, error) {
	if t := tunnelsOf(ctx); t != nil {
		c, err := t.open(ctx, relayURL, nodeID, IsControl(ctx))
		if !errors.Is(err, errTunnelUnsupported) {
			return c, err
		}
	}
	return dialSocket(ctx, relayURL, nodeID, nil, true)
}

// DialDirect opens a client socket to a member's direct listener (contract "Direct listener"): as Dial, but the
// address comes from a member's record, so the dial follows no redirect.
func DialDirect(ctx context.Context, listenerURL, nodeID string) (Conn, error) {
	return dialSocket(ctx, listenerURL, nodeID, noRedirect, true)
}

// DialDirectVia is DialDirect through dial: the listener URL's host is handed to dial as is and never resolved by the
// system resolver (a MagicDNS name pinned by package magicdns). The client has the direct client's rules: no proxy, no
// redirect, no idle pool, no relay entitlement token.
func DialDirectVia(ctx context.Context, listenerURL, nodeID string, dial func(ctx context.Context, network, addr string) (net.Conn, error)) (Conn, error) {
	if dial == nil {
		return nil, errors.New("relay: DialDirectVia needs a dial function")
	}
	return dialSocket(ctx, listenerURL, nodeID, newDirectClient(dial), true)
}

func dialSocket(ctx context.Context, relayURL, nodeID string, client *http.Client, armWatchdog bool) (Conn, error) {
	u, err := wire.WebSocketURL(relayURL, "/v1/client/"+nodeID)
	if err != nil {
		return nil, err
	}
	if IsControl(ctx) {
		u += "?" + wire.ChannelParam + "=" + wire.ChannelControl
	}
	var headers http.Header
	// Never attach cloud relay entitlement tokens on direct peer ws:// dials (client == noRedirect)
	// or on cleartext non-loopback ws:// URLs.
	if client == nil && canSendEntitlementToWS(u) {
		if tok := EntitlementOf(ctx); tok != "" {
			headers = http.Header{"Authorization": {"Bearer " + tok}}
		}
	}
	var hs *handshake
	if client == nil {
		if hs, err = relayHandshakes.take(ctx, relayURL); err != nil {
			return nil, err
		}
		ctx = context.WithValue(ctx, handshakeKey{}, hs)
	}
	ws, err := dialWSWithHeaders(ctx, u, client, headers)
	if hs != nil {
		hs.done(err == nil)
	}
	if err != nil {
		return nil, err
	}
	every := clientPingInterval
	if every <= 0 {
		every = PingInterval
	}
	lctx, cancel := context.WithCancel(context.Background())
	c := &clientConn{ws: ws, in: newInbox(), ctx: lctx, cancel: cancel, done: make(chan struct{}), pong: make(chan struct{})}
	if armWatchdog {
		c.startWatchdog(every)
	}
	go c.readLoop()
	go pinger(lctx, ws, every)
	return c, nil
}

type clientConn struct {
	ws     *websocket.Conn
	in     *inbox
	ctx    context.Context
	cancel context.CancelFunc
	done   chan struct{}
	// pong closes on the first pong text (DialRace).
	pong     chan struct{}
	pongOnce sync.Once

	watchdogMu    sync.Mutex
	watchdog      *time.Timer
	watchdogEvery time.Duration

	mu     sync.Mutex
	closed bool
}

// startWatchdog arms an inbound-activity watchdog matching uplink.go (2 * every); any inbound
// message (text pong, binary frame, etc.) counts as life and resets the timer.
func (c *clientConn) startWatchdog(every time.Duration) {
	if every <= 0 {
		every = PingInterval
	}
	c.watchdogMu.Lock()
	defer c.watchdogMu.Unlock()
	if c.watchdog != nil {
		return
	}
	select {
	case <-c.ctx.Done():
		return
	default:
	}
	c.watchdogEvery = every
	c.watchdog = time.AfterFunc(2*every, func() {
		c.cancel()
		_ = c.ws.CloseNow()
	})
}

func (c *clientConn) heard() {
	c.watchdogMu.Lock()
	if c.watchdog != nil && c.watchdogEvery > 0 {
		c.watchdog.Reset(2 * c.watchdogEvery)
	}
	c.watchdogMu.Unlock()
}

func (c *clientConn) stopWatchdog() {
	c.watchdogMu.Lock()
	if c.watchdog != nil {
		c.watchdog.Stop()
		c.watchdog = nil
	}
	c.watchdogMu.Unlock()
}

func (c *clientConn) readLoop() {
	defer close(c.done)
	// The socket is closed when its reader ends, whatever ended it (see Uplink.runOnce): a network error leaves it
	// open otherwise, until the owner's Close or a GC.
	defer c.ws.CloseNow()
	defer c.stopWatchdog()
	defer c.cancel()
	var ack acker
	for {
		typ, p, err := c.ws.Read(c.ctx)
		if err != nil {
			c.in.fail(relayRefusal(err))
			return
		}
		c.heard()
		if typ != websocket.MessageBinary {
			if string(p) == "pong" {
				c.pongOnce.Do(func() { close(c.pong) })
			}
			continue
		}
		if s, ok := ack.add(len(p)); ok {
			if err := c.ws.Write(c.ctx, websocket.MessageText, []byte(s)); err != nil {
				c.in.fail(&CloseError{Code: 1006})
				return
			}
		}
		if !c.in.push(p) {
			go c.Close(wire.CodeTimeout)
			c.in.drop(&CloseError{Code: wire.CodeTimeout})
			return
		}
	}
}

func (c *clientConn) Send(p []byte) error {
	c.mu.Lock()
	closed := c.closed
	c.mu.Unlock()
	if closed {
		return ErrClosed
	}
	if err := c.ws.Write(c.ctx, websocket.MessageBinary, p); err != nil {
		return c.closedWith()
	}
	return nil
}

// closedWith is the close a failed write ran into: the code the socket's reader received (4404
// from a relay with no uplink for this node, for example), or 1006 when none arrives within 1 s.
func (c *clientConn) closedWith() error {
	select {
	case <-c.done:
	case <-time.After(time.Second):
	}
	if ce, ok := c.in.terminal().(*CloseError); ok {
		return ce
	}
	return &CloseError{Code: 1006}
}

func (c *clientConn) Recv(ctx context.Context) ([]byte, error) { return c.in.recv(ctx) }

func (c *clientConn) SetQueueLimit(n int) { c.in.setLimit(n) }

// Close sends a close frame with code and waits (bounded) for the socket to finish.
func (c *clientConn) Close(code uint16) error {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return nil
	}
	c.closed = true
	c.mu.Unlock()
	c.in.drop(ErrClosed)
	err := c.ws.Close(websocket.StatusCode(code), "")
	c.cancel()
	<-c.done
	if errors.Is(err, context.Canceled) {
		return nil
	}
	return nil
}
