// Package mobile is Pen 2's phone client, built with gomobile into an iOS xcframework and an Android aar:
// a phone pairs with a node's service from the service invite it scanned, dials that service as a listed client,
// subscribes to its account room's encrypted presence stream, registers push devices / silent badge syncs,
// and optionally buffers encrypted sleep-ingress envelopes with a P-256 keypair.
// Every exported signature uses only types gomobile binds (string, []byte, int, int64, bool, error,
// interfaces using only gomobile types, and pointers to this package's structs), with zero desktop-only or cgo deps.
package mobile

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Identity is the phone's key pair: an Ed25519 signing key and an X25519 Noise key. Keep Secret in the platform's
// keychain; the Noise key is what a node lists for this phone.
type Identity struct{ id *ident.Identity }

// NewIdentity makes a fresh key pair.
func NewIdentity() (*Identity, error) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		return nil, err
	}
	return &Identity{id}, nil
}

// IdentityFromSecret restores a key pair from Secret's 64 bytes.
func IdentityFromSecret(secret []byte) (*Identity, error) {
	if len(secret) != 64 {
		return nil, errors.New("mobile: an identity secret is 64 bytes")
	}
	id, err := ident.FromSeeds(secret[:32], secret[32:])
	if err != nil {
		return nil, err
	}
	return &Identity{id}, nil
}

// Secret is the signing seed followed by the Noise private key, 64 bytes.
func (i *Identity) Secret() []byte {
	return append(append([]byte{}, i.id.SignPriv.Seed()...), i.id.NoisePriv...)
}

// IdentityFromNoiseKey builds a phone identity from a 32-byte X25519 private key alone, for a client that already keeps
// one (GOAT 1's pairingFlow stores just that key). A phone is known to a node only by its Noise key: Pair and Dial
// never use the signing half, so it is derived from the Noise key and the same key always gives the same identity.
func IdentityFromNoiseKey(noisePriv []byte) (*Identity, error) {
	if len(noisePriv) != 32 {
		return nil, errors.New("mobile: a Noise private key is 32 bytes")
	}
	h := sha256.New()
	h.Write([]byte("goat2-pen mobile signing seed v1\x00"))
	h.Write(noisePriv)
	id, err := ident.FromSeeds(h.Sum(nil), noisePriv)
	if err != nil {
		return nil, err
	}
	return &Identity{id}, nil
}

// NoisePub is the phone's Noise public key, base64url without padding: the key a node lists for it.
func (i *Identity) NoisePub() string { return ident.B64.EncodeToString(i.id.NoisePub) }

// SignPub is the phone's Ed25519 signing public key, base64url without padding.
func (i *Identity) SignPub() string { return ident.B64.EncodeToString(i.id.SignPub) }

// AllowedRelays is the relays this build's channel may dial (pen/internal/relays), one URL per line: the compiled list a
// pairing QR check accepts relays from (GOAT 1's decodePairQr compiledRelays).
func AllowedRelays() string { return strings.Join(relays.List(), "\n") }

// Channel is the channel this build was linked for: "" for release, "dev" for GOAT 2 (Dev). The Go linker ignores
// -X for a symbol that does not exist, so a Dev bind checks this after binding instead of trusting its flag.
func Channel() string { return state.Channel }

// Node is the node a phone talks to: its id, its Noise public key (base64url) and its relays.
type Node struct {
	nodeID   string
	noisePub []byte
	relays   []string
}

// NewNode describes a node; relays holds one relay URL per line.
func NewNode(nodeID, noisePub, relays string) (*Node, error) {
	if !ident.ValidNodeID(nodeID) {
		return nil, fmt.Errorf("mobile: bad node id %q", nodeID)
	}
	key, err := ident.DecodeKey(noisePub)
	if err != nil {
		return nil, fmt.Errorf("mobile: bad noise key: %v", err)
	}
	var urls []string
	for _, u := range strings.Split(relays, "\n") {
		if u = strings.TrimSpace(u); u != "" {
			urls = append(urls, u)
		}
	}
	if len(urls) == 0 {
		return nil, errors.New("mobile: a node needs at least one relay")
	}
	return &Node{nodeID: nodeID, noisePub: key, relays: urls}, nil
}

// NodeID is the node's id.
func (n *Node) NodeID() string { return n.nodeID }

// Pair runs a service-pair handshake with node for service, with the service invite's secret (the 32 bytes the
// program put in the QR code), over all the node's relays at once (contract "Service invites"). The returned stream
// is the pairing session; show its Code beside the program's before trusting it.
func Pair(id *Identity, node *Node, service string, inviteSecret []byte, timeoutMs int) (*Stream, error) {
	if len(inviteSecret) != 32 {
		return nil, errors.New("mobile: an invite secret is 32 bytes")
	}
	psk, err := session.ServicePSK(inviteSecret, node.nodeID, node.noisePub, service)
	if err != nil {
		return nil, err
	}
	p := session.Payload{V: 1, Stream: "service-pair", Invite: session.ServiceInviteID(inviteSecret), Name: service}
	s, err := open(id, node, session.KindJoin, psk, p, timeoutMs)
	if err != nil {
		return nil, err
	}
	sas := session.PairSAS(s.sec.HandshakeHash)
	s.code, s.sas = session.PairCode(sas), ident.B64.EncodeToString(sas)
	return s, nil
}

