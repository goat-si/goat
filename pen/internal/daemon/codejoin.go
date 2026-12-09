package daemon

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"sort"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/magicdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// maxCodeJoinReady caps concurrent UI-visible (hello-completed) code join requests.
	maxCodeJoinReady = 4
	// maxCodeJoinPreHello caps concurrent pre-hello handshakes globally in a pool separate from ready slots so
	// silent unauthenticated callers cannot starve UI-visible join requests.
	maxCodeJoinPreHello = 4
	// maxCodeJoinPreHelloPerSource caps concurrent pre-hello handshakes from one source IP / IPv6 /64.
	maxCodeJoinPreHelloPerSource = 1
	// defaultCodeJoinHelloTimeout bounds how long a code joiner may stay silent before sending its initial "hello".
	defaultCodeJoinHelloTimeout = 5 * time.Second
)

var codeJoinCGNAT = netip.MustParsePrefix("100.64.0.0/10")

type codeJoinRequest struct {
	ID          string `json:"id"`
	Name        string `json:"name"`
	Code        string `json:"code"`
	Fingerprint string `json:"fingerprint"`
	ExpiresAt   int64  `json:"expiresAt"`
	Confirmed   bool   `json:"confirmed"`
	noise, sign string
	source      string
	seq         uint64
	conn        relay.Conn
	accepted    bool
	ready       bool
	answer      chan bool
}
type codeJoinBook struct {
	mu       sync.Mutex
	nextSeq  uint64
	pending  map[string]*codeJoinRequest
	watchers map[chan []byte]struct{}
}

func peerKeyOf(c relay.Conn) string {
	if p, ok := c.(interface{ PeerKey() string }); ok {
		return p.PeerKey()
	}
	return ""
}

// validateCodeJoinAddress restricts outbound code-join targets fail-closed to private LAN (RFC 1918, ULA fc00::/7)
// and Tailscale CGNAT (100.64.0.0/10) literal ip:port endpoints. Loopback, unspecified, link-local / cloud metadata,
// multicast, IPv4-mapped IPv6, zoned IPv6, port 0, hostnames, and public routed IPs are rejected. The one name it takes
// is a MagicDNS name (`<node>.<tailnet>.ts.net:<port>`, returned lowercase), which codeJoinDirect resolves only at the
// tailnet's resolver and dials pinned to a tailnet address (package magicdns).
// allowLoopback is strictly for package-internal unit tests.
func validateCodeJoinAddress(raw string, allowLoopback bool) (string, error) {
	ap, err := netip.ParseAddrPort(raw)
	if err != nil {
		if name, port, nerr := magicdns.SplitHostPort(raw); nerr == nil {
			return magicdns.JoinHostPort(name, port), nil
		}
	}
	if err != nil || ap.Port() == 0 {
		return "", errors.New("address must be an IP address and port, or a MagicDNS name and port")
	}
	addr := ap.Addr()
	if addr.Zone() != "" || addr.Is4In6() {
		return "", errors.New("address must be on a private LAN or Tailscale network")
	}
	if addr.IsLoopback() {
		if allowLoopback {
			return ap.String(), nil
		}
		return "", errors.New("address must be on a private LAN or Tailscale network")
	}
	if addr.IsUnspecified() || addr.IsLinkLocalUnicast() || addr.IsLinkLocalMulticast() || addr.IsMulticast() || addr.IsInterfaceLocalMulticast() {
		return "", errors.New("address must be on a private LAN or Tailscale network")
	}
	if !addr.IsPrivate() && !codeJoinCGNAT.Contains(addr) {
		return "", errors.New("address must be on a private LAN or Tailscale network")
	}
	return ap.String(), nil
}

