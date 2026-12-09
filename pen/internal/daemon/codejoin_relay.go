package daemon

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Code join through a relay (contract "Code join", v1.17 "Through a relay"; option C in docs/design/pen-lan-off.md).
// A code join needs the other machine's nodeId and Noise key and a path to it. Without a direct path (Windows, a
// strict firewall, direct connections off) the two machines meet on a relay at a rendezvous: a nodeId derived from a
// label both hosts compute from Tailscale (the tailnet's MagicDNS suffix and the joined machine's Tailscale IPv4).
// While its host keeps the rendezvous open (the Add a machine dialog), the joined machine holds an uplink for that
// nodeId on its relays; each client socket there first gets {"t":"code-join-node","node","noisePub"} and then
// carries the ordinary code join session to the real node, so the code, the person's accept and every check after it
// are those of a direct code join. The label is not a secret: whoever takes the rendezvous (or answers on it) can
// only show a code that differs from the other screen, the same exposure as the direct listener's /v1/node.

const (
	// rendezvousDomain separates the rendezvous keys from every other key.
	rendezvousDomain = "goat-pen/1 code-join rendezvous"
	// maxRendezvousLabel bounds a label.
	maxRendezvousLabel = 256
	// defaultRendezvousTTL is how long one join.code.relay keeps the rendezvous open without another.
	defaultRendezvousTTL = 10 * time.Minute
	// rendezvousInfoTimeout bounds the wait for the node's first message on a rendezvous socket.
	rendezvousInfoTimeout = 5 * time.Second
	// rendezvousDialTimeout bounds the joiner's whole search over its relays.
	rendezvousDialTimeout = 15 * time.Second
	// maxRendezvousRelays bounds the relays a rendezvous uses.
	maxRendezvousRelays = 8
	// rendezvousUpWait bounds how long op join.code.relay waits for a new rendezvous's first uplink to come up.
	rendezvousUpWait = 5 * time.Second
	// rendezvousInfoType is the type of the node's first message on a rendezvous socket.
	rendezvousInfoType = "code-join-node"
)

// validRendezvousLabel: 1 to maxRendezvousLabel printable ASCII characters without spaces.
func validRendezvousLabel(s string) bool {
	if len(s) == 0 || len(s) > maxRendezvousLabel {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] <= 0x20 || s[i] >= 0x7f {
			return false
		}
	}
	return true
}

// rendezvousIdentity is the uplink identity for label: its Ed25519 key from SHA-256(domain || 0 || label). Only its
// signing key is used (the relay's uplink challenge); sessions on the rendezvous run under the node's own identity.
func rendezvousIdentity(label string) (*ident.Identity, error) {
	sign := sha256.Sum256([]byte(rendezvousDomain + "\x00" + label))
	noise := sha256.Sum256([]byte(rendezvousDomain + " noise\x00" + label))
	return ident.FromSeeds(sign[:], noise[:])
}

// rendezvousRelays are the relays a rendezvous uses on either side: the node's own (configured, learned) and, when it
// is eligible for recovery, the allowlist's others, each origin once, at most maxRendezvousRelays. Two account-less
// machines of one build so share the allowlist's relays.
func (d *Daemon) rendezvousRelays() []string {
	p := d.relayPlan()
	seen := map[string]bool{}
	var out []string
	for _, u := range append(p.mesh(), p.fallback...) {
		o, err := wire.RelayOrigin(u)
		if err != nil || seen[o] {
			continue
		}
		seen[o] = true
		out = append(out, u)
		if len(out) == maxRendezvousRelays {
			break
		}
	}
	return out
}

// rendezvousRun is one open rendezvous: its uplinks run until stop. open is false once the host closed it or it
// expired: no new code join is admitted on it, and the uplinks end with the last session still on it.
type rendezvousRun struct {
	label  string
	until  time.Time
	stop   context.CancelFunc
	open   bool
	active int
	relays int
	// up: one of its uplinks has been up.
	up bool
}

type rendezvousBook struct {
	mu  sync.Mutex
	run *rendezvousRun
}

// accepting reports whether run still admits code joins.
func (b *rendezvousBook) accepting(run *rendezvousRun) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	return run.open && b.run == run
}

// closeLocked stops run admitting; its uplinks end now, or with its last session. b.mu is held.
func (b *rendezvousBook) closeLocked(run *rendezvousRun) {
	run.open = false
	if b.run == run {
		b.run = nil
	}
	if run.active == 0 {
		run.stop()
	}
}

