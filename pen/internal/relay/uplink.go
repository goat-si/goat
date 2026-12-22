package relay

import (
	"context"
	"crypto/ed25519"
	"errors"
	"fmt"
	"math/rand/v2"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// ErrReplaced is returned by Uplink.Run when a newer uplink for this nodeId took over (4409).
var ErrReplaced = errors.New("relay: uplink replaced by a newer one (4409)")

// ErrNotLiveMember is a hosted relay refusing this node because it is not a live member.
// The uplink parks itself and retries with backoff. Direct LAN and Tailscale sessions are not on this socket.
var ErrNotLiveMember = errors.New("relay: not-live-member")

// errSilent ends an uplink that received nothing for two ping intervals: the path died without a
// close (sleep, a dropped NAT mapping), and writes alone would not notice for minutes.
var errSilent = errors.New("relay sent nothing for two ping intervals")

// AuthTimeout bounds the wait for the relay's challenge.
const AuthTimeout = 10 * time.Second

// MaxSessions bounds the live sessions one uplink carries. A relay that keeps the contract admits
// at most 128 pending and 256 active sessions per node (and operators may raise per-node caps),
// so only an excessive or misbehaving relay gets here; the node then refuses the OPEN (4429)
// instead of holding a session's state for each one it is sent.
const MaxSessions = 512

// Uplink is the node's authenticated socket at /v1/node/<nodeId>; it demuxes relay sessions.
type Uplink struct {
	RelayURL string
	ID       *ident.Identity
	// OnState is called with true after each authentication and false when the socket drops.
	OnState func(up bool)
	// OnPong is called with the time from the uplink's last ping to the relay's pong.
	OnPong func(rtt time.Duration)
	// Entitlement, when set, is called before each dial attempt and returns the signed Ed25519
	// JWT entitlement token to attach as "Authorization: Bearer <token>" on the WebSocket upgrade
	// request. Returning "" sends no entitlement header. Tokens are never placed in URL query
	// strings or logged.
	Entitlement func() string
	// OnAuthRejected, when set, is called when the relay rejects a WebSocket dial with HTTP 401
	// or 403 (e.g. expired or pre-register entitlement JWT) so the daemon can trigger a bounded
	// entitlement refresh.
	OnAuthRejected func(status int)
	// OnNotLiveMember is called when the relay answers not-live-member. Only this uplink parks.
	OnNotLiveMember func()
	// Headers, when set, is called before each dial attempt and returns extra HTTP headers for
	// the WebSocket upgrade request.
	Headers func() http.Header
	Logf    func(format string, args ...any)

	// MinBackoff and MaxBackoff bound the reconnect delay (0.5 s doubling to 30 s by default).
	MinBackoff, MaxBackoff time.Duration
	// ReplacedBackoff, when above zero, keeps Run going after a 4409 (a newer uplink for this nodeId took over): it
	// waits ReplacedBackoff, doubling up to ReplacedMaxBackoff (each delay drawn from the upper half of its step), and
	// dials again. A node whose uplink a stale socket or a brief overlap replaced so heals by itself, while two nodes
	// that share an identity take turns at that calm pace instead of fighting at MinBackoff. The step goes back to
	// ReplacedBackoff only after an uplink lasted 2*ReplacedMaxBackoff before it was replaced; Redial skips the wait.
	// Zero keeps the strict behavior: Run returns ErrReplaced.
	ReplacedBackoff, ReplacedMaxBackoff time.Duration
	// OnReplaced, when set, is called after each 4409 that Run outlives, with the wait before the next dial.
	OnReplaced func(retryIn time.Duration)
	// PingInterval is the keepalive period (relay.PingInterval when zero).
	PingInterval time.Duration

	accept chan Conn
	// kick asks Run to reconnect at once (Redial); drop ends the current socket.
	kick chan struct{}
	mu   sync.Mutex
	drop context.CancelFunc
	// redials counts Redial calls (mu). A dial notes it before it reads the entitlement and headers; when it changed
	// by the time the socket would go live, the socket was built from stale credentials and ends at once.
	redials uint64
	// cur is the authenticated socket's demuxer while one is up (RefreshAuth); mu guards it.
	cur *mux
	// replaced is whether the last socket that was up ended 4409 (Replaced).
	replaced atomic.Bool
}

// NewUplinkInto builds an uplink whose sessions arrive on accept (shared by several uplinks).
func NewUplinkInto(relayURL string, id *ident.Identity, accept chan Conn) *Uplink {
	u := NewUplink(relayURL, id)
	u.accept = accept
	return u
}

// NewUplink builds an uplink for id at relayURL.
func NewUplink(relayURL string, id *ident.Identity) *Uplink {
	return &Uplink{RelayURL: relayURL, ID: id, accept: make(chan Conn, MaxSessions), kick: make(chan struct{}, 1),
		MinBackoff: 500 * time.Millisecond, MaxBackoff: 30 * time.Second}
}

// Redial drops the current socket, if any, and reconnects at once without backoff (after the
// machine woke, the old socket is likely dead and a write would take minutes to notice).
// A dial still in flight (no live socket yet) ends as soon as it would come up, so the next dial reads the
// entitlement and headers again: a sign-in or a changed entitlement during a dial is never lost.
func (u *Uplink) Redial() {
	u.mu.Lock()
	u.redials++
	u.mu.Unlock()
	select {
	case u.kick <- struct{}{}:
	default:
	}
	u.mu.Lock()
	drop := u.drop
	u.mu.Unlock()
	if drop != nil {
		drop()
	}
}

// Replaced reports whether the last socket that was up ended because the relay took a newer uplink of this node (4409)
// and not because it was lost. It is settled before OnState(false).
func (u *Uplink) Replaced() bool { return u.replaced.Load() }

// Accept returns the next relay session (an OPEN).
func (u *Uplink) Accept(ctx context.Context) (Conn, error) {
	select {
	case c := <-u.accept:
		return c, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func (u *Uplink) logf(format string, args ...any) {
	if u.Logf != nil {
		u.Logf(format, args...)
	}
}

// Run keeps the uplink connected until ctx ends or, when ReplacedBackoff is zero, the relay replaces it (ErrReplaced).
func (u *Uplink) Run(ctx context.Context) error {
	backoff := u.MinBackoff
	var replacedStep time.Duration
	for {
		start := time.Now()
		err := u.runOnce(ctx)
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if errors.Is(err, ErrReplaced) {
			if u.ReplacedBackoff <= 0 {
				return err
			}
			replacedStep = u.nextReplacedStep(replacedStep, time.Since(start))
			delay := replacedStep/2 + time.Duration(rand.Int64N(int64(replacedStep/2)+1))
			u.logf("uplink: replaced by another uplink for this node (4409); dialing again in %v", delay.Round(time.Millisecond))
			if u.OnReplaced != nil {
				u.OnReplaced(delay)
			}
			if !u.wait(ctx, delay) {
				return ctx.Err()
			}
			backoff = u.MinBackoff
			continue
		}
		select {
		case <-u.kick:
			u.logf("uplink: redialing at once")
			backoff = u.MinBackoff
			continue
		default:
		}
		if time.Since(start) > 10*time.Second {
			backoff = u.MinBackoff
		}
		delay := backoff/2 + time.Duration(rand.Int64N(int64(backoff/2)+1))
		u.logf("uplink: %v; reconnecting in %v", err, delay.Round(time.Millisecond))
		t := time.NewTimer(delay)
		select {
		case <-ctx.Done():
			t.Stop()
			return ctx.Err()
		case <-u.kick:
			t.Stop()
			backoff = u.MinBackoff
			continue
		case <-t.C:
		}
		backoff = min(backoff*2, u.MaxBackoff)
	}
}

// nextReplacedStep is the step after a 4409 that ended an uplink which ran for lasted: ReplacedBackoff first and after
// an uplink that held for 2*ReplacedMaxBackoff, else the previous step doubled up to ReplacedMaxBackoff.
func (u *Uplink) nextReplacedStep(prev, lasted time.Duration) time.Duration {
	ceiling := max(u.ReplacedMaxBackoff, u.ReplacedBackoff)
	if prev == 0 || lasted > 2*ceiling {
		return u.ReplacedBackoff
	}
	return min(prev*2, ceiling)
}

// wait sleeps for d unless Redial cuts it short; false when ctx ended first.
func (u *Uplink) wait(ctx context.Context, d time.Duration) bool {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-u.kick:
		u.logf("uplink: redialing at once")
	case <-t.C:
	}
	return true
}

// AnswerChallenge builds signPub || sig for the uplink challenge.
func AnswerChallenge(id *ident.Identity, relayOrigin string, challenge []byte) []byte {
	sig := ed25519.Sign(id.SignPriv, wire.ChallengeMessage(relayOrigin, id.NodeID(), challenge))
	return append(append([]byte(nil), id.SignPub...), sig...)
}

func (u *Uplink) runOnce(ctx context.Context) error {
	nodeID := u.ID.NodeID()
	wsURL, err := wire.WebSocketURL(u.RelayURL, "/v1/node/"+nodeID)
	if err != nil {
		return err
	}
	origin, err := wire.RelayOrigin(u.RelayURL)
	if err != nil {
		return err
	}
	u.mu.Lock()
	redials := u.redials
	u.mu.Unlock()
	var headers http.Header
	if u.Headers != nil {
		if h := u.Headers(); len(h) > 0 {
			headers = h.Clone()
		}
	}
	if u.Entitlement != nil {
		if tok := strings.TrimSpace(u.Entitlement()); tok != "" && !strings.ContainsAny(tok, "\r\n") {
			if headers == nil {
				headers = make(http.Header, 1)
			}
			headers.Set("Authorization", "Bearer "+tok)
		}
	}
	dctx, dcancel := context.WithTimeout(ctx, AuthTimeout)
	ws, status, err := dialWSWithHeadersStatus(dctx, wsURL, nil, headers)
	if err != nil {
		dcancel()
		if errors.Is(err, ErrNotLiveMember) {
			if u.OnNotLiveMember != nil {
				u.OnNotLiveMember()
			}
			return err
		}
		if (status == http.StatusForbidden || status == http.StatusUnauthorized) && u.OnAuthRejected != nil {
			u.OnAuthRejected(status)
		}
		return err
	}
	// Every way out closes the socket. coder/websocket closes it by itself only for a close frame or a context that
	// ends during a read; a read or write that fails on the network (the relay's connection cut without a close)
	// returns with the connection still open, which kept one (CLOSED) socket per drop until a GC finalized it.
	defer ws.CloseNow()
	typ, challenge, err := ws.Read(dctx)
	dcancel()
	if err != nil {
		ws.CloseNow()
		return fmt.Errorf("challenge: %w", err)
	}
	if typ != websocket.MessageBinary || len(challenge) != 32 {
		ws.Close(websocket.StatusCode(wire.CodeRelayProtocol), "")
		return errors.New("challenge: not 32 binary bytes")
	}
	lctx, cancel := context.WithCancel(ctx)
	defer cancel()
	u.mu.Lock()
	u.drop = cancel
	stale := u.redials != redials
	u.mu.Unlock()
	defer func() {
		u.mu.Lock()
		u.drop = nil
		u.mu.Unlock()
	}()
	if stale {
		// Redial ran during the dial: Run finds its kick and dials again at once with fresh credentials.
		ws.CloseNow()
		return errors.New("redial requested during the dial")
	}
	if err := ws.Write(lctx, websocket.MessageBinary, AnswerChallenge(u.ID, origin, challenge)); err != nil {
		ws.CloseNow()
		return err
	}
	// Any message counts as life: the relay may hold a pong behind a slow write.
	every := u.pingInterval()
	var silent atomic.Bool
	deadline := time.AfterFunc(2*every, func() {
		silent.Store(true)
		cancel()
	})
	defer deadline.Stop()
	m := &mux{ws: ws, ctx: lctx, sessions: map[uint32]*muxConn{}, heard: func() { deadline.Reset(2 * every) },
		relay: u.RelayURL, onPong: u.OnPong, authWait: map[string]chan string{}}
	u.mu.Lock()
	u.cur = m
	u.mu.Unlock()
	defer func() {
		u.mu.Lock()
		if u.cur == m {
			u.cur = nil
		}
		u.mu.Unlock()
	}()
	if u.OnState != nil {
		u.OnState(true)
		defer u.OnState(false)
	}
	go m.pinger(every)
	err = m.readLoop(u.accept, len(challenge))
	if silent.Load() && ctx.Err() == nil {
		ws.CloseNow()
		err = errSilent
	}
	code := statusCode(err)
	u.replaced.Store(code == wire.CodeReplaced)
	m.failAll(&CloseError{Code: wire.CodeOffline})
	if code == wire.CodeRelayAuth && u.OnAuthRejected != nil {
		// The relay ended the live uplink for its entitlement (expired, or refused on renewal): ask for a fresh one
		// before the redial, as a 401 or 403 on the upgrade does.
		u.OnAuthRejected(http.StatusForbidden)
	}
	if code == wire.CodeReplaced {
		return ErrReplaced
	}
	if ctx.Err() != nil {
		ws.Close(websocket.StatusNormalClosure, "")
	}
	return err
}

func (u *Uplink) pingInterval() time.Duration {
	if u.PingInterval > 0 {
		return u.PingInterval
	}
	return PingInterval
}

type mux struct {
	ws  *websocket.Conn
	ctx context.Context
	// heard is called with every message the relay sends.
	heard func()
	// relay is the uplink's relay URL; pingAt is when the unanswered ping left (unix ns, 0 when none).
	relay  string
	onPong func(time.Duration)
	pingAt atomic.Int64

	// authCap is set once the relay offered in-band entitlement renewal (wire.AuthRefreshCap); authSeq numbers the
	// renewals and authWait holds each one's waiter by sequence number (under mu).
	authCap  atomic.Bool
	authSeq  atomic.Uint64
	authWait map[string]chan string

	mu       sync.Mutex
	sessions map[uint32]*muxConn
	dead     bool
}

// pinger pings at once, so the round trip is known right after authentication, then every
// interval.
func (m *mux) pinger(every time.Duration) {
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		m.pingAt.Store(time.Now().UnixNano())
		if err := m.ws.Write(m.ctx, websocket.MessageText, []byte("ping")); err != nil {
			return
		}
		select {
		case <-m.ctx.Done():
			return
		case <-t.C:
		}
	}
}

func (m *mux) protocolError(err error) error {
	m.ws.Close(websocket.StatusCode(wire.CodeRelayProtocol), "")
	return err
}

// readLoop demuxes relay frames. received is what already arrived (the challenge): acks count every
// binary message the relay sent on this socket.
func (m *mux) readLoop(accept chan Conn, received int) error {
	ack := acker{total: uint64(received)}
	for {
		typ, p, err := m.ws.Read(m.ctx)
		if err != nil {
			return err
		}
		m.heard()
		if typ != websocket.MessageBinary {
			text := string(p)
			switch {
			case text == "pong" && m.onPong != nil:
				if at := m.pingAt.Swap(0); at != 0 {
					m.onPong(time.Since(time.Unix(0, at)))
				}
			case text == wire.AuthRefreshCap:
				m.authCap.Store(true)
			case strings.HasPrefix(text, wire.AuthRefreshOK), strings.HasPrefix(text, wire.AuthRefreshNo):
				m.authReply(text)
			}
			continue
		}
		if s, ok := ack.add(len(p)); ok {
			if err := m.ws.Write(m.ctx, websocket.MessageText, []byte(s)); err != nil {
				return err
			}
		}
		f, err := wire.DecodeFrame(p)
		if err != nil {
			return m.protocolError(err)
		}
		switch f.Type {
		case wire.FrameOpen:
			c := &muxConn{m: m, sid: f.SID, in: newInbox()}
			m.mu.Lock()
			_, dup := m.sessions[f.SID]
			full := !dup && len(m.sessions) >= MaxSessions
			if !dup && !full {
				m.sessions[f.SID] = c
			}
			m.mu.Unlock()
			if dup {
				return m.protocolError(fmt.Errorf("OPEN for live sid %d", f.SID))
			}
			if full {
				if err := m.write(wire.CloseFrame(f.SID, wire.CodeCaps)); err != nil {
					return err
				}
				continue
			}
			select {
			case accept <- c:
			default:
				c.Close(wire.CodeCaps)
			}
		case wire.FrameData:
			m.mu.Lock()
			c := m.sessions[f.SID]
			m.mu.Unlock()
			if c != nil && !c.in.push(f.Payload) {
				c.in.drop(&CloseError{Code: wire.CodeTimeout})
				c.Close(wire.CodeTimeout)
			}
		case wire.FrameClose:
			m.mu.Lock()
			c := m.sessions[f.SID]
			delete(m.sessions, f.SID)
			m.mu.Unlock()
			if c != nil {
				c.remoteClosed(f.CloseCode())
			}
		}
	}
}

func (m *mux) failAll(err error) {
	m.mu.Lock()
	m.dead = true
	all := m.sessions
	m.sessions = map[uint32]*muxConn{}
	m.mu.Unlock()
	for _, c := range all {
		c.remoteClosed(CodeOf(err))
	}
}

func (m *mux) write(f wire.Frame) error {
	if err := m.ws.Write(m.ctx, websocket.MessageBinary, f.Encode()); err != nil {
		return &CloseError{Code: wire.CodeOffline}
	}
	return nil
}

type muxConn struct {
	m   *mux
	sid uint32
	in  *inbox

	mu     sync.Mutex
	closed bool
}

func (c *muxConn) remoteClosed(code uint16) {
	c.mu.Lock()
	c.closed = true
	c.mu.Unlock()
	c.in.fail(&CloseError{Code: code})
}

func (c *muxConn) Send(p []byte) error {
	c.mu.Lock()
	closed := c.closed
	c.mu.Unlock()
	if closed {
		return ErrClosed
	}
	return c.m.write(wire.Frame{Type: wire.FrameData, SID: c.sid, Payload: p})
}

func (c *muxConn) Recv(ctx context.Context) ([]byte, error) { return c.in.recv(ctx) }

// Relay is the URL of the relay whose uplink carried this session.
func (c *muxConn) Relay() string { return c.m.relay }

// SID is the relay's session id for this session (relaytest's event log pairs its events with the relay's).
func (c *muxConn) SID() uint32 { return c.sid }

func (c *muxConn) SetQueueLimit(n int) { c.in.setLimit(n) }

func (c *muxConn) Close(code uint16) error {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return nil
	}
	c.closed = true
	c.mu.Unlock()
	c.m.mu.Lock()
	delete(c.m.sessions, c.sid)
	c.m.mu.Unlock()
	c.in.drop(ErrClosed)
	return c.m.write(wire.CloseFrame(c.sid, code))
}

