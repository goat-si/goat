package session

import (
	"bytes"
	"context"
	"crypto/mlkem"
	"errors"
	"strings"
	"testing"

	"github.com/flynn/noise"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// R4 PQ (contract v1.14): the hybrid X25519 + ML-KEM-768 exchange. Both v1.14 sides upgrade on their own; a side older
// than v1.14 keeps the classical handshake; whoever tampers with the negotiation in transit breaks the handshake (4400
// at both ends); and a node that requires the hybrid exchange refuses a classical answer, which is what an attacker
// able to forge an X25519 static key would give.

// tamper is a link that rewrites the n-th message (0-based) its side sends.
type tamper struct {
	relay.Conn
	n    int
	sent int
	edit func([]byte) []byte
}

func (c *tamper) Send(p []byte) error {
	if c.sent == c.n {
		p = c.edit(append([]byte(nil), p...))
	}
	c.sent++
	return c.Conn.Send(p)
}

func flip(at int) func([]byte) []byte {
	return func(p []byte) []byte {
		if at < 0 {
			at += len(p)
		}
		p[at] ^= 0x01
		return p
	}
}

type pqSides struct {
	init, resp         PQMode
	initConn, respConn func(relay.Conn) relay.Conn
	initKEM            *kemSource
}

// pqRun runs one handshake between fresh identities with each side's policy.
func pqRun(t *testing.T, kind byte, psk []byte, payload Payload, s pqSides) (is, rs *Secure, ierr, rerr error, admitted int) {
	t.Helper()
	ctx := context.Background()
	a, b := relay.Pipe()
	if s.initConn != nil {
		a = s.initConn(a)
	}
	if s.respConn != nil {
		b = s.respConn(b)
	}
	resp, init := mustID(t), mustID(t)
	rc := make(chan result, 1)
	admit := func(byte, []byte, Payload) ([]byte, error) { admitted++; return psk, nil }
	go func() {
		s, err := respond(ctx, b, resp, resp.NodeID(), admit, hsOpts{pq: s.resp, kem: systemKEM})
		rc <- result{s, err}
	}()
	kem := systemKEM
	if s.initKEM != nil {
		kem = *s.initKEM
	}
	is, ierr = initiate(ctx, a, kind, resp.NodeID(), resp.NoisePub, init, psk, payload, hsOpts{pq: s.init, kem: kem})
	r := <-rc
	return is, r.s, ierr, r.err, admitted
}

func mustBoth4400(t *testing.T, ierr, rerr error) {
	t.Helper()
	if relay.CodeOf(ierr) != wire.CodeCrypto || relay.CodeOf(rerr) != wire.CodeCrypto {
		t.Fatalf("initiator %v, responder %v: want 4400 at both ends", ierr, rerr)
	}
}

// legacyPayload is message 1's payload as a node older than v1.14 reads it: no "pq" member.
type legacyPayload struct {
	V       int    `json:"v"`
	Stream  string `json:"stream"`
	Port    int    `json:"port,omitempty"`
	Invite  string `json:"invite,omitempty"`
	Name    string `json:"name,omitempty"`
	Refusal int    `json:"refusal,omitempty"`
}

// scriptedRespond is a responder holding local's Noise key that answers message 2 with answer: with msg2Payload it is
// a node older than v1.14 (or an attacker who can forge that node's X25519 key and strips the upgrade).
func scriptedRespond(ctx context.Context, conn relay.Conn, local *ident.Identity, psk, answer []byte) (*Secure, legacyPayload, error) {
	var p legacyPayload
	fail := func() (*Secure, legacyPayload, error) {
		conn.Close(wire.CodeCrypto)
		return nil, p, &relay.CloseError{Code: wire.CodeCrypto}
	}
	m1, err := conn.Recv(ctx)
	if err != nil {
		return nil, p, err
	}
	kind := m1[0]
	hs, err := noise.NewHandshakeState(config(kind, local.NodeID(), false, local, nil, nil))
	if err != nil {
		return nil, p, err
	}
	line, _, _, err := hs.ReadMessage(nil, m1[1:])
	if err != nil || decodeLine(line, &p) != nil || p.V != 1 {
		return fail()
	}
	if kind == KindJoin {
		if err := hs.SetPresharedKey(psk); err != nil {
			return fail()
		}
	}
	m2, cs1, cs2, err := hs.WriteMessage(nil, answer)
	if err != nil {
		return fail()
	}
	if err := conn.Send(m2); err != nil {
		return nil, p, err
	}
	s := &Secure{conn: conn, send: cs2, recv: cs1, Kind: kind, HandshakeHash: hs.ChannelBinding()}
	confirm, err := s.Recv(ctx)
	if err != nil {
		return nil, p, err
	}
	if len(confirm) != 0 {
		return fail()
	}
	return s, p, nil
}

// againstScripted runs a v1.14 initiator with mode against scriptedRespond(answer) on the node's own key.
func againstScripted(t *testing.T, mode PQMode, payload Payload, answer []byte) (is, rs *Secure, ierr, rerr error, seen legacyPayload) {
	t.Helper()
	ctx := context.Background()
	a, b := relay.Pipe()
	node, init := mustID(t), mustID(t)
	type out struct {
		s   *Secure
		p   legacyPayload
		err error
	}
	rc := make(chan out, 1)
	go func() { s, p, err := scriptedRespond(ctx, b, node, nil, answer); rc <- out{s, p, err} }()
	is, ierr = initiate(ctx, a, KindSession, node.NodeID(), node.NoisePub, init, nil, payload, hsOpts{pq: mode, kem: systemKEM})
	r := <-rc
	return is, r.s, ierr, r.err, r.p
}

func TestHybridBetweenV114SidesForEveryKind(t *testing.T) {
	for _, tc := range []struct {
		kind    byte
		psk     []byte
		payload Payload
	}{
		{KindSession, nil, Payload{V: 1, Stream: "tcp", Port: 22}},
		{KindJoin, bytes.Repeat([]byte{7}, 32), Payload{V: 1, Stream: "join", Invite: "x", Name: "b"}},
		{KindAccount, nil, Payload{V: 1, Stream: "account", Name: "b"}},
	} {
		for _, modes := range [][2]PQMode{{PQPrefer, PQPrefer}, {PQRequire, PQPrefer}, {PQPrefer, PQRequire}, {PQRequire, PQRequire}} {
			is, rs, ierr, rerr, _ := pqRun(t, tc.kind, tc.psk, tc.payload, pqSides{init: modes[0], resp: modes[1]})
			if ierr != nil || rerr != nil {
				t.Fatalf("kind %d modes %v: %v %v", tc.kind, modes, ierr, rerr)
			}
			if !is.Hybrid || !rs.Hybrid {
				t.Fatalf("kind %d modes %v: hybrid initiator %v responder %v", tc.kind, modes, is.Hybrid, rs.Hybrid)
			}
			if !bytes.Equal(is.HandshakeHash, rs.HandshakeHash) || rs.Payload.PQ != pqKEM {
				t.Fatalf("kind %d: h or offer differs", tc.kind)
			}
			exchange(t, is, rs)
		}
	}
}

func TestHybridKeysAreNotTheClassicalKeys(t *testing.T) {
	ctx := context.Background()
	a, b := relay.Pipe()
	resp, init := mustID(t), mustID(t)
	rc := make(chan result, 1)
	go func() {
		s, err := respond(ctx, b, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, hsOpts{pq: PQPrefer, kem: systemKEM})
		rc <- result{s, err}
	}()
	p, err := initiateHandshake(ctx, a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, Payload{V: 1, Stream: "mesh"}, hsOpts{pq: PQPrefer, kem: systemKEM})
	if err != nil {
		t.Fatal(err)
	}
	ci, cr := p.s.send.UnsafeKey(), p.s.recv.UnsafeKey()
	hi, hr := p.send.UnsafeKey(), p.recv.UnsafeKey()
	if hi == ci || hi == cr || hr == ci || hr == cr || hi == hr {
		t.Fatal("a hybrid key equals a classical key or the other direction's")
	}
	is, err := p.Confirm()
	if err != nil {
		t.Fatal(err)
	}
	r := <-rc
	if r.err != nil {
		t.Fatal(r.err)
	}
	if is.send.UnsafeKey() != r.s.recv.UnsafeKey() || is.recv.UnsafeKey() != r.s.send.UnsafeKey() {
		t.Fatal("the ends derived different hybrid keys")
	}
}

func TestHybridKeyScheduleBindsEveryInput(t *testing.T) {
	k := func(b byte) *noise.CipherState { return noise.UnsafeNewCipherState(suite, [32]byte{b}, 0) }
	ss, h, ct := bytes.Repeat([]byte{1}, 32), bytes.Repeat([]byte{2}, 32), bytes.Repeat([]byte{3}, mlkem.CiphertextSize768)
	base, _, err := hybridKeys(ss, k(4), k(5), h, ct)
	if err != nil {
		t.Fatal(err)
	}
	other := func(b []byte) []byte { c := append([]byte(nil), b...); c[0] ^= 1; return c }
	for name, got := range map[string]func() ([32]byte, [32]byte, error){
		"ss":  func() ([32]byte, [32]byte, error) { return hybridKeys(other(ss), k(4), k(5), h, ct) },
		"i2r": func() ([32]byte, [32]byte, error) { return hybridKeys(ss, k(6), k(5), h, ct) },
		"r2i": func() ([32]byte, [32]byte, error) { return hybridKeys(ss, k(4), k(6), h, ct) },
		"h":   func() ([32]byte, [32]byte, error) { return hybridKeys(ss, k(4), k(5), other(h), ct) },
		"ct":  func() ([32]byte, [32]byte, error) { return hybridKeys(ss, k(4), k(5), h, other(ct)) },
	} {
		if s, _, err := got(); err != nil || s == base {
			t.Fatalf("the hybrid key does not depend on %s", name)
		}
	}
}

func TestHybridCiphersWipeTheSharedSecret(t *testing.T) {
	k := func(b byte) *noise.CipherState { return noise.UnsafeNewCipherState(suite, [32]byte{b}, 0) }
	h, ct := bytes.Repeat([]byte{2}, 32), bytes.Repeat([]byte{3}, mlkem.CiphertextSize768)
	ss := bytes.Repeat([]byte{1}, 32)
	want, _, err := hybridKeys(append([]byte(nil), ss...), k(4), k(5), h, ct)
	if err != nil {
		t.Fatal(err)
	}
	send, _, err := hybridCiphers(ss, k(4), k(5), h, ct)
	if err != nil {
		t.Fatal(err)
	}
	if send.UnsafeKey() != want {
		t.Fatal("wiping changed the derived key")
	}
	if !bytes.Equal(ss, make([]byte, 32)) {
		t.Fatalf("the shared secret outlived the key schedule: %x", ss)
	}
}

func TestPreferInitiatorKeepsTheClassicalHandshakeWithAnOlderNode(t *testing.T) {
	is, rs, ierr, rerr, seen := againstScripted(t, PQPrefer, Payload{V: 1, Stream: "tcp", Port: 22}, msg2Payload)
	if ierr != nil || rerr != nil {
		t.Fatal(ierr, rerr)
	}
	if is.Hybrid || seen.Stream != "tcp" || seen.Port != 22 {
		t.Fatalf("hybrid %v, older node read %+v", is.Hybrid, seen)
	}
	exchange(t, is, rs)
}

func TestOlderInitiatorGetsTheClassicalHandshakeFromAPreferNode(t *testing.T) {
	is, rs, ierr, rerr, _ := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "tcp", Port: 22}, pqSides{init: PQOff, resp: PQPrefer})
	if ierr != nil || rerr != nil || is.Hybrid || rs.Hybrid || rs.Payload.PQ != "" {
		t.Fatalf("%v %v hybrid %v", ierr, rerr, is != nil && is.Hybrid)
	}
	exchange(t, is, rs)
}