// RendezvousResult answers op join.code.relay.
type RendezvousResult struct {
	T      string `json:"t"`
	Open   bool   `json:"open"`
	Relays int    `json:"relays,omitempty"`
	// Up: at least one of its uplinks was up when the op answered.
	Up bool `json:"up,omitempty"`
}

// setRendezvous runs op join.code.relay: label opens the rendezvous for it, or keeps it open for another TTL; an empty
// label closes it. A new label replaces the old one; opening one waits up to rendezvousUpWait for its first uplink.
func (d *Daemon) setRendezvous(label string) (RendezvousResult, error) {
	b := &d.rendezvous
	if label == "" {
		b.mu.Lock()
		if b.run != nil {
			b.closeLocked(b.run)
		}
		b.mu.Unlock()
		return RendezvousResult{T: "code-join-relay"}, nil
	}
	if !validRendezvousLabel(label) {
		return RendezvousResult{}, errors.New("join.code.relay: invalid label")
	}
	if d.isAccountDeleting() {
		return RendezvousResult{}, errors.New("account deletion is in progress")
	}
	ctx := d.runContext()
	if ctx == nil || ctx.Err() != nil {
		return RendezvousResult{}, errors.New("join.code.relay while the daemon is not running")
	}
	ttl := d.opt.RendezvousTTL
	if ttl <= 0 {
		ttl = defaultRendezvousTTL
	}
	b.mu.Lock()
	if run := b.run; run != nil && run.label == label {
		run.until = time.Now().Add(ttl)
		res := RendezvousResult{T: "code-join-relay", Open: true, Relays: run.relays, Up: run.up}
		b.mu.Unlock()
		return res, nil
	}
	if b.run != nil {
		b.closeLocked(b.run)
	}
	relays := d.rendezvousRelays()
	if len(relays) == 0 {
		b.mu.Unlock()
		return RendezvousResult{}, errors.New("join.code.relay: this node has no relay to meet on")
	}
	id, err := rendezvousIdentity(label)
	if err != nil {
		b.mu.Unlock()
		return RendezvousResult{}, err
	}
	rctx, stop := context.WithCancel(ctx)
	run := &rendezvousRun{label: label, until: time.Now().Add(ttl), stop: stop, open: true, relays: len(relays)}
	b.run = run
	accept := make(chan relay.Conn, maxCodeJoinPreHello+maxCodeJoinReady)
	lo, hi := d.replacedBackoff()
	upCh := make(chan struct{})
	var upOnce sync.Once
	for _, url := range relays {
		u := relay.NewUplinkInto(url, id, accept)
		u.Logf = func(format string, args ...any) { d.opt.Logf("code join rendezvous "+url+": "+format, args...) }
		u.ReplacedBackoff, u.ReplacedMaxBackoff = lo, hi
		u.OnState = func(up bool) {
			if up {
				b.mu.Lock()
				run.up = true
				b.mu.Unlock()
				upOnce.Do(func() { close(upCh) })
			}
		}
		d.spawn(func() { u.Run(rctx) })
	}
	d.spawn(func() {
		for {
			select {
			case c := <-accept:
				d.spawn(func() { d.handleRendezvousOpen(rctx, run, c) })
			case <-rctx.Done():
				return
			}
		}
	})
	d.spawn(func() { d.expireRendezvous(rctx, run) })
	b.mu.Unlock()
	d.opt.Logf("code join rendezvous open on %d relays", len(relays))
	res := RendezvousResult{T: "code-join-relay", Open: true, Relays: len(relays)}
	t := time.NewTimer(rendezvousUpWait)
	defer t.Stop()
	select {
	case <-upCh:
		res.Up = true
	case <-t.C:
	case <-rctx.Done():
	}
	return res, nil
}

// expireRendezvous closes run once its time is up without another join.code.relay.
func (d *Daemon) expireRendezvous(ctx context.Context, run *rendezvousRun) {
	b := &d.rendezvous
	for {
		b.mu.Lock()
		wait := time.Until(run.until)
		if wait <= 0 || !run.open {
			if run.open {
				b.closeLocked(run)
			}
			b.mu.Unlock()
			return
		}
		b.mu.Unlock()
		t := time.NewTimer(wait)
		select {
		case <-t.C:
		case <-ctx.Done():
			t.Stop()
			return
		}
	}
}

// rendezvousConn is a session that came in on a rendezvous: it admits a code join only (handleOpen) and only while
// its run is open (reserveCodeJoin).
type rendezvousConn struct {
	relay.Conn
	run *rendezvousRun
}

