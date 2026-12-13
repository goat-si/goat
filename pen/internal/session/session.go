// Package session runs the Pen Noise handshakes (IK and IKpsk2) and the record layer over a relay link.
package session

import (
	"bytes"
	"context"
	"crypto/hkdf"
	"crypto/mlkem"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"sync"
	"time"

	"github.com/flynn/noise"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Session kinds (first byte of a session's first message).
const (
	KindSession byte = 0x01
	KindJoin    byte = 0x03
	// KindAccount admits any initiator key for an account join (contract "Account join").
	KindAccount byte = 0x04
)

const (
	// MaxPlaintext is the largest plaintext in one record.
	MaxPlaintext = 65519
	// RekeyInterval is the per-direction message count between REKEY()s.
	RekeyInterval = 1 << 20
	// HandshakeTimeout bounds a handshake from first message to key confirmation.
	HandshakeTimeout = 10 * time.Second
	maxFirstMessage  = 4096
	maxPayload       = 2048
)

var suite = noise.NewCipherSuite(x25519DH{}, noise.CipherChaChaPoly, noise.HashBLAKE2s)

// Prologue is "goat2-pen/1" || nodeId || kind ("goat2-dev-pen/1" in a Dev build, state.Proto).
func Prologue(nodeID string, kind byte) []byte {
	return append([]byte(state.Proto()+"/1"+nodeID), kind)
}

// Payload is a handshake message 1 payload.
type Payload struct {
	V      int    `json:"v"`
	Stream string `json:"stream"`
	Port   int    `json:"port,omitempty"`
	Invite string `json:"invite,omitempty"`
	Name   string `json:"name,omitempty"`
	// Refusal 1 asks the responder to explain a refusal it can explain (Refusal) in message 2 (contract v1.8). A
	// responder older than v1.8 ignores the member and refuses as before.
	Refusal int `json:"refusal,omitempty"`
	// Assertion carries an optional login service assertion proving the initiator's Noise static key belongs to
	// the same cloud account this host is bound to (zero-QR browser workspace admission).
	Assertion *login.Assertion `json:"assertion,omitempty"`
	// TempWebGrant carries an optional mobile-signed ephemeral temporary web session grant
	// (mutually exclusive with Assertion).
	TempWebGrant *login.TempWebGrantV1 `json:"tempWebGrant,omitempty"`
	// PQ "mlkem768" offers the hybrid key exchange (contract v1.14, pq.go). Initiate sets it from the policy; a
	// responder older than v1.14 ignores the member.
	PQ string `json:"pq,omitempty"`
	// Rekey, when 65536, asks for a REKEY() every 2^16 records in each direction. Omitted, the session
	// keeps RekeyInterval (2^20). Any other value closes 4400.
	Rekey int `json:"rekey,omitempty"`
}

// EncodePayload renders a payload as one JSON line.
func EncodePayload(p any) ([]byte, error) {
	b, err := json.Marshal(p)
	if err != nil {
		return nil, err
	}
	b = append(b, '\n')
	if len(b) > maxPayload {
		return nil, fmt.Errorf("session: handshake payload over %d bytes", maxPayload)
	}
	return b, nil
}

func decodeLine(b []byte, v any) error {
	if len(b) == 0 || len(b) > maxPayload || b[len(b)-1] != '\n' || bytes.IndexByte(b[:len(b)-1], '\n') >= 0 {
		return errors.New("session: payload is not one JSON line")
	}
	if err := json.Unmarshal(b[:len(b)-1], v); err != nil {
		return fmt.Errorf("session: payload: %w", err)
	}
	return nil
}

var msg2Payload = []byte("{\"v\":1}\n")

// RefusedUnlisted is the reason a node gives when its goat2 registration has applied a list that does not name the
// initiator's key: the program no longer lists this phone, a definite answer (contract "Service clients").
const RefusedUnlisted = "unlisted"

// RefusedUnregistered is the reason a node gives when it holds no goat2 registration right now (GOAT on it quit,
// crashed, is updating or restarting): passing, unlike RefusedUnlisted, so the phone keeps retrying (contract v1.15).
const RefusedUnregistered = "unregistered"

// Refusal is an admission refusal the responder explains to an initiator that asked (Payload.Refusal 1) on a kind
// 0x01 session: message 2 carries {"v":1,"refused":<Reason>} and the link closes 4401. Every other initiator gets the
// plain 4401 before message 2.
type Refusal struct{ Reason string }

func (e *Refusal) Error() string { return "session: not admitted (" + e.Reason + ")" }

// RefusedError is the node's explained refusal, read from a message 2 that verified: only the holder of the node's
// Noise key can write it. It carries 4401 (relay.CodeOf), so every caller that knows only the code reads it as before.
type RefusedError struct{ Reason string }

func (e *RefusedError) Error() string {
	return "session: the node refused this key (4401): " + e.Reason
}
func (e *RefusedError) Unwrap() error { return &relay.CloseError{Code: wire.CodeNotAdmitted} }

// refusalLine is message 2's payload for an explained refusal.
type refusalLine struct {
	V       int    `json:"v"`
	Refused string `json:"refused"`
}

// asksRefusal reports a message 1 payload that asks for an explained refusal.
func asksRefusal(payload any) bool {
	p, ok := payload.(Payload)
	return ok && p.Refusal == 1
}

// explainedRefusal reads an explained refusal from message 2's payload: exactly {"v":1,"refused":<non-empty text>}.
func explainedRefusal(p2 []byte) (string, bool) {
	var line refusalLine
	if decodeLine(p2, &line) != nil || line.V != 1 || line.Refused == "" {
		return "", false
	}
	if again, err := EncodePayload(line); err != nil || !bytes.Equal(again, p2) {
		return "", false
	}
	return line.Refused, true
}

// ErrBadMessage2 marks an initiator handshake whose message 2 did not verify. This side closed
// the link 4400 and the error still carries that code (relay.CodeOf), but the bytes came through
// a relay, which can forge them: a race across relays keeps going on it (contract "Several relays").
var ErrBadMessage2 = errors.New("session: message 2 did not verify")

// InviteID is base64url(SHA-256("goat2-pen/1 invite" || secret)[0..12]).
func InviteID(secret []byte) string {
	sum := sha256.Sum256(append([]byte(state.Proto()+"/1 invite"), secret...))
	return ident.B64.EncodeToString(sum[:12])
}

// PairSAS is SHA-256("goat-pair/1 sas" || h), the value a pairing's six-digit code is read from (contract
// "Service invites").
func PairSAS(h []byte) []byte {
	sum := sha256.Sum256(append([]byte("goat-pair/1 sas"), h...))
	return sum[:]
}

// ServiceInviteID is a service invite's id I: base64url(SHA-256("goat2-pen/1 service invite" || S)[0..12]), from the
// invite's secret S (contract "Service invites"; the program and the phone derive it, the node only receives it).
func ServiceInviteID(secret []byte) string {
	sum := sha256.Sum256(append([]byte(state.Proto()+"/1 service invite"), secret...))
	return ident.B64.EncodeToString(sum[:12])
}

// ServicePSK is a service invite's psk P: HKDF-SHA256(S, salt empty, info "goat2-pen/1 service psk" || nodeId ||
// noisePub || name, 32).
func ServicePSK(secret []byte, nodeID string, noisePub []byte, name string) ([]byte, error) {
	info := append(append([]byte(state.Proto()+"/1 service psk"+nodeID), noisePub...), name...)
	return hkdf.Key(sha256.New, secret, nil, string(info), 32)
}

// PairCode is the six-digit code a pairing shows on both ends: the first 8 bytes of sas, big-endian, modulo 1,000,000.
func PairCode(sas []byte) string {
	return fmt.Sprintf("%06d", binary.BigEndian.Uint64(sas[:8])%1_000_000)
}

// JoinPSK is HKDF-SHA256(secret, salt empty, info "goat2-pen/1 join psk" || nodeId || noisePub, 32).
func JoinPSK(secret []byte, nodeID string, noisePub []byte) ([]byte, error) {
	info := append([]byte(state.Proto()+"/1 join psk"+nodeID), noisePub...)
	return hkdf.Key(sha256.New, secret, nil, string(info), 32)
}

func config(kind byte, nodeID string, initiator bool, local *ident.Identity, peer []byte, rng io.Reader) noise.Config {
	c := noise.Config{
		CipherSuite:   suite,
		Random:        rng,
		Pattern:       noise.HandshakeIK,
		Initiator:     initiator,
		Prologue:      Prologue(nodeID, kind),
		StaticKeypair: local.NoiseKey(),
		PeerStatic:    peer,
	}
	if kind == KindJoin {
		c.PresharedKeyPlacement = 2
	}
	return c
}

// Secure is an established session: Noise transport records over a relay link.
type Secure struct {
	conn relay.Conn

	sendMu sync.Mutex
	send   *noise.CipherState
	recv   *noise.CipherState

	// RemoteStatic is the peer's Noise static key; Payload is message 1's payload (responder side).
	RemoteStatic []byte
	Kind         byte
	Payload      Payload
	// HandshakeHash is the Noise handshake hash h after message 2, the same at both ends.
	HandshakeHash []byte
	// Hybrid reports a session whose records run on the hybrid X25519 + ML-KEM-768 keys (pq.go).
	Hybrid bool
	// rekeyInterval is 65536 when the handshake negotiated it and 2^20 otherwise. Zero means 2^20.
	rekeyInterval uint64
	usage         usageCounters
}

// Send encrypts one record (at most MaxPlaintext bytes).
func (s *Secure) Send(p []byte) error {
	if len(p) > MaxPlaintext {
		return errors.New("session: record over 65519 bytes")
	}
	s.sendMu.Lock()
	ct, err := s.send.Encrypt(nil, nil, p)
	if err == nil && s.send.Nonce()%s.rekeyEvery() == 0 {
		s.send.Rekey()
	}
	if err != nil {
		s.sendMu.Unlock()
		return err
	}
	err = s.conn.Send(ct)
	s.sendMu.Unlock()
	if err == nil {
		s.notePlaintext(true, len(p))
	}
	return err
}

// Recv returns the next record's plaintext. A record that fails to decrypt closes the session 4400.
func (s *Secure) Recv(ctx context.Context) ([]byte, error) {
	ct, err := s.conn.Recv(ctx)
	if err != nil {
		return nil, err
	}
	pt, err := s.recv.Decrypt(nil, nil, ct)
	if err != nil {
		s.conn.Close(wire.CodeCrypto)
		return nil, &relay.CloseError{Code: wire.CodeCrypto}
	}
	if s.recv.Nonce()%s.rekeyEvery() == 0 {
		s.recv.Rekey()
	}
	s.notePlaintext(false, len(pt))
	return pt, nil
}

// Close closes the underlying link with code.
func (s *Secure) Close(code uint16) error { return s.conn.Close(code) }

// Initiate runs the initiator side to the responder nodeID with static remoteNoisePub.
// psk is required for KindJoin and ignored otherwise.
func Initiate(ctx context.Context, conn relay.Conn, kind byte, nodeID string, remoteNoisePub []byte, local *ident.Identity, psk []byte, payload any) (*Secure, error) {
	return initiate(ctx, conn, kind, nodeID, remoteNoisePub, local, psk, payload, defaultOpts())
}

func initiate(ctx context.Context, conn relay.Conn, kind byte, nodeID string, remoteNoisePub []byte, local *ident.Identity, psk []byte, payload any, o hsOpts) (*Secure, error) {
	p, err := initiateHandshake(ctx, conn, kind, nodeID, remoteNoisePub, local, psk, payload, o)
	if err != nil {
		return nil, err
	}
	return p.Confirm()
}

// Pending is an initiator handshake whose message 2 verified and whose key confirmation is unsent:
// the responder has not opened the stream yet. A hybrid handshake also holds its KEM ciphertext and hybrid ciphers,
// which only Confirm sends and installs, so an aborted path writes nothing after message 1.
type Pending struct {
	s          *Secure
	ct         []byte
	send, recv *noise.CipherState
}

// InitiateHandshake sends message 1 and verifies message 2, as Initiate does, but leaves the key
// confirmation to Confirm, so a caller racing several links can abort the others unconfirmed.
func InitiateHandshake(ctx context.Context, conn relay.Conn, kind byte, nodeID string, remoteNoisePub []byte, local *ident.Identity, psk []byte, payload any) (*Pending, error) {
	return initiateHandshake(ctx, conn, kind, nodeID, remoteNoisePub, local, psk, payload, defaultOpts())
}

// Confirm sends the key confirmation (an empty record) and returns the open session. A hybrid session first sends
// the KEM ciphertext as classical record 0, then the confirmation as hybrid record 0.
func (p *Pending) Confirm() (*Secure, error) {
	if p.ct != nil {
		if err := p.s.Send(p.ct); err != nil {
			return nil, err
		}
		p.s.send, p.s.recv, p.s.Hybrid = p.send, p.recv, true
		p.ct, p.send, p.recv = nil, nil, nil
	}
	if err := p.s.Send(nil); err != nil {
		return nil, err
	}
	raiseQueue(p.s.conn)
	return p.s, nil
}

// Abort closes the link with code without confirming; the responder never opens the stream.
func (p *Pending) Abort(code uint16) { p.s.conn.Close(code) }

// withOffer adds the hybrid offer to payload unless the policy is off. A payload the offer would push over the
// 2048-byte cap an older responder enforces goes without it under prefer, and is refused under require.
func withOffer(payload any, mode PQMode, offerRekey bool) (line []byte, offered bool, err error) {
	p, ok := payload.(Payload)
	if !ok {
		if mode == PQRequire {
			return nil, false, fmt.Errorf("%w (no session.Payload to offer it in)", ErrPQRequired)
		}
		line, err = EncodePayload(payload)
		return line, false, err
	}
	p.PQ = ""
	p.Rekey = 0
	wantPQ := mode != PQOff
	if wantPQ {
		p.PQ = pqKEM
	}
	// Advertise 65536 when it fits in the 2048-byte cap an older responder enforces. If it does not,
	// the session keeps the 2^20 default rather than failing the handshake.
	if offerRekey {
		p.Rekey = NegotiatedRekeyInterval
		if line, err = EncodePayload(p); err == nil {
			return line, wantPQ, nil
		}
		p.Rekey = 0
	}
	if line, err = EncodePayload(p); err == nil {
		return line, wantPQ, nil
	}
	if wantPQ && mode == PQRequire {
		return nil, false, fmt.Errorf("%w: %w", ErrPQRequired, err)
	}
	if wantPQ {
		p.PQ = ""
		line, err = EncodePayload(p)
		return line, false, err
	}
	return nil, false, err
}

func initiateHandshake(ctx context.Context, conn relay.Conn, kind byte, nodeID string, remoteNoisePub []byte, local *ident.Identity, psk []byte, payload any, o hsOpts) (*Pending, error) {
	ctx, cancel := context.WithTimeout(ctx, HandshakeTimeout)
	defer cancel()
	line, offered, err := withOffer(payload, o.pq, o.offerRekey)
	if err != nil {
		if errors.Is(err, ErrPQRequired) {
			conn.Close(wire.CodeCrypto)
		}
		return nil, err
	}
	if !ident.ValidX25519Public(remoteNoisePub) {
		conn.Close(wire.CodeCrypto)
		return nil, fmt.Errorf("%w: %w", ErrBadMessage2, &relay.CloseError{Code: wire.CodeCrypto})
	}
	hs, err := noise.NewHandshakeState(config(kind, nodeID, true, local, remoteNoisePub, o.rng))
	if err != nil {
		return nil, err
	}
	if kind == KindJoin {
		if err := hs.SetPresharedKey(psk); err != nil {
			return nil, err
		}
	}
	m1, _, _, err := hs.WriteMessage([]byte{kind}, line)
	if err != nil {
		return nil, err
	}
	if err := conn.Send(m1); err != nil {
		return nil, err
	}
	m2, err := conn.Recv(ctx)
	if err != nil {
		if ctx.Err() != nil {
			conn.Close(wire.CodeTimeout)
			return nil, &relay.CloseError{Code: wire.CodeTimeout}
		}
		return nil, err
	}
	p2, cs1, cs2, err := hs.ReadMessage(nil, m2)
	if err == nil && cs1 != nil && asksRefusal(payload) {
		if reason, ok := explainedRefusal(p2); ok {
			// The node's own answer: it closes the link 4401 after it; this side sends nothing more.
			return nil, &RefusedError{Reason: reason}
		}
	}
	bad := func() (*Pending, error) {
		conn.Close(wire.CodeCrypto)
		return nil, fmt.Errorf("%w: %w", ErrBadMessage2, &relay.CloseError{Code: wire.CodeCrypto})
	}
	if err != nil || cs1 == nil {
		return bad()
	}
	h := append([]byte(nil), hs.ChannelBinding()...)
	pending := &Pending{s: &Secure{conn: conn, send: cs1, recv: cs2, RemoteStatic: remoteNoisePub, Kind: kind, HandshakeHash: h}}
	interval, reject := rekeyOf(p2)
	if reject {
		return bad()
	}
	offeredInterval, _ := rekeyOf(line)
	if offeredInterval != NegotiatedRekeyInterval && interval == NegotiatedRekeyInterval {
		return bad()
	}
	pending.s.rekeyInterval = interval
	if bytes.Equal(p2, msg2Payload) {
		if offered && o.pq == PQRequire {
			// Authenticated by the node's X25519 key only: whoever can forge that may have stripped the upgrade.
			conn.Close(wire.CodeCrypto)
			return nil, fmt.Errorf("%w: %w: %w", ErrPQRequired, ErrBadMessage2, &relay.CloseError{Code: wire.CodeCrypto})
		}
		return pending, nil
	}
	ek, ok := pqAccept(p2)
	if !ok {
		// A classical answer may still echo the rekey offer. Anything else is a bad message 2.
		if offered && o.pq == PQRequire {
			conn.Close(wire.CodeCrypto)
			return nil, fmt.Errorf("%w: %w: %w", ErrPQRequired, ErrBadMessage2, &relay.CloseError{Code: wire.CodeCrypto})
		}
		again, aerr := EncodePayload(pqAcceptLine{V: 1, Rekey: int(NegotiatedRekeyInterval)})
		if aerr != nil || interval != NegotiatedRekeyInterval || !bytes.Equal(again, p2) {
			return bad()
		}
		return pending, nil
	}
	if !offered {
		return bad()
	}
	ss, ct, err := o.kem.encapsulate(ek)
	if err != nil || len(ct) != mlkem.CiphertextSize768 {
		clear(ss)
		return bad()
	}
	pending.send, pending.recv, err = hybridCiphers(ss, cs1, cs2, h, ct)
	if err != nil {
		return bad()
	}
	pending.ct = ct
	return pending, nil
}

// AdmitFunc decides on a session after message 1. It returns the psk for KindJoin. A *relay.CloseError
// selects the close code (default 4401); the session closes unanswered.
type AdmitFunc func(kind byte, remoteStatic []byte, p Payload) (psk []byte, err error)

// Respond runs the responder side for this node (nodeID) and returns once the initiator confirmed.
func Respond(ctx context.Context, conn relay.Conn, local *ident.Identity, nodeID string, admit AdmitFunc) (*Secure, error) {
	return respond(ctx, conn, local, nodeID, admit, defaultOpts())
}

func respond(ctx context.Context, conn relay.Conn, local *ident.Identity, nodeID string, admit AdmitFunc, o hsOpts) (*Secure, error) {
	ctx, cancel := context.WithTimeout(ctx, HandshakeTimeout)
	defer cancel()
	fail := func(code uint16) (*Secure, error) {
		conn.Close(code)
		return nil, &relay.CloseError{Code: code}
	}
	timeoutOr := func(err error) (*Secure, error) {
		if ctx.Err() != nil {
			return fail(wire.CodeTimeout)
		}
		return nil, err
	}
	m1, err := conn.Recv(ctx)
	if err != nil {
		return timeoutOr(err)
	}
	if len(m1) < 1 || len(m1) > maxFirstMessage || (m1[0] != KindSession && m1[0] != KindJoin && m1[0] != KindAccount) {
		return fail(wire.CodeCrypto)
	}
	if len(m1) >= 33 && !ident.ValidX25519Public(m1[1:33]) {
		return fail(wire.CodeCrypto)
	}
	kind := m1[0]
	hs, err := noise.NewHandshakeState(config(kind, nodeID, false, local, nil, o.rng))
	if err != nil {
		return nil, err
	}
	line, _, _, err := hs.ReadMessage(nil, m1[1:])
	if err != nil {
		return fail(wire.CodeCrypto)
	}
	var p Payload
	if err := decodeLine(line, &p); err != nil || p.V != 1 {
		return fail(wire.CodeCrypto)
	}
	interval, badRekey := rekeyOf(line)
	if badRekey {
		return fail(wire.CodeCrypto)
	}
	offered := p.PQ == pqKEM && o.pq != PQOff
	if o.pq == PQRequire && !offered {
		// Phase 2: a classical initiator is refused before admission, with 4400 (never 4401, which a phone may read
		// as this key is no longer listed). The error is PQ_REQUIRED.
		conn.Close(wire.CodeCrypto)
		return nil, fmt.Errorf("%w: %w", ErrPQRequired, &relay.CloseError{Code: wire.CodeCrypto})
	}
	remote := append([]byte(nil), hs.PeerStatic()...)
	psk, err := admit(kind, remote, p)
	if err != nil {
		var why *Refusal
		if kind == KindSession && p.Refusal == 1 && errors.As(err, &why) {
			// Explained (contract v1.8): message 2 with the reason, then the plain refusal's close.
			if line, lerr := EncodePayload(refusalLine{V: 1, Refused: why.Reason}); lerr == nil {
				if m2, _, _, werr := hs.WriteMessage(nil, line); werr == nil {
					conn.Send(m2)
				}
			}
		}
		code := relay.CodeOf(err)
		if code == 0 {
			code = wire.CodeNotAdmitted
		}
		return fail(code)
	}
	if kind == KindJoin {
		if err := hs.SetPresharedKey(psk); err != nil {
			return fail(wire.CodeNotAdmitted)
		}
	}
	answer := msg2Payload
	var dk *mlkem.DecapsulationKey768
	rekeyEcho := 0
	if interval == NegotiatedRekeyInterval {
		rekeyEcho = int(NegotiatedRekeyInterval)
	}
	if offered {
		if dk, err = o.kem.generate(); err != nil {
			return fail(wire.CodeCrypto)
		}
		if answer, err = EncodePayload(pqAcceptLine{V: 1, PQ: ident.B64.EncodeToString(dk.EncapsulationKey().Bytes()), Rekey: rekeyEcho}); err != nil {
			return fail(wire.CodeCrypto)
		}
	} else if rekeyEcho != 0 {
		if answer, err = EncodePayload(pqAcceptLine{V: 1, Rekey: rekeyEcho}); err != nil {
			return fail(wire.CodeCrypto)
		}
	}
	m2, cs1, cs2, err := hs.WriteMessage(nil, answer)
	if err != nil || cs1 == nil {
		return fail(wire.CodeCrypto)
	}
	if err := conn.Send(m2); err != nil {
		return nil, err
	}
	s := &Secure{conn: conn, send: cs2, recv: cs1, RemoteStatic: remote, Kind: kind, Payload: p,
		HandshakeHash: append([]byte(nil), hs.ChannelBinding()...), rekeyInterval: interval}
	confirm, err := s.Recv(ctx)
	if err != nil {
		if relay.CodeOf(err) == wire.CodeCrypto {
			return nil, err
		}
		return timeoutOr(err)
	}
	if offered {
		// Classical record 0 is the KEM ciphertext; the confirmation follows as hybrid record 0.
		if len(confirm) != mlkem.CiphertextSize768 {
			return fail(wire.CodeCrypto)
		}
		ss, derr := dk.Decapsulate(confirm)
		if derr != nil {
			return fail(wire.CodeCrypto)
		}
		i2r, r2i, herr := hybridCiphers(ss, cs1, cs2, s.HandshakeHash, confirm)
		if herr != nil {
			return fail(wire.CodeCrypto)
		}
		s.send, s.recv, s.Hybrid = r2i, i2r, true
		if confirm, err = s.Recv(ctx); err != nil {
			if relay.CodeOf(err) == wire.CodeCrypto {
				return nil, err
			}
			return timeoutOr(err)
		}
	}
	if len(confirm) != 0 {
		return fail(wire.CodeCrypto)
	}
	// Kind 0x04 accepts any key, so its peer keeps the small receive queue.
	if kind != KindAccount {
		raiseQueue(conn)
	}
	return s, nil
}

// raiseQueue lifts the link's receive cap once the peer is authenticated.
func raiseQueue(conn relay.Conn) {
	if l, ok := conn.(relay.QueueLimiter); ok {
		l.SetQueueLimit(relay.MaxQueued)
	}
}