func TestOffIgnoresAnOfferAndNeverMakesOne(t *testing.T) {
	is, rs, ierr, rerr, _ := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "mesh"}, pqSides{init: PQPrefer, resp: PQOff})
	if ierr != nil || rerr != nil || is.Hybrid || rs.Hybrid {
		t.Fatal("an off responder upgraded", ierr, rerr)
	}
	exchange(t, is, rs)
	line, offered, err := withOffer(Payload{V: 1, Stream: "mesh", PQ: pqKEM}, PQOff, true)
	if err != nil || offered || string(line) != "{\"v\":1,\"stream\":\"mesh\",\"rekey\":65536}\n" {
		t.Fatalf("off payload %q offered %v err %v", line, offered, err)
	}
}

// Downgrade: the node requires the hybrid exchange and a classical initiator (older, off, or an attacker holding the
// initiator's X25519 key who strips the offer) is refused 4400 before message 2 and before admission.
func TestRequireNodeRefusesAClassicalInitiatorBeforeAdmission(t *testing.T) {
	_, _, ierr, rerr, admitted := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "mesh"}, pqSides{init: PQOff, resp: PQRequire})
	mustBoth4400(t, ierr, rerr)
	if admitted != 0 {
		t.Fatal("a classical initiator reached admission on a node that requires the hybrid exchange")
	}
	if errors.Is(ierr, ErrBadMessage2) {
		t.Fatal("no message 2 was sent, yet the initiator read one")
	}
}

