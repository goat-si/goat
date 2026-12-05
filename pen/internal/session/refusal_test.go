package session

import (
	"errors"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// GOAT 1 #3472/#3473 (P1-01.5): a phone the node's goat2 registration no longer lists gets a definite answer, which the
// phone may act on (hide what it kept from that machine), while "GOAT is not registered" stays a plain 4401 the phone
// rechecks. The answer is message 2's payload, so only the holder of the node's Noise key can give it (a relay can
// forge a close code, never this), and only an initiator that asked for it (Payload.Refusal 1) gets it: an older
// initiator, which reads any message 2 but {"v":1} as a forgery, keeps the plain 4401 (contract v1.8).
func goatDial(asks bool) Payload {
	p := Payload{V: 1, Stream: "service", Name: "goat2"}
	if asks {
		p.Refusal = 1
	}
	return p
}

func TestAnUnlistedRefusalIsExplainedInMessage2ToAnInitiatorThatAsks(t *testing.T) {
	admit := func(byte, []byte, Payload) ([]byte, error) { return nil, &Refusal{Reason: RefusedUnlisted} }
	_, _, ierr, rerr := handshake(t, KindSession, nil, admit, goatDial(true))
	var refused *RefusedError
	if !errors.As(ierr, &refused) || refused.Reason != RefusedUnlisted {
		t.Fatalf("initiator %v, want the node's unlisted answer", ierr)
	}
	if relay.CodeOf(ierr) != wire.CodeNotAdmitted || relay.CodeOf(rerr) != wire.CodeNotAdmitted {
		t.Fatalf("initiator %v responder %v, want 4401 on both", ierr, rerr)
	}
	if errors.Is(ierr, ErrBadMessage2) {
		t.Fatal("the node's own answer read as a forged message 2")
	}
}

func TestAnInitiatorThatDoesNotAskGetsThePlain4401Unanswered(t *testing.T) {
	admit := func(byte, []byte, Payload) ([]byte, error) { return nil, &Refusal{Reason: RefusedUnlisted} }
	_, _, ierr, rerr := handshake(t, KindSession, nil, admit, goatDial(false))
	var refused *RefusedError
	if errors.As(ierr, &refused) {
		t.Fatalf("an initiator that did not ask got %v", ierr)
	}
	if relay.CodeOf(ierr) != wire.CodeNotAdmitted || relay.CodeOf(rerr) != wire.CodeNotAdmitted {
		t.Fatalf("initiator %v responder %v, want 4401", ierr, rerr)
	}
}

func TestAnyOtherRefusalStaysAPlain4401EvenWhenTheInitiatorAsks(t *testing.T) {
	// GOAT not registered, an older node (it ignores the field), a busy node: no message 2, the code as before.
	for _, refusal := range []error{errors.New("not registered"), &relay.CloseError{Code: wire.CodeCaps}} {
		admit := func(byte, []byte, Payload) ([]byte, error) { return nil, refusal }
		_, _, ierr, rerr := handshake(t, KindSession, nil, admit, goatDial(true))
		var refused *RefusedError
		if errors.As(ierr, &refused) {
			t.Fatalf("%v: initiator got %v, want no explained refusal", refusal, ierr)
		}
		want := relay.CodeOf(refusal)
		if want == 0 {
			want = wire.CodeNotAdmitted
		}
		if relay.CodeOf(ierr) != want || relay.CodeOf(rerr) != want {
			t.Fatalf("%v: initiator %v responder %v, want %d", refusal, ierr, rerr, want)
		}
	}
}

func TestAnInitiatorThatAsksStillOpensAnAdmittedSession(t *testing.T) {
	is, rs, ierr, rerr := handshake(t, KindSession, nil, func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, goatDial(true))
	if ierr != nil || rerr != nil {
		t.Fatal(ierr, rerr)
	}
	exchange(t, is, rs)
}