// Dial opens a stream to service on node as a client the node lists (after a pairing). A completed handshake is the
// node's proof: only the holder of node's Noise key answers it.
func Dial(id *Identity, node *Node, service string, timeoutMs int) (*Stream, error) {
	return open(id, node, session.KindSession, nil, session.Payload{V: 1, Stream: "service", Name: service}, timeoutMs)
}

func open(id *Identity, node *Node, kind byte, psk []byte, p session.Payload, timeoutMs int) (*Stream, error) {
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	if pathrace.ControlStream(p) {
		ctx = relay.WithControl(ctx)
	}
	sec, err := pathrace.Open(ctx, node.relays, node.nodeID, func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, kind, node.nodeID, node.noisePub, id.id, psk, p)
	})
	if err != nil {
		return nil, explain(err)
	}
	return newStream(sec), nil
}

// explain words a failed open for a person.
func explain(err error) error {
	switch relay.CodeOf(err) {
	case wire.CodeNotAdmitted:
		return fmt.Errorf("the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed")
	case wire.CodeOffline:
		return fmt.Errorf("the node is offline (4404)")
	}
	return err
}

// Stream is one session's byte stream with the node's program (tcp framing, contract "Streams").
type Stream struct {
	sec       *session.Secure
	code, sas string
	in        *io.PipeWriter // what Send writes; the splice reads it
	out       chan []byte
	cancel    context.CancelFunc

	mu   sync.Mutex
	err  error // how the splice ended (nil: both sides finished)
	done chan struct{}
	// ended closes when the program's output ends: its FIN (fin true), or the session's end. out itself is never
	// closed, so the splice's writer can never send on a closed channel.
	ended   chan struct{}
	endOnce sync.Once
	fin     bool

	wmu      sync.Mutex // chanWriter's
	wstopped bool
}

// chanWriter hands the program's bytes to Recv. It gives up when the stream's context ends (Close, or the end of the
// splice), and once stopped it delivers nothing more: the end is signalled only after stop, so no byte can follow it.
type chanWriter struct {
	ch  chan []byte
	ctx context.Context

	mu      *sync.Mutex // held for each delivery, so stop waits for one in flight
	stopped *bool
}

func (w chanWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if *w.stopped {
		return 0, io.ErrClosedPipe
	}
	select {
	case w.ch <- append([]byte(nil), p...):
		return len(p), nil
	case <-w.ctx.Done():
		return 0, w.ctx.Err()
	}
}

func newStream(sec *session.Secure) *Stream {
	ctx, cancel := context.WithCancel(context.Background())
	r, w := io.Pipe()
	s := &Stream{sec: sec, in: w, out: make(chan []byte, 64), cancel: cancel, done: make(chan struct{}), ended: make(chan struct{})}
	go func() {
		w := chanWriter{ch: s.out, ctx: ctx, mu: &s.wmu, stopped: &s.wstopped}
		err := stream.Splice(ctx, sec, r, w, func() error { s.endOut(true); return nil })
		// Splice does not join its writer on an error (internal/stream): release it, and wait for a delivery in flight,
		// before the end is signalled, so no byte reaches Recv after the error and no writer stays blocked.
		cancel()
		s.wmu.Lock()
		s.wstopped = true
		s.wmu.Unlock()
		s.mu.Lock()
		s.err = err
		s.mu.Unlock()
		r.CloseWithError(io.ErrClosedPipe)
		close(s.done)
		s.endOut(false) // a session that ended without the program's FIN still ends Recv
	}()
	return s
}

// endOut marks the end of the program's output; fin says it ended with the program's FIN.
func (s *Stream) endOut(fin bool) {
	s.endOnce.Do(func() {
		s.mu.Lock()
		s.fin = fin
		s.mu.Unlock()
		close(s.ended)
	})
}

// Code is a pairing's six-digit code ("" for a Dial).
func (s *Stream) Code() string { return s.code }

// SAS is a pairing's full comparison value, base64url ("" for a Dial).
func (s *Stream) SAS() string { return s.sas }

// HandshakeHash is the Noise handshake hash h after message 2 (32 bytes, the same at both ends), for a client that
// derives its own comparison code from it (GOAT 1's pairing.ts); SAS and Code are derived from it.
func (s *Stream) HandshakeHash() []byte { return append([]byte(nil), s.sec.HandshakeHash...) }

// Send writes data to the program.
func (s *Stream) Send(data []byte) error {
	_, err := s.in.Write(data)
	return err
}

// CloseWrite tells the program this side sends no more (it may still answer).
func (s *Stream) CloseWrite() error { return s.in.Close() }

// Recv returns the program's next bytes. At the end of its output it returns an error whose message is "EOF" as soon as
// the program finished cleanly (this side may still send), and the session's error when the session broke.
func (s *Stream) Recv() ([]byte, error) {
	select {
	case b := <-s.out:
		return b, nil
	case <-s.ended:
	}
	select { // bytes queued before the end come first
	case b := <-s.out:
		return b, nil
	default:
	}
	s.mu.Lock()
	fin := s.fin
	s.mu.Unlock()
	if fin {
		return nil, io.EOF
	}
	<-s.done
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.err != nil && !stream.Delivered(s.err) {
		return nil, s.err
	}
	return nil, io.EOF
}

// Close ends the session.
func (s *Stream) Close() error {
	s.cancel()
	s.in.CloseWithError(io.ErrClosedPipe)
	return s.sec.Close(wire.CodeNormal)
}