// Downgrade: the initiator requires the hybrid exchange and message 2 comes back classical. Only the node's X25519
// key authenticates that answer, so it is what an attacker able to forge that key would send; the initiator refuses
// it 4400, and the race goes on (ErrBadMessage2).
func TestRequireInitiatorRefusesAClassicalAnswer(t *testing.T) {
	_, _, ierr, rerr, _ := againstScripted(t, PQRequire, Payload{V: 1, Stream: "mesh"}, msg2Payload)
	if !errors.Is(ierr, ErrPQRequired) || !errors.Is(ierr, ErrBadMessage2) || relay.CodeOf(ierr) != wire.CodeCrypto {
		t.Fatalf("initiator %v: want ErrPQRequired, ErrBadMessage2 and 4400", ierr)
	}
	if relay.CodeOf(rerr) != wire.CodeCrypto {
		t.Fatalf("responder %v: want the initiator's 4400", rerr)
	}
}

// Downgrade in transit: a relay that edits message 1 (where the offer is), message 2 (where the acceptance and the
// key are), the KEM record or the hybrid confirmation breaks an AEAD tag or the hybrid keys: 4400 at both ends.
func TestTamperingWithTheNegotiationFailsClosedAtBothEnds(t *testing.T) {
	payload := Payload{V: 1, Stream: "mesh"}
	for name, s := range map[string]pqSides{
		"offer in message 1": {initConn: func(c relay.Conn) relay.Conn { return &tamper{Conn: c, n: 0, edit: flip(-20)} }},
		"kind byte": {initConn: func(c relay.Conn) relay.Conn {
			return &tamper{Conn: c, n: 0, edit: func(p []byte) []byte { p[0] = KindAccount; return p }}
		}},
		"accept in message 2": {respConn: func(c relay.Conn) relay.Conn { return &tamper{Conn: c, n: 0, edit: flip(-200)} }},
		"message 2 truncated": {respConn: func(c relay.Conn) relay.Conn {
			return &tamper{Conn: c, n: 0, edit: func(p []byte) []byte { return p[:64] }}
		}},
		"KEM record":          {initConn: func(c relay.Conn) relay.Conn { return &tamper{Conn: c, n: 1, edit: flip(100)} }},
		"hybrid confirmation": {initConn: func(c relay.Conn) relay.Conn { return &tamper{Conn: c, n: 2, edit: flip(0)} }},
		"confirmation dropped": {initConn: func(c relay.Conn) relay.Conn {
			return &tamper{Conn: c, n: 2, edit: func([]byte) []byte { return make([]byte, 16) }}
		}},
	} {
		for _, modes := range [][2]PQMode{{PQPrefer, PQPrefer}, {PQRequire, PQRequire}} {
			s.init, s.resp = modes[0], modes[1]
			_, _, ierr, rerr, _ := pqRun(t, KindSession, nil, payload, s)
			if name == "KEM record" || name == "hybrid confirmation" || name == "confirmation dropped" {
				// The initiator has confirmed and sent; only the responder sees the break and closes 4400.
				if ierr != nil || relay.CodeOf(rerr) != wire.CodeCrypto {
					t.Fatalf("%s %v: initiator %v responder %v", name, modes, ierr, rerr)
				}
				continue
			}
			mustBoth4400(t, ierr, rerr)
		}
	}
}

