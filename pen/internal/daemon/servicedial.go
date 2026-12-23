package daemon

import (
	"bufio"
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/url"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/traffic"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Service dial (contract "Service dial", v1.13): a program on this machine opens a service stream to a member through
// the running node instead of starting a goat2-pen pipe for it. The control connection becomes the stream: after the
// ready answer the node writes the member's bytes raw and half-closes the socket at the member's FIN; the program
// writes length-prefixed frames, a zero-length frame being its FIN. A socket that ends without that frame (the
// program dropped the stream or died) aborts the session, as a pipe whose process is killed does.

// serviceDialCap bounds the service streams open at once. They hold no shared control slot (controlConnCap): a
// service stream gives its slot back once its op is known, so streams never starve watches, status or stop. A dial
// past the cap is answered {"t":"busy"} and the program uses a pipe (variable for tests).
var serviceDialCap = 512

// maxEarly bounds the bytes a program may send before the ready answer that the node keeps while it dials.
const maxEarly = 64 << 10

// maxDialFrame bounds one frame from the program: a larger header is a broken program and aborts the stream.
const maxDialFrame = 1 << 20

// ServiceDialFeature is the status feature naming op service.dial.
const ServiceDialFeature = "service.dial/1"

// ServiceDialDirectFeature is the status feature naming op service.dial.direct (v1.20).
const ServiceDialDirectFeature = "service.dial.direct/1"

// noDirectPathCode is the code of a service.dial.direct that had nothing to dial: the member publishes no direct
// address this node may dial.
const noDirectPathCode = "no_direct_path"

// ServiceDialPrimaryFeature is the status feature naming op service.dial.primary.
const ServiceDialPrimaryFeature = "service.dial.primary/1"

// noBetterPathCode is the code of a service.dial.primary that had nothing better to dial: the caller's session already
// runs on this node's primary relay (or it named none), or this node has no configured relay.
const noBetterPathCode = "no_better_path"

// Version is the running build's version, set by main; the status op answers it.
var Version = "dev"

// release gives the connection's shared control slot back before the connection ends (a service stream).
func (b boundedConn) release() { b.closed() }

// With direct (op service.dial.direct, v1.20) the session races only the member's direct candidates, never a relay: a
// host asks this to learn whether a link it holds through a relay can move to a direct path, so a member without a
// direct address costs nothing (answered at once, nothing dialed) and a ready answer is always a direct path.
//
// With primary (op service.dial.primary) the session runs only on this node's primary relay, its first configured one:
// a host whose link runs on another relay (req.Relay, as that link's path line named it) asks this to move the link
// back once the primary carries sessions again, since a link that fell onto a slow fallback relay during a blip of the
// primary would otherwise stay there for hours. Nothing is dialed when the link already runs on the primary (answered
// no_better_path at once), so the host's periodic probe is free while the link is where it should be.
func (d *Daemon) controlServiceDial(ctx context.Context, c net.Conn, r *bufio.Reader, req Request, reply func(any), fail func(error), direct, primary bool) {
	if !ValidServiceName(req.Name) {
		fail(errors.New("a service name is 1 to 32 of a-z 0-9 -, starts with a letter, and is not pen"))
		return
	}
	if !ident.ValidNodeID(req.NodeID) {
		fail(errors.New("bad nodeId"))
		return
	}
	if _, ok := decodeKey32(req.NoisePub); !ok {
		fail(errors.New("the noisePub must be 32 bytes, base64url without padding"))
		return
	}
	bc, ok := c.(boundedConn)
	if !ok {
		fail(errors.New("service.dial runs on the control socket only"))
		return
	}
	// A direct-only dial to a member with nothing to dial is answered before it takes a stream place, so a node whose
	// places are full still says no_direct_path (not busy) and the host stops asking for that member.
	if direct {
		if m, err := exactMember(d.view(), req.NodeID, req.NoisePub); err == nil && len(directURLs(m)) == 0 {
			reply(map[string]string{"t": "failed", "code": noDirectPathCode, "error": fmt.Sprintf("node %s publishes no direct address", m.NodeID)})
			return
		}
	}
	var primaryRelay string
	if primary {
		if configured := d.relayPlan().configured; len(configured) > 0 {
			primaryRelay = configured[0]
		}
		if primaryRelay == "" || req.Relay == "" || sameRelay(primaryRelay, req.Relay) {
			reply(map[string]string{"t": "failed", "code": noBetterPathCode, "error": "the session already runs on this node's primary relay"})
			return
		}
	}
	select {
	case d.dialSlots <- struct{}{}:
	default:
		reply(map[string]string{"t": "busy", "error": "too many service streams"})
		return
	}
	defer func() { <-d.dialSlots }()
	bc.release()
	raw := bc.Conn
	// Exactly the member the program named, by nodeId and Noise key text (cli.ResolveExact): no name or prefix lookup.
	m, err := exactMember(d.view(), req.NodeID, req.NoisePub)
	if err != nil {
		reply(map[string]string{"t": "refused", "error": err.Error()})
		return
	}
	pre, _ := r.Peek(r.Buffered())
	pre = append([]byte(nil), pre...)
	dctx, cancel := context.WithCancel(ctx)
	defer cancel()
	// A reader runs while the dial does: the program sends nothing before the ready answer, so an end of the socket
	// there means it hung up and the dial is cancelled. It keeps reading (up to maxEarly bytes, kept for the frame
	// reader) so a hangup is seen even after early bytes, and stops once the dial ended and its current read returned.
	// It ends at the latest when the socket is closed, which every way out of this function does.
	hung := make(chan struct{})
	first := &handoff{ready: make(chan struct{})}
	var dialing atomic.Bool
	dialing.Store(true)
	go func() {
		defer close(first.ready)
		buf := make([]byte, 4096)
		for {
			n, err := raw.Read(buf)
			first.b = append(first.b, buf[:n]...)
			if err != nil && !dialing.Load() && errors.Is(err, os.ErrDeadlineExceeded) {
				// The dial ended and interrupted this read (below): the socket is still the program's.
				return
			}
			if err != nil || len(first.b) > maxEarly {
				// A hangup, or more early bytes than the node keeps: nobody can take the stream.
				first.err = err
				if first.err == nil {
					first.err = errDialAbort
				}
				close(hung)
				cancel()
				return
			}
			if !dialing.Load() {
				return
			}
		}
	}()
	tok := d.entitlementToken()
	if tok == "" {
		tok = LoadEntitlementToken(d.st)
	}
	var sec *session.Secure
	var used, winner string
	switch {
	case direct:
		sec, used, winner, err = openServicePathFallback(dctx, nil, nil, d.id, m, req.Name)
	case primary:
		sec, used, winner, err = openServiceRelaysOnly(relay.WithEntitlement(dctx, tok), []string{primaryRelay}, d.id, m, req.Name)
	default:
		plan := d.relayPlan()
		seen := d.sightings(m)
		off := d.startOfflineDial(m, req.Name, tok, plan)
		rctx := pathrace.WithOfflineDial(relay.WithEntitlement(dctx, tok), off)
		sec, used, winner, err = openServicePathFallback(rctx, plan.mesh(), plan.fallback, d.id, m, req.Name)
		if dctx.Err() == nil {
			d.noteDialOffline(m, off, err, seen)
		}
		off.End()
	}
	// The dial is over: stop the reader now (a read still waiting is interrupted), so the bytes it kept go to the frame
	// reader at once and it does not wait for one more byte.
	dialing.Store(false)
	_ = raw.SetReadDeadline(time.Unix(1, 0))
	<-first.ready
	if raw.SetReadDeadline(time.Time{}) != nil && err == nil {
		sec.Close(wire.CodeNormal)
		return
	}
	if err == nil {
		select {
		case <-hung:
			// The program left while the dial ran: nobody takes the stream.
			sec.Close(wire.CodeNormal)
			return
		default:
		}
	}
	if err != nil {
		select {
		case <-hung:
			return
		default:
		}
		reply(map[string]string{"t": "failed", "error": dialErr(err, m, req.Name).Error()})
		return
	}
	sctx, scancel := context.WithCancel(ctx)
	defer scancel()
	// abort ends the stream from outside: the session, and the socket under a write that may be blocked on a program
	// that stopped reading (Splice cannot interrupt that write itself, even once both FINs are in). A revoke runs it
	// through live.abort, a stopping daemon through ctx, the frame reader when the program drops the stream.
	abort := sync.OnceFunc(func() {
		scancel()
		sec.Close(wire.CodeOffline)
		raw.Close()
	})
	stopAbort := context.AfterFunc(ctx, abort)
	defer stopAbort()
	l := &live{remote: m.NoisePub, sec: sec, dial: true, abort: abort}
	k, ok := d.register(l)
	if !ok {
		sec.Close(wire.CodeNotAdmitted)
		reply(map[string]string{"t": "refused", "error": fmt.Sprintf("node %s is no longer a member", m.NodeID)})
		return
	}
	defer d.unregister(k)
	if !d.selfMember() {
		sec.Close(wire.CodeNotAdmitted)
		reply(map[string]string{"t": "refused", "error": "this node left the mesh or was revoked"})
		return
	}
	reply(map[string]string{"t": "ready", "nodeId": m.NodeID, "noisePub": m.NoisePub, "path": PathLine(used, winner)})
	// Renewals no longer push to a member that is current, so an open stream has to show that it is back.
	d.markSeen(l.sec.RemoteStatic, true, used)
	d.noteMemberRelay(used)
	if raw.SetWriteDeadline(time.Time{}) != nil {
		sec.Close(wire.CodeNormal)
		return
	}
	path := used
	if !slices.Contains(d.trafficPaths(), path) {
		path = ""
	}
	link := traffic.Meter(sec, func(in, out uint64) { _ = d.traffic.Add(m.NodeID, path, in, out) })
	fr := &frameReader{src: io.MultiReader(&prefixReader{b: pre}, first, raw), raw: raw, abort: abort}
	closeWrite := func() error {
		if cw, ok := raw.(interface{ CloseWrite() error }); ok {
			return cw.CloseWrite()
		}
		return errors.ErrUnsupported
	}
	// On error Splice has closed the session; closing the socket ends the copies still blocked on it. On success
	// both sides sent FIN and the socket is done too.
	_ = stream.Splice(sctx, link, fr, raw, closeWrite)
	raw.Close()
}

// sameRelay reports whether a and b name the same relay origin (scheme, host and port; a trailing slash or path does
// not tell two relays apart). Unparsable URLs are the same only when equal as text.
func sameRelay(a, b string) bool {
	oa, errA := wire.RelayOrigin(a)
	ob, errB := wire.RelayOrigin(b)
	if errA != nil || errB != nil {
		return a == b
	}
	return oa == ob
}

// exactMember is the member with exactly nodeID and exactly the Noise key text noise.
func exactMember(v *mesh.View, nodeID, noise string) (mesh.Member, error) {
	m, ok := v.MemberByNodeID(nodeID)
	if !ok {
		return mesh.Member{}, fmt.Errorf("node %s is not a member", nodeID)
	}
	if m.NoisePub != noise {
		return mesh.Member{}, fmt.Errorf("node %s has a different Noise key in this machine's view than noisePub", nodeID)
	}
	return m, nil
}

// PathLine names the path a session won, without LF (contract "Exact dial and the ready line"): `pen-path v1 direct
// <class>` with the winning address's class (DirectClass), or `pen-path v1 relay <url>` with the relay's scheme, host,
// port and path only (relayLabel). A relay without such a label is left out, so the line stays one line of words. The
// exact pipe writes it after its ready line; op service.dial answers it as "path".
func PathLine(used, winner string) string {
	if used == relay.DirectLabel {
		return "pen-path v1 direct " + DirectClass(winner)
	}
	if label := relayLabel(used); label != "" {
		return "pen-path v1 relay " + label
	}
	return "pen-path v1 relay"
}

// relayLabel is a relay URL as a path line may carry it: never userinfo, a query or a fragment (a relay list may hold
// a token there, and the host shows the label). "" when the URL does not parse or has no host, or when the label is
// longer than 512 bytes or holds a space or a control character.
func relayLabel(raw string) string {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme == "" || u.Host == "" {
		return ""
	}
	label := (&url.URL{Scheme: u.Scheme, Host: u.Host, Path: u.Path}).String()
	if len(label) > 512 || strings.ContainsFunc(label, func(r rune) bool { return r <= ' ' || r == 0x7f }) {
		return ""
	}
	return label
}

// selfMember reports whether this node is still a member of its own view.
func (d *Daemon) selfMember() bool {
	_, ok := d.view().MemberByNoise(d.id.NoisePub)
	return ok
}

// dialErr explains a failed service dial as the exact pipe does (cli openServiceErr, first attempt).
func dialErr(err error, m mesh.Member, service string) error {
	switch relay.CodeOf(err) {
	case wire.CodeNotAdmitted:
		return fmt.Errorf("%s has Pen older than 1.2, or does not count this machine as a member (4401)", m.Name)
	case wire.CodeCaps:
		return fmt.Errorf("%s is busy (relay or direct session limit reached) (4429)", m.Name)
	case wire.CodeOffline:
		return fmt.Errorf("%s is offline", m.Name)
	case wire.CodeCrypto:
		return fmt.Errorf("handshake with %s failed (4400)", m.Name)
	case wire.CodeTimeout:
		return fmt.Errorf("%s timed out", m.Name)
	}
	return fmt.Errorf("%s @%s: %w", m.Name, service, err)
}

// handoff yields what the reader that ran during the dial got: its bytes, then its error (io.EOF when the socket
// ended), or io.EOF so MultiReader moves on to the socket when it stopped without one. It has stopped before the
// stream starts; b and err are written before ready closes.
type handoff struct {
	ready chan struct{}
	b     []byte
	err   error
}

func (h *handoff) Read(p []byte) (int, error) {
	<-h.ready
	if len(h.b) > 0 {
		n := copy(p, h.b)
		h.b = h.b[n:]
		return n, nil
	}
	if h.err != nil && !errors.Is(h.err, io.EOF) {
		return 0, h.err
	}
	return 0, io.EOF
}

// prefixReader yields b, then io.EOF.
type prefixReader struct{ b []byte }

func (p *prefixReader) Read(b []byte) (int, error) {
	if len(p.b) == 0 {
		return 0, io.EOF
	}
	n := copy(b, p.b)
	p.b = p.b[n:]
	return n, nil
}

// frameReader decodes the program's frames: a 4-byte big-endian length, then that many stream bytes. A zero length
// is the program's FIN (io.EOF to Splice); the socket must then stay open and quiet until the stream ends, and its
// end or any byte aborts the stream. A socket that ends anywhere else (mid-frame or between frames) aborts it too.
type frameReader struct {
	src   io.Reader
	raw   net.Conn
	abort func()
	left  int
	fin   bool
	hdr   [4]byte
}

var errDialAbort = errors.New("the program dropped the service stream")

func (f *frameReader) Read(p []byte) (int, error) {
	if f.fin {
		return 0, io.EOF
	}
	for f.left == 0 {
		if _, err := io.ReadFull(f.src, f.hdr[:]); err != nil {
			f.abort()
			return 0, errDialAbort
		}
		n := binary.BigEndian.Uint32(f.hdr[:])
		if n == 0 {
			f.fin = true
			go f.watchAfterFin()
			return 0, io.EOF
		}
		if n > maxDialFrame {
			f.abort()
			return 0, errDialAbort
		}
		f.left = int(n)
	}
	if len(p) > f.left {
		p = p[:f.left]
	}
	n, err := f.src.Read(p)
	f.left -= n
	if n > 0 {
		return n, nil
	}
	if err == nil {
		return 0, nil
	}
	f.abort()
	return 0, errDialAbort
}

// watchAfterFin aborts the stream when the socket ends or carries a byte after the program's FIN: the program
// dropped the stream while the member was still sending. The read ends with the socket when the stream ends.
func (f *frameReader) watchAfterFin() {
	var b [1]byte
	_, _ = f.src.Read(b[:])
	f.abort()
}