func (b *codeJoinBook) line() []byte {
	requests := make([]codeJoinRequest, 0, len(b.pending))
	for _, r := range b.pending {
		if r.ready {
			requests = append(requests, *r)
		}
	}
	sort.Slice(requests, func(i, j int) bool {
		if requests[i].ExpiresAt == requests[j].ExpiresAt {
			return requests[i].ID < requests[j].ID
		}
		return requests[i].ExpiresAt < requests[j].ExpiresAt
	})
	p, _ := json.Marshal(map[string]any{"t": "code-joins", "requests": requests})
	return append(p, '\n')
}
func (b *codeJoinBook) publish() {
	p := b.line()
	for ch := range b.watchers {
		select {
		case ch <- p:
		default:
			close(ch)
			delete(b.watchers, ch)
		}
	}
}
func (d *Daemon) reserveCodeJoin(remote []byte, name string, c relay.Conn) (*codeJoinRequest, error) {
	if !d.codeJoinPathOK(c) || !ident.ValidName(name) || d.isAccountDeleting() || d.joiningOut.Load() != 0 {
		return nil, errNotAdmitted
	}
	v := d.view()
	if _, ok := v.MemberByNoise(remote); ok {
		return nil, errNotAdmitted
	}
	key := ident.B64.EncodeToString(remote)
	for _, m := range v.Revoked {
		if m.NoisePub == key {
			return nil, errNotAdmitted
		}
	}
	raw := make([]byte, 12)
	if _, err := rand.Read(raw); err != nil {
		return nil, err
	}
	source := peerKeyOf(c)
	var victims []*codeJoinRequest
	b := &d.codeJoins
	b.mu.Lock()
	readyCount := 0
	preHelloCount := 0
	sameSourceCount := 0
	var oldestSameSource *codeJoinRequest
	var oldestPreHello *codeJoinRequest
	for _, r := range b.pending {
		if r.noise == key {
			b.mu.Unlock()
			return nil, errNotAdmitted
		}
		if r.ready {
			readyCount++
			continue
		}
		preHelloCount++
		if oldestPreHello == nil || r.seq < oldestPreHello.seq {
			oldestPreHello = r
		}
		if source != "" && r.source == source {
			sameSourceCount++
			if oldestSameSource == nil || r.seq < oldestSameSource.seq {
				oldestSameSource = r
			}
		}
	}
	if readyCount >= maxCodeJoinReady {
		b.mu.Unlock()
		return nil, &relay.CloseError{Code: wire.CodeCaps}
	}
	if source != "" && sameSourceCount >= maxCodeJoinPreHelloPerSource && oldestSameSource != nil {
		delete(b.pending, oldestSameSource.ID)
		victims = append(victims, oldestSameSource)
		preHelloCount--
		if oldestPreHello == oldestSameSource {
			oldestPreHello = nil
			for _, r := range b.pending {
				if !r.ready && (oldestPreHello == nil || r.seq < oldestPreHello.seq) {
					oldestPreHello = r
				}
			}
		}
	}
	if preHelloCount >= maxCodeJoinPreHello && oldestPreHello != nil {
		delete(b.pending, oldestPreHello.ID)
		victims = append(victims, oldestPreHello)
	}
	b.nextSeq++
	r := &codeJoinRequest{
		ID:          ident.B64.EncodeToString(raw),
		Name:        name,
		noise:       key,
		source:      source,
		seq:         b.nextSeq,
		conn:        c,
		Fingerprint: ident.Fingerprint(remote),
		answer:      make(chan bool, 1),
	}
	if b.pending == nil {
		b.pending = make(map[string]*codeJoinRequest)
	}
	b.pending[r.ID] = r
	b.mu.Unlock()
	for _, victim := range victims {
		if victim.conn != nil {
			victim.conn.Close(wire.CodeCaps)
		}
	}
	return r, nil
}
func (d *Daemon) removeCodeJoin(r *codeJoinRequest) {
	b := &d.codeJoins
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.pending[r.ID] != r {
		return
	}
	delete(b.pending, r.ID)
	if r.ready {
		b.publish()
	}
}
func (d *Daemon) answerCodeJoin(id string, accept bool) any {
	b := &d.codeJoins
	b.mu.Lock()
	defer b.mu.Unlock()
	state := "absent"
	if r := b.pending[id]; r != nil && r.ready && !r.accepted {
		if accept {
			state = "accepted"
			r.accepted = true
		} else {
			state = "declined"
			r.accepted = true
		}
		r.answer <- accept
	}
	return map[string]any{"t": "code-join", "id": id, "state": state}
}
func (d *Daemon) watchCodeJoins(ctx context.Context, c net.Conn, fail func(error)) {
	b := &d.codeJoins
	ch := make(chan []byte, 16)
	b.mu.Lock()
	if len(b.watchers) >= 8 {
		b.mu.Unlock()
		fail(errors.New("too many code join watchers"))
		return
	}
	if b.watchers == nil {
		b.watchers = make(map[chan []byte]struct{})
	}
	b.watchers[ch] = struct{}{}
	first := b.line()
	b.mu.Unlock()
	defer func() { b.mu.Lock(); delete(b.watchers, ch); b.mu.Unlock() }()
	if _, err := c.Write(first); err != nil {
		return
	}
	gone := clientGone(c)
	for {
		select {
		case p, ok := <-ch:
			if !ok {
				return
			}
			if _, err := c.Write(p); err != nil {
				return
			}
		case <-gone:
			return
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		}
	}
}