// A replayed message 2 from another session (same node, same initiator key, other ephemerals) does not verify.
func TestASplicedMessage2FromAnotherSessionFails(t *testing.T) {
	ctx := context.Background()
	node, init := mustID(t), mustID(t)
	admit := func(byte, []byte, Payload) ([]byte, error) { return nil, nil }
	var old []byte
	{
		a, b := relay.Pipe()
		rec := &recorder{Conn: b}
		go respond(ctx, rec, node, node.NodeID(), admit, hsOpts{pq: PQPrefer, kem: systemKEM})
		if _, err := initiate(ctx, a, KindSession, node.NodeID(), node.NoisePub, init, nil, Payload{V: 1, Stream: "mesh"}, hsOpts{pq: PQPrefer, kem: systemKEM}); err != nil {
			t.Fatal(err)
		}
		old = rec.sent[0]
	}
	a, b := relay.Pipe()
	splice := &tamper{Conn: b, n: 0, edit: func([]byte) []byte { return old }}
	rc := make(chan result, 1)
	go func() {
		s, err := respond(ctx, splice, node, node.NodeID(), admit, hsOpts{pq: PQPrefer, kem: systemKEM})
		rc <- result{s, err}
	}()
	_, ierr := initiate(ctx, a, KindSession, node.NodeID(), node.NoisePub, init, nil, Payload{V: 1, Stream: "mesh"}, hsOpts{pq: PQPrefer, kem: systemKEM})
	mustBoth4400(t, ierr, (<-rc).err)
}