// PeerKey is one source for every rendezvous socket: a relay names no peer address, so the code join's per-source
// pre-hello cap (one) holds them all together, and whoever sits on the public rendezvous never holds more than one of
// the pre-hello places the direct listener's joiners use.
func (rendezvousConn) PeerKey() string { return "rendezvous" }

// rendezvousInfo is the node's first message on a rendezvous socket.
type rendezvousInfo struct {
	T        string `json:"t"`
	Node     string `json:"node"`
	NoisePub string `json:"noisePub"`
}

// handleRendezvousOpen answers one socket on the rendezvous: the node's nodeId and Noise key, then the ordinary
// responder handshake, which admits a code join only.
func (d *Daemon) handleRendezvousOpen(ctx context.Context, run *rendezvousRun, c relay.Conn) {
	b := &d.rendezvous
	b.mu.Lock()
	if !run.open || b.run != run {
		b.mu.Unlock()
		c.Close(wire.CodeNotAdmitted)
		return
	}
	run.active++
	b.mu.Unlock()
	defer func() {
		b.mu.Lock()
		run.active--
		if !run.open && run.active == 0 {
			run.stop()
		}
		b.mu.Unlock()
	}()
	info, _ := json.Marshal(rendezvousInfo{T: rendezvousInfoType, Node: d.nodeID, NoisePub: ident.B64.EncodeToString(d.id.NoisePub)})
	if err := c.Send(info); err != nil {
		c.Close(wire.CodeNormal)
		return
	}
	d.handleOpen(ctx, rendezvousConn{Conn: c, run: run})
}

// codeJoinPathOK reports whether a code join may come in on c: the direct listener, or a rendezvous that is still
// open.
func (d *Daemon) codeJoinPathOK(c relay.Conn) bool {
	if rc, ok := c.(rendezvousConn); ok {
		return d.rendezvous.accepting(rc.run)
	}
	return relayOf(c) == relay.DirectLabel
}

// codeJoinViaRelay finds the node behind label's rendezvous on this node's relays (all at once, within
// rendezvousDialTimeout): the first socket whose first message names a valid node wins, the others close.
func (d *Daemon) codeJoinViaRelay(ctx context.Context, label string) (relay.Conn, string, []byte, error) {
	if !validRendezvousLabel(label) {
		return nil, "", nil, errors.New("invalid rendezvous")
	}
	id, err := rendezvousIdentity(label)
	if err != nil {
		return nil, "", nil, err
	}
	meet := ident.NodeID(id.SignPub)
	relays := d.rendezvousRelays()
	if len(relays) == 0 {
		return nil, "", nil, errors.New("this node has no relay to meet on")
	}
	ctx, cancel := context.WithTimeout(ctx, rendezvousDialTimeout)
	defer cancel()
	type found struct {
		conn  relay.Conn
		node  string
		noise []byte
		err   error
	}
	results := make(chan found, len(relays))
	for _, url := range relays {
		go func() {
			conn, err := relay.Dial(ctx, url, meet)
			if err != nil {
				results <- found{err: err}
				return
			}
			rctx, rcancel := context.WithTimeout(ctx, rendezvousInfoTimeout)
			p, err := conn.Recv(rctx)
			rcancel()
			var info rendezvousInfo
			switch {
			case err != nil:
			case len(p) > 4096 || json.Unmarshal(p, &info) != nil || info.T != rendezvousInfoType || !ident.ValidNodeID(info.Node) || info.Node == meet || info.Node == d.nodeID:
				err = errors.New("the rendezvous answered something that is not a node")
			}
			var noise []byte
			if err == nil {
				noise, err = ident.DecodeKey(info.NoisePub)
				if err == nil && ident.B64.EncodeToString(noise) != info.NoisePub {
					err = errors.New("the rendezvous answered a key that is not canonical")
				}
			}
			if err != nil {
				conn.Close(wire.CodeNormal)
				results <- found{err: err}
				return
			}
			results <- found{conn: conn, node: info.Node, noise: noise}
		}()
	}
	var firstErr error
	for i := range relays {
		f := <-results
		if f.err != nil {
			if firstErr == nil {
				firstErr = f.err
			}
			continue
		}
		// Later winners are closed as they come.
		go func(left int) {
			for ; left > 0; left-- {
				if g := <-results; g.conn != nil {
					g.conn.Close(wire.CodeNormal)
				}
			}
		}(len(relays) - i - 1)
		return f.conn, f.node, f.noise, nil
	}
	return nil, "", nil, fmt.Errorf("no relay reached the other machine's rendezvous (%v)", firstErr)
}