type codeMessage struct {
	msg *mesh.Msg
	err error
}

func codeRead(ctx context.Context, lines *mesh.Lines) (<-chan codeMessage, <-chan struct{}) {
	ch := make(chan codeMessage, 1)
	done := make(chan struct{})
	go func() {
		defer close(done)
		for {
			m, e := lines.Read(ctx)
			select {
			case ch <- codeMessage{m, e}:
			case <-ctx.Done():
				return
			}
			if e != nil || m.T == "go" {
				return
			}
		}
	}()
	return ch, done
}
func (d *Daemon) serveCodeJoin(ctx context.Context, sec *session.Secure, r *codeJoinRequest) {
	parent := ctx
	ttl := d.opt.CodeJoinTTL
	if ttl <= 0 {
		ttl = 10 * time.Minute
	}
	ctx, cancel := context.WithTimeout(ctx, ttl)
	defer cancel()
	defer sec.Close(wire.CodeNormal)
	expiresAt := d.now().Add(ttl).UnixMilli()
	lines := &mesh.Lines{L: sec}
	readCtx, stopRead := context.WithCancel(ctx)
	defer stopRead()
	incoming, readDone := codeRead(readCtx, lines)
	helloTimeout := d.opt.CodeJoinHelloTimeout
	if helloTimeout <= 0 {
		helloTimeout = defaultCodeJoinHelloTimeout
	}
	var helloTimer *time.Timer
	var helloCh <-chan time.Time
	if helloTimeout < ttl {
		helloTimer = time.NewTimer(helloTimeout)
		defer helloTimer.Stop()
		helloCh = helloTimer.C
	}
	var first codeMessage
	select {
	case first = <-incoming:
	case <-ctx.Done():
		lines.Write(mesh.Msg{T: "refused", Reason: "expired"})
		sec.Close(wire.CodeNotAdmitted)
		return
	case <-helloCh:
		sec.Close(wire.CodeTimeout)
		return
	}
	if helloTimer != nil {
		helloTimer.Stop()
	}
	if first.err != nil {
		return
	}
	sign, err := ident.DecodeKey(first.msg.SignPub)
	if first.msg.T != "hello" || err != nil || ident.B64.EncodeToString(sign) != first.msg.SignPub {
		sec.Close(wire.CodeCrypto)
		return
	}
	b := &d.codeJoins
	b.mu.Lock()
	if b.pending[r.ID] != r {
		b.mu.Unlock()
		sec.Close(wire.CodeCaps)
		return
	}
	readyCount := 0
	for _, other := range b.pending {
		if other.ready {
			readyCount++
		}
	}
	if readyCount >= maxCodeJoinReady {
		delete(b.pending, r.ID)
		b.mu.Unlock()
		sec.Close(wire.CodeCaps)
		return
	}
	r.sign = first.msg.SignPub
	r.Code = session.PairCode(session.PairSAS(sec.HandshakeHash))
	r.ExpiresAt = expiresAt
	r.ready = true
	b.publish()
	b.mu.Unlock()
	ticker := time.NewTicker(30 * time.Second)
	defer ticker.Stop()
	accepted, confirmed := false, false
	for !accepted || !confirmed {
		select {
		case answer := <-r.answer:
			if !answer {
				lines.Write(mesh.Msg{T: "refused", Reason: "declined"})
				sec.Close(wire.CodeNotAdmitted)
				return
			}
			accepted = true
		case in := <-incoming:
			if in.err != nil {
				return
			}
			if in.msg.T == "wait" {
				continue
			}
			if in.msg.T != "confirm" || confirmed {
				sec.Close(wire.CodeCrypto)
				return
			}
			confirmed = true
			b.mu.Lock()
			r.Confirmed = true
			b.publish()
			b.mu.Unlock()
		case <-ticker.C:
			if lines.Write(mesh.Msg{T: "wait"}) != nil {
				return
			}
		case <-ctx.Done():
			lines.Write(mesh.Msg{T: "refused", Reason: "expired"})
			sec.Close(wire.CodeNotAdmitted)
			return
		}
	}
	if ctx.Err() != nil {
		lines.Write(mesh.Msg{T: "refused", Reason: "expired"})
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	if d.isAccountDeleting() {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	stopRead()
	<-readDone
	select {
	case in := <-incoming:
		if in.err != nil && !errors.Is(in.err, context.Canceled) || in.err == nil && in.msg.T != "wait" {
			sec.Close(wire.CodeCrypto)
			return
		}
	default:
	}
	book := d.inviteBook()
	inv, err := book.CreateBound(mesh.Subject{SignPub: r.sign, NoisePub: r.noise, Name: r.Name}, "", d.now().Add(time.Minute), d.now)
	if err != nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	defer func() {
		if _, err := book.Cancel(inv.ID, "", d.now); err != nil {
			d.opt.Logf("code join invite cancel: %v", err)
		}
		if _, err := book.Ack(inv.ID, "", d.now); err != nil {
			d.opt.Logf("code join invite ack: %v", err)
		}
	}()
	if err = lines.Write(mesh.Msg{T: "go"}); err != nil {
		return
	}
	sec.Payload.Invite = inv.ID
	d.serveJoin(parent, sec)
}
func (d *Daemon) controlJoinCode(ctx context.Context, c net.Conn, r *bufio.Reader, req Request, reply func(any), fail func(error)) {
	if d.isAccountDeleting() {
		fail(errors.New("account deletion is in progress"))
		return
	}
	if len(d.view().Members) > 1 {
		fail(errors.New("this node is already in a mesh with other members"))
		return
	}
	if d.view().Account != nil {
		// Code join is the path without an account; an account-bound node joins by signing in (and only such a node
		// takes account joins, which an outgoing code join could not hold off).
		fail(errors.New("this node's mesh is bound to an account; sign in on the other machine instead"))
		return
	}
	clear, err := d.beginOutgoingJoin(ctx)
	if err != nil {
		if err.Error() == "another join is running on this node" {
			err = errors.New("another code join or invite join is running on this node")
		}
		fail(err)
		return
	}
	// Cleared before any final line goes out (a client may start the next request the moment it reads it).
	defer clear()
	fail = func(f func(error)) func(error) {
		return func(err error) {
			clear()
			f(err)
		}
	}(fail)
	v := d.view()
	if len(v.Members) > 1 {
		clear()
		fail(errors.New("this node is already in a mesh with other members"))
		return
	}
	startMesh := v.MeshID
	// stillAlone: the mesh this join replaces is still this node's one-member mesh (an admission that was already
	// under way when the join started may have finished since).
	stillAlone := func() bool {
		now := d.view()
		return now.MeshID == startMesh && len(now.Members) <= 1 && now.Account == nil
	}
	name := req.Name
	if name == "" {
		name = v.Members[d.selfKey()].Name
	}
	if !ident.ValidName(name) {
		fail(errors.New("invalid name"))
		return
	}
	target, err := validateCodeJoinAddress(req.Address, d.allowLoopbackCodeJoin)
	if err != nil {
		fail(err)
		return
	}
	if req.Rendezvous != "" && !validRendezvousLabel(req.Rendezvous) {
		fail(errors.New("invalid rendezvous"))
		return
	}
	conn, nodeID, noise, path, err := d.codeJoinOpen(ctx, target, req.Rendezvous)
	if err != nil {
		fail(err)
		return
	}
	defer conn.Close(wire.CodeNormal)
	sec, err := session.Initiate(ctx, conn, session.KindSession, nodeID, noise, d.id, nil, session.Payload{V: 1, Stream: "join-code", Name: name})
	if err != nil {
		fail(err)
		return
	}
	defer sec.Close(wire.CodeNormal)
	lines := &mesh.Lines{L: sec}
	if err = lines.Write(mesh.Msg{T: "hello", SignPub: ident.B64.EncodeToString(d.id.SignPub)}); err != nil {
		fail(err)
		return
	}
	reply(map[string]string{"t": "code", "code": session.PairCode(session.PairSAS(sec.HandshakeHash)), "node": nodeID, "path": path})
	d.codeJoinWait(ctx, c, r, sec, lines, name, stillAlone, clear, reply, fail)
}

// codeJoinOpen opens the code join's link: the direct listener at target, else, when rendezvous names the other
// machine's rendezvous, through a relay (codeJoinViaRelay). path is "direct" or "relay".
func (d *Daemon) codeJoinOpen(ctx context.Context, target, rendezvous string) (relay.Conn, string, []byte, string, error) {
	conn, nodeID, noise, err := d.codeJoinDirect(ctx, target)
	if err == nil {
		return conn, nodeID, noise, "direct", nil
	}
	// A MagicDNS answer outside the tailnet is a rebinding attempt or a broken tailnet: the join ends there.
	if rendezvous == "" || ctx.Err() != nil || errors.Is(err, magicdns.ErrNotTailnet) {
		return nil, "", nil, "", err
	}
	d.opt.Logf("code join: %s did not answer directly (%v); trying its rendezvous on the relays", target, err)
	conn, nodeID, noise, rerr := d.codeJoinViaRelay(ctx, rendezvous)
	if rerr != nil {
		return nil, "", nil, "", fmt.Errorf("the other machine did not answer directly (%v) or through a relay (%v)", err, rerr)
	}
	return conn, nodeID, noise, "relay", nil
}

// codeJoinDirect reads /v1/node at target's direct listener (within 5 s) and opens a client socket there. A MagicDNS
// target is resolved once, at the tailnet's resolver, and both the read and the socket dial its checked tailnet
// addresses (magicdns.Dialer.Pinned), so nothing resolves the name again or through the system resolver.
func (d *Daemon) codeJoinDirect(ctx context.Context, target string) (relay.Conn, string, []byte, error) {
	dialCtx := d.codeJoinDial
	var wsDial func(ctx context.Context, network, addr string) (net.Conn, error)
	if name, port, nerr := magicdns.SplitHostPort(target); nerr == nil {
		md := d.magicDNS
		if md == nil {
			md = &magicdns.Dialer{}
		}
		addrs, err := md.Resolve(ctx, name, magicdns.Any)
		if err != nil {
			return nil, "", nil, fmt.Errorf("MagicDNS lookup of %s: %w", name, err)
		}
		dialCtx = md.Pinned(name, port, addrs)
		wsDial = dialCtx
	} else if dialCtx == nil {
		baseDialer := &net.Dialer{Timeout: 5 * time.Second}
		dialCtx = func(dctx context.Context, network, address string) (net.Conn, error) {
			checked, err := validateCodeJoinAddress(address, d.allowLoopbackCodeJoin)
			if err != nil {
				return nil, err
			}
			return baseDialer.DialContext(dctx, network, checked)
		}
	}
	transport := &http.Transport{Proxy: nil, DialContext: dialCtx}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport, Timeout: 5 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return errors.New("redirect refused") }}
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodGet, "http://"+target+"/v1/node", nil)
	if err != nil {
		return nil, "", nil, err
	}
	resp, err := client.Do(httpReq)
	if err != nil {
		return nil, "", nil, err
	}
	defer resp.Body.Close()
	var node struct {
		Node     string `json:"node"`
		NoisePub string `json:"noisePub"`
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 4097))
	if err != nil || len(raw) > 4096 || resp.StatusCode != http.StatusOK || json.Unmarshal(raw, &node) != nil || !ident.ValidNodeID(node.Node) {
		return nil, "", nil, errors.New("invalid node discovery response")
	}
	noise, err := ident.DecodeKey(node.NoisePub)
	if err != nil || ident.B64.EncodeToString(noise) != node.NoisePub {
		return nil, "", nil, errors.New("invalid node discovery key")
	}
	var conn relay.Conn
	if wsDial != nil {
		conn, err = relay.DialDirectVia(ctx, "ws://"+target, node.Node, wsDial)
	} else {
		conn, err = relay.DialDirect(ctx, "ws://"+target, node.Node)
	}
	if err != nil {
		return nil, "", nil, err
	}
	return conn, node.Node, noise, nil
}