func TestMalformedAcceptsAreRefused(t *testing.T) {
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	ek := dk.EncapsulationKey().Bytes()
	b64 := ident.B64.EncodeToString
	invalidKey := bytes.Repeat([]byte{0xff}, mlkem.EncapsulationKeySize768) // coefficients over q: not a key
	for name, answer := range map[string]string{
		"short key":       "{\"v\":1,\"pq\":\"" + b64(ek[:len(ek)-1]) + "\"}\n",
		"long key":        "{\"v\":1,\"pq\":\"" + b64(append(ek, 0)) + "\"}\n",
		"invalid key":     "{\"v\":1,\"pq\":\"" + b64(invalidKey) + "\"}\n",
		"padded base64":   "{\"v\":1,\"pq\":\"" + b64(ek) + "==\"}\n",
		"extra member":    "{\"v\":1,\"pq\":\"" + b64(ek) + "\",\"x\":1}\n",
		"members swapped": "{\"pq\":\"" + b64(ek) + "\",\"v\":1}\n",
		"v 2":             "{\"v\":2,\"pq\":\"" + b64(ek) + "\"}\n",
		"no LF":           "{\"v\":1,\"pq\":\"" + b64(ek) + "\"}",
		"empty":           "{\"v\":1,\"pq\":\"\"}\n",
	} {
		for _, mode := range []PQMode{PQPrefer, PQRequire} {
			_, _, ierr, _, _ := againstScripted(t, mode, Payload{V: 1, Stream: "mesh"}, []byte(answer))
			if !errors.Is(ierr, ErrBadMessage2) || relay.CodeOf(ierr) != wire.CodeCrypto {
				t.Fatalf("%s (%v): %v, want a bad message 2", name, mode, ierr)
			}
		}
	}
	// An initiator that did not offer reads an acceptance as a bad message 2 too.
	_, _, ierr, _, _ := againstScripted(t, PQOff, Payload{V: 1, Stream: "mesh"}, []byte("{\"v\":1,\"pq\":\""+b64(ek)+"\"}\n"))
	if !errors.Is(ierr, ErrBadMessage2) {
		t.Fatalf("an unasked acceptance: %v", ierr)
	}
}

