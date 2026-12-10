package session

import (
	"bytes"
	"context"
	"crypto/mlkem"
	"errors"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Part 4 PQ hardening: the mixed-version policy matrix in one table, the offer values a v1.14 node must not read as
// the hybrid offer, and the KEM failures an initiator must refuse without keeping the shared secret. "older" is a
// side older than v1.14: as initiator it sends the classical payload byte for byte (PQOff, TestOffIgnoresAnOfferAndNeverMakesOne),
// as responder it ignores the offer and answers {"v":1} (scriptedRespond with msg2Payload).

func TestPQPolicyMatrixAcrossVersions(t *testing.T) {
	const (
		hybrid = iota
		classical
		refused
	)
	payload := Payload{V: 1, Stream: "mesh"}
	for _, tc := range []struct {
		name       string
		init, resp string
		want       int
	}{
		{"prefer to prefer", "prefer", "prefer", hybrid},
		{"require to require", "require", "require", hybrid},
		{"prefer to require", "prefer", "require", hybrid},
		{"require to prefer", "require", "prefer", hybrid},
		{"older to prefer", "older", "prefer", classical},
		{"prefer to older", "prefer", "older", classical},
		{"older to require", "older", "require", refused},
		{"require to older", "require", "older", refused},
	} {
		mode := map[string]PQMode{"prefer": PQPrefer, "require": PQRequire, "older": PQOff}
		var (
			is, rs     *Secure
			ierr, rerr error
			admitted   = -1 // scriptedRespond has no admission step
		)
		if tc.resp == "older" {
			is, rs, ierr, rerr, _ = againstScripted(t, mode[tc.init], payload, msg2Payload)
		} else {
			is, rs, ierr, rerr, admitted = pqRun(t, KindSession, nil, payload, pqSides{init: mode[tc.init], resp: mode[tc.resp]})
		}
		switch tc.want {
		case hybrid, classical:
			if ierr != nil || rerr != nil || is == nil || rs == nil {
				t.Fatalf("%s: initiator %v responder %v", tc.name, ierr, rerr)
			}
			if is.Hybrid != (tc.want == hybrid) || rs.Hybrid != (tc.want == hybrid && tc.resp != "older") {
				t.Fatalf("%s: hybrid initiator %v responder %v", tc.name, is.Hybrid, rs.Hybrid)
			}
			exchange(t, is, rs)
		case refused:
			// Zero session establishment: neither end returns a session, both see 4400, nothing was admitted.
			if is != nil || rs != nil {
				t.Fatalf("%s: a refused handshake returned a session (initiator %v, responder %v)", tc.name, is != nil, rs != nil)
			}
			mustBoth4400(t, ierr, rerr)
			if admitted > 0 {
				t.Fatalf("%s: a classical initiator reached admission", tc.name)
			}
			if tc.init == "require" && !errors.Is(ierr, ErrPQRequired) {
				t.Fatalf("%s: initiator %v, want ErrPQRequired", tc.name, ierr)
			}
		}
	}
}

// offerPayload is message 1's payload with any "pq" value, as a buggy or future initiator might send it.
type offerPayload struct {
	V      int    `json:"v"`
	Stream string `json:"stream"`
	PQ     string `json:"pq,omitempty"`
}

// runAny runs initiate with any payload type against a v1.14 responder.
func runAny(t *testing.T, payload any, initMode, respMode PQMode) (is, rs *Secure, ierr, rerr error, admitted int) {
	t.Helper()
	ctx := context.Background()
	a, b := relay.Pipe()
	resp, init := mustID(t), mustID(t)
	rc := make(chan result, 1)
	go func() {
		s, err := respond(ctx, b, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { admitted++; return nil, nil }, hsOpts{pq: respMode, kem: systemKEM})
		rc <- result{s, err}
	}()
	is, ierr = initiate(ctx, a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, payload, hsOpts{pq: initMode, kem: systemKEM})
	r := <-rc
	return is, r.s, ierr, r.err, admitted
}

// Only the exact value "mlkem768" is the offer: another KEM name, another case or an empty value is no offer, so a
// prefer node answers classically and a require node refuses before admission.
func TestOnlyTheExactOfferValueUpgrades(t *testing.T) {
	for _, value := range []string{"MLKEM768", "mlkem1024", "x25519", "mlkem768 ", "1"} {
		p := offerPayload{V: 1, Stream: "mesh", PQ: value}
		is, rs, ierr, rerr, _ := runAny(t, p, PQOff, PQPrefer)
		if ierr != nil || rerr != nil || is.Hybrid || rs.Hybrid || rs.Payload.PQ != value {
			t.Fatalf("%q to a prefer node: %v %v", value, ierr, rerr)
		}
		exchange(t, is, rs)
		is, rs, ierr, rerr, admitted := runAny(t, p, PQOff, PQRequire)
		if is != nil || rs != nil || admitted != 0 {
			t.Fatalf("%q to a require node: session or admission (admitted %d)", value, admitted)
		}
		mustBoth4400(t, ierr, rerr)
	}
}

// A require initiator with a payload it cannot put the offer in refuses locally, closes 4400 and sends nothing.
func TestARequireInitiatorWithoutAnOfferSlotSendsNothing(t *testing.T) {
	is, rs, ierr, rerr, admitted := runAny(t, offerPayload{V: 1, Stream: "mesh"}, PQRequire, PQPrefer)
	if is != nil || rs != nil || admitted != 0 || !errors.Is(ierr, ErrPQRequired) {
		t.Fatalf("initiator %v, admitted %d", ierr, admitted)
	}
	if relay.CodeOf(rerr) != wire.CodeCrypto {
		t.Fatalf("responder %v: want the initiator's 4400", rerr)
	}
}

// An encapsulation the initiator cannot use (an error, or a ciphertext of the wrong size) is a bad message 2 under
// both policies, and the shared secret it returned is wiped before the handshake returns.
func TestARefusedEncapsulationWipesItsSecret(t *testing.T) {
	for name, enc := range map[string]func(ss []byte) func(*mlkem.EncapsulationKey768) ([]byte, []byte, error){
		"error": func(ss []byte) func(*mlkem.EncapsulationKey768) ([]byte, []byte, error) {
			return func(*mlkem.EncapsulationKey768) ([]byte, []byte, error) { return ss, nil, errors.New("kem failed") }
		},
		"short ciphertext": func(ss []byte) func(*mlkem.EncapsulationKey768) ([]byte, []byte, error) {
			return func(*mlkem.EncapsulationKey768) ([]byte, []byte, error) {
				return ss, make([]byte, mlkem.CiphertextSize768-1), nil
			}
		},
		"long ciphertext": func(ss []byte) func(*mlkem.EncapsulationKey768) ([]byte, []byte, error) {
			return func(*mlkem.EncapsulationKey768) ([]byte, []byte, error) {
				return ss, make([]byte, mlkem.CiphertextSize768+1), nil
			}
		},
	} {
		for _, mode := range []PQMode{PQPrefer, PQRequire} {
			ss := bytes.Repeat([]byte{0xa5}, 32)
			kem := kemSource{generate: mlkem.GenerateKey768, encapsulate: enc(ss)}
			is, rs, ierr, rerr, _ := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "mesh"}, pqSides{init: mode, resp: mode, initKEM: &kem})
			if is != nil || rs != nil || !errors.Is(ierr, ErrBadMessage2) {
				t.Fatalf("%s (%v): initiator %v", name, mode, ierr)
			}
			mustBoth4400(t, ierr, rerr)
			if !bytes.Equal(ss, make([]byte, 32)) {
				t.Fatalf("%s (%v): the refused shared secret was kept: %x", name, mode, ss)
			}
		}
	}
}