// codeJoinWait is the joiner's side once the code went out: the person's confirm or cancel on the control
// connection, the other machine's wait, refused or go, and after go the join itself.
func (d *Daemon) codeJoinWait(ctx context.Context, c net.Conn, r *bufio.Reader, sec *session.Secure, lines *mesh.Lines, name string, stillAlone func() bool, clear func(), reply func(any), fail func(error)) {
	var err error
	readCtx, cancel := context.WithCancel(ctx)
	defer cancel()
	// Unblock the control-socket reader goroutine if controlJoinCode exits before the client writes or closes.
	defer c.SetReadDeadline(time.Now())
	incoming, _ := codeRead(readCtx, lines)
	answer := make(chan string, 1)
	go func() {
		p, e := r.ReadBytes('\n')
		if e != nil {
			answer <- "cancel"
			return
		}
		var a struct {
			Op string `json:"op"`
		}
		if json.Unmarshal(p, &a) != nil {
			answer <- "invalid"
			return
		}
		answer <- a.Op
	}()
	ticker := time.NewTicker(30 * time.Second)
	defer ticker.Stop()
	confirmed := false
	for {
		select {
		case op := <-answer:
			answer = nil
			if op != "confirm" {
				fail(fmt.Errorf("cancelled: %s", op))
				return
			}
			if err = lines.Write(mesh.Msg{T: "confirm"}); err != nil {
				fail(err)
				return
			}
			confirmed = true
			// Keep observing the control connection after confirmation: a hangup cancels the join.
			answer = make(chan string, 1)
			go func(ch chan<- string) {
				_, _ = r.ReadByte()
				ch <- "cancel"
			}(answer)
		case in := <-incoming:
			if in.err != nil {
				fail(in.err)
				return
			}
			switch in.msg.T {
			case "wait":
			case "refused":
				fail(fmt.Errorf("%s: request refused", in.msg.Reason))
				return
			case "go":
				if !confirmed {
					fail(errors.New("unexpected go"))
					return
				}
				// Since beginOutgoingJoin nothing commits into this node's mesh or replaces it; checked again before the
				// card goes out all the same (the card is what lets the other machine sign the admit).
				if !stillAlone() {
					fail(errors.New("this node's mesh gained members while it was joining; nothing was joined"))
					return
				}
				meshID, recs, e := mesh.Join(ctx, sec, d.id, name)
				if e != nil {
					fail(e)
					return
				}
				store, e := mesh.CheckJoined(d.st, d.id, meshID, recs)
				if e == nil && !stillAlone() {
					e = errors.New("this node's mesh gained members while it was joining; it keeps its own mesh")
				}
				if e == nil {
					d.admitMu.Lock()
					e = d.replaceMesh(store, nil, name)
					d.admitMu.Unlock()
				}
				if e != nil {
					fail(e)
					return
				}
				clear()
				reply(d.ls())
				return
			default:
				fail(errors.New("unexpected code join message"))
				return
			}
		case <-ticker.C:
			if err = lines.Write(mesh.Msg{T: "wait"}); err != nil {
				fail(err)
				return
			}
		case <-ctx.Done():
			fail(ctx.Err())
			return
		}
	}
}