// The KEM record must be exactly one ML-KEM-768 ciphertext, and a well-formed ciphertext for another key (ML-KEM's
// implicit rejection gives a different secret) fails the hybrid confirmation.
func TestBadKEMCiphertextsAreRefused(t *testing.T) {
	other, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	for name, enc := range map[string]func(*mlkem.EncapsulationKey768) ([]byte, []byte, error){
		"ciphertext for another key": func(ek *mlkem.EncapsulationKey768) ([]byte, []byte, error) {
			ss, _ := ek.Encapsulate()
			_, ct := other.EncapsulationKey().Encapsulate()
			return ss, ct, nil
		},
		"random ciphertext": func(ek *mlkem.EncapsulationKey768) ([]byte, []byte, error) {
			ss, _ := ek.Encapsulate()
			return ss, bytes.Repeat([]byte{0x5a}, mlkem.CiphertextSize768), nil
		},
	} {
		kem := kemSource{generate: mlkem.GenerateKey768, encapsulate: enc}
		_, _, ierr, rerr, _ := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "mesh"}, pqSides{init: PQPrefer, resp: PQPrefer, initKEM: &kem})
		if ierr != nil || relay.CodeOf(rerr) != wire.CodeCrypto {
			t.Fatalf("%s: initiator %v responder %v, want the responder to close 4400", name, ierr, rerr)
		}
	}
	// A KEM record of the wrong size (sent by hand on the classical cipher) and a classical confirmation in its place.
	for name, record := range map[string][]byte{
		"short": make([]byte, mlkem.CiphertextSize768-1), "long": make([]byte, mlkem.CiphertextSize768+1), "classical confirmation": {},
	} {
		ctx := context.Background()
		a, b := relay.Pipe()
		resp, init := mustID(t), mustID(t)
		rc := make(chan result, 1)
		go func() {
			s, err := respond(ctx, b, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, hsOpts{pq: PQPrefer, kem: systemKEM})
			rc <- result{s, err}
		}()
		p, err := initiateHandshake(ctx, a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, Payload{V: 1, Stream: "mesh"}, hsOpts{pq: PQPrefer, kem: systemKEM})
		if err != nil || p.ct == nil {
			t.Fatal(err)
		}
		p.s.Send(record)
		if r := <-rc; relay.CodeOf(r.err) != wire.CodeCrypto {
			t.Fatalf("%s KEM record: responder %v, want 4400", name, r.err)
		}
	}
}

// Message 1 must stay under the 2048-byte payload cap an older node enforces: a payload the offer would push over goes
// without it under prefer (the older node still reads it), and is refused locally under require.
func TestTheOfferNeverPushesAPayloadOverTheOlderCap(t *testing.T) {
	big := Payload{V: 1, Stream: "join-code"}
	for big.Name = ""; ; big.Name += "n" {
		if line, err := EncodePayload(big); err != nil {
			t.Fatal(err)
		} else if len(line) == maxPayload {
			break
		}
	}
	line, offered, err := withOffer(big, PQPrefer, true)
	if err != nil || offered || len(line) != maxPayload {
		t.Fatalf("prefer at the cap: %d bytes offered %v err %v", len(line), offered, err)
	}
	if _, _, err := withOffer(big, PQRequire, true); !errors.Is(err, ErrPQRequired) {
		t.Fatalf("require at the cap: %v", err)
	}
	is, _, ierr, rerr, seen := againstScripted(t, PQPrefer, big, msg2Payload)
	if ierr != nil || rerr != nil || is.Hybrid || len(seen.Name) != len(big.Name) {
		t.Fatal("the older node refused the payload at its cap", ierr, rerr)
	}
	fits := big
	fits.Name = fits.Name[:len(fits.Name)-len(",\"pq\":\"mlkem768\"")]
	if line, offered, err := withOffer(fits, PQPrefer, true); err != nil || !offered || len(line) != maxPayload {
		t.Fatalf("an offer that fits: %d bytes offered %v err %v", len(line), offered, err)
	}
}

// A path race aborts the losers after message 2: a hybrid loser writes nothing after message 1 and its responder
// never opens; the winner confirms.
func TestAnAbortedHybridPathSendsNothingAfterMessage1(t *testing.T) {
	ctx := context.Background()
	resp, init := mustID(t), mustID(t)
	admit := func(byte, []byte, Payload) ([]byte, error) { return nil, nil }
	open := func() (*Pending, *recorder, chan result) {
		a, b := relay.Pipe()
		rec := &recorder{Conn: a}
		rc := make(chan result, 1)
		go func() {
			s, err := respond(ctx, b, resp, resp.NodeID(), admit, hsOpts{pq: PQPrefer, kem: systemKEM})
			rc <- result{s, err}
		}()
		p, err := initiateHandshake(ctx, rec, KindSession, resp.NodeID(), resp.NoisePub, init, nil, Payload{V: 1, Stream: "mesh"}, hsOpts{pq: PQPrefer, kem: systemKEM})
		if err != nil {
			t.Fatal(err)
		}
		return p, rec, rc
	}
	loser, lrec, lrc := open()
	winner, _, wrc := open()
	loser.Abort(1000)
	if len(lrec.sent) != 1 {
		t.Fatalf("the aborted path sent %d messages, want message 1 only", len(lrec.sent))
	}
	if r := <-lrc; r.err == nil || relay.CodeOf(r.err) != 1000 {
		t.Fatalf("the aborted path's responder: %v", r.err)
	}
	is, err := winner.Confirm()
	r := <-wrc
	if err != nil || r.err != nil || !is.Hybrid || !r.s.Hybrid {
		t.Fatal("winner", err, r.err)
	}
	exchange(t, is, r.s)
}