// ErrAuthRefreshUnsupported is RefreshAuth's answer when no socket is up or its relay offered no in-band renewal (a
// relay from before contract v1.21): the caller renews by replacing the socket instead.
var ErrAuthRefreshUnsupported = errors.New("relay: no in-band entitlement renewal on this uplink")

// ErrAuthRefreshRefused is RefreshAuth's answer when the relay itself refused the token: the socket is alive.
var ErrAuthRefreshRefused = errors.New("relay refused the renewed entitlement")

// authRefreshWriteTimeout bounds the write of an in-band renewal.
const authRefreshWriteTimeout = 10 * time.Second

// AuthRefreshOffered reports whether the uplink's current socket may renew its entitlement in band.
func (u *Uplink) AuthRefreshOffered() bool {
	u.mu.Lock()
	m := u.cur
	u.mu.Unlock()
	return m != nil && m.authCap.Load()
}

// RefreshAuth hands the relay a renewed entitlement token on the live socket (contract "Entitlement renewal on the uplink", v1.21):
// nil once the relay took it, so the socket, and every session it carries, outlives the token it dialed with. A relay
// that refuses the token answers why, and the socket keeps running on its current token. Later dials send whatever
// Entitlement returns, as before.
func (u *Uplink) RefreshAuth(ctx context.Context, token string) error {
	token = strings.TrimSpace(token)
	if token == "" || strings.ContainsAny(token, "\r\n:") {
		return errors.New("relay: not an entitlement token")
	}
	u.mu.Lock()
	m := u.cur
	u.mu.Unlock()
	if m == nil || !m.authCap.Load() {
		return ErrAuthRefreshUnsupported
	}
	seq := strconv.FormatUint(m.authSeq.Add(1), 10)
	reply := make(chan string, 1)
	m.mu.Lock()
	m.authWait[seq] = reply
	m.mu.Unlock()
	defer func() {
		m.mu.Lock()
		delete(m.authWait, seq)
		m.mu.Unlock()
	}()
	// The write gets its own bound, tied to the socket and not to the caller: a write that cannot go out in that time
	// finds the socket dead (coder/websocket closes it), while a caller that gives up early must not close it.
	wctx, wcancel := context.WithTimeout(m.ctx, authRefreshWriteTimeout)
	err := m.ws.Write(wctx, websocket.MessageText, []byte(wire.AuthRefreshPrefix+seq+":"+token))
	wcancel()
	if err != nil {
		return fmt.Errorf("relay: entitlement renewal: %w", err)
	}
	select {
	case text := <-reply:
		if strings.HasPrefix(text, wire.AuthRefreshOK) {
			return nil
		}
		_, reason, _ := strings.Cut(strings.TrimPrefix(text, wire.AuthRefreshNo), ":")
		return fmt.Errorf("%w: %s", ErrAuthRefreshRefused, printableReason(reason))
	case <-ctx.Done():
		return ctx.Err()
	case <-m.ctx.Done():
		return ErrAuthRefreshUnsupported
	}
}

// authReply hands an auth-ok or auth-no to the renewal waiting for its sequence number.
func (m *mux) authReply(text string) {
	rest := strings.TrimPrefix(strings.TrimPrefix(text, wire.AuthRefreshOK), wire.AuthRefreshNo)
	seq, _, _ := strings.Cut(rest, ":")
	m.mu.Lock()
	ch := m.authWait[seq]
	m.mu.Unlock()
	if ch != nil {
		select {
		case ch <- text:
		default:
		}
	}
}