// Reconnecting runs a fresh exchange: a new ML-KEM key and new keys each time.
func TestReconnectsRunFreshHybridExchanges(t *testing.T) {
	ctx := context.Background()
	resp, init := mustID(t), mustID(t)
	seen := map[[32]byte]bool{}
	accepts := map[string]bool{}
	for i := 0; i < 3; i++ {
		a, b := relay.Pipe()
		rec := &recorder{Conn: b}
		rc := make(chan result, 1)
		go func() {
			s, err := respond(ctx, rec, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, hsOpts{pq: PQRequire, kem: systemKEM})
			rc <- result{s, err}
		}()
		is, err := initiate(ctx, a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, Payload{V: 1, Stream: "mesh"}, hsOpts{pq: PQRequire, kem: systemKEM})
		r := <-rc
		if err != nil || r.err != nil || !is.Hybrid {
			t.Fatal(i, err, r.err)
		}
		exchange(t, is, r.s)
		k := is.send.UnsafeKey()
		if seen[k] || accepts[string(rec.sent[0])] {
			t.Fatal("a reconnect reused keys")
		}
		seen[k], accepts[string(rec.sent[0])] = true, true
	}
}

// The hybrid ciphers keep the record layer's REKEY rule.
func TestHybridCiphersRekeyLikeClassicalOnes(t *testing.T) {
	is, rs, ierr, rerr, _ := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "mesh"}, pqSides{init: PQPrefer, resp: PQPrefer})
	if ierr != nil || rerr != nil {
		t.Fatal(ierr, rerr)
	}
	is.send.SetNonce(RekeyInterval - 1)
	rs.recv.SetNonce(RekeyInterval - 1)
	rs.send.SetNonce(RekeyInterval - 1)
	is.recv.SetNonce(RekeyInterval - 1)
	exchange(t, is, rs)
}

// An explained refusal still reaches an initiator that offered the upgrade.
func TestAnExplainedRefusalStillReachesAnInitiatorThatOffers(t *testing.T) {
	ctx := context.Background()
	a, b := relay.Pipe()
	resp, init := mustID(t), mustID(t)
	rc := make(chan result, 1)
	go func() {
		s, err := respond(ctx, b, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, &Refusal{Reason: RefusedUnlisted} }, hsOpts{pq: PQRequire, kem: systemKEM})
		rc <- result{s, err}
	}()
	_, ierr := initiate(ctx, a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, goatDial(true), hsOpts{pq: PQRequire, kem: systemKEM})
	var refused *RefusedError
	if !errors.As(ierr, &refused) || refused.Reason != RefusedUnlisted || relay.CodeOf((<-rc).err) != wire.CodeNotAdmitted {
		t.Fatalf("initiator %v", ierr)
	}
}

func TestParsePQMode(t *testing.T) {
	for v, want := range map[string]PQMode{"": PQPrefer, "prefer": PQPrefer, " On ": PQPrefer, "require": PQRequire, "REQUIRE": PQRequire, "off": PQOff} {
		if got, err := ParsePQMode(v); err != nil || got != want {
			t.Fatalf("%q: %v %v", v, got, err)
		}
	}
	for _, v := range []string{"requier", "0", "false", "yes"} {
		got, err := ParsePQMode(v)
		if got != PQRequire || err == nil || !strings.Contains(err.Error(), "using require") {
			t.Fatalf("%q: %v %v, want require with an error", v, got, err)
		}
	}
	prev := SetPQMode(PQOff)
	defer SetPQMode(prev)
	if err := ConfigurePQ("prefer"); err != nil || CurrentPQMode() != PQPrefer {
		t.Fatal("ConfigurePQ")
	}
}
