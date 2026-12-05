package daemon

import (
	"errors"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// GOAT 1 #3472/#3473 (P1-01.5): the node tells a phone that asks (Payload.Refusal 1) "this registration's list does
// not name you" apart from "GOAT is not registered, or has not sent its list yet". Only the first is definite: the
// phone hides what it kept from that machine until it is accepted again. The second keeps today's plain 4401, which
// the phone rechecks (GOAT 1 #3584, P1-03.4), and a phone that does not ask gets the plain 4401 in every case.
func askingGoatService() session.Payload {
	p := goatService()
	p.Refusal = 1
	return p
}

func explainedAs(err error) (string, bool) {
	var refused *session.RefusedError
	if errors.As(err, &refused) {
		return refused.Reason, true
	}
	return "", false
}

// definite requires the node's explained "unlisted" answer.
func (f *clientFixture) definite(t *testing.T, why string, p *ident.Identity) {
	t.Helper()
	_, err := dialAs(f.ctx, f.rs, p, f.a, askingGoatService())
	if reason, ok := explainedAs(err); !ok || reason != session.RefusedUnlisted || relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("%s: got %v, want the node's unlisted answer with 4401", why, err)
	}
}

// plain requires the plain 4401 before message 2, explained to nobody.
func (f *clientFixture) plain(t *testing.T, why string, p *ident.Identity, payload session.Payload) {
	t.Helper()
	_, err := dialAs(f.ctx, f.rs, p, f.a, payload)
	if reason, ok := explainedAs(err); ok || relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("%s: got %v (explained %q), want the plain 4401", why, err, reason)
	}
}

func TestAKeyTheGoatListDoesNotNameGetsTheDefiniteAnswerOnlyOnceAListApplies(t *testing.T) {
	f := newClientFixture(t)
	p, stranger := phone(t), phone(t)
	// Registered, no list yet (GOAT sends it right after registering): nothing is definite.
	f.plain(t, "before the first list", p, askingGoatService())
	f.h.setList(t, 1, p)
	sec, err := dialAs(f.ctx, f.rs, p, f.a, askingGoatService())
	if err != nil {
		t.Fatalf("a listed key that asks: %v", err)
	}
	if err := echo(f.ctx, sec, "x"); err != nil {
		t.Fatal(err)
	}
	sec.Close(wire.CodeNormal)
	f.definite(t, "a key the list does not name", stranger)
	f.plain(t, "the same key, not asking", stranger, goatService())
	// The phone's machine removed it: its last phone, so the list is empty, and still definite.
	f.h.setList(t, 2)
	f.definite(t, "a key the list dropped", p)
	f.plain(t, "a dropped key that does not ask", p, goatService())
}

func TestNoGoatRegistrationOrOneWithoutItsListIsNeverDefinite(t *testing.T) {
	f := newClientFixture(t)
	p := phone(t)
	f.h.setList(t, 1)
	f.definite(t, "listed nowhere under a list", p)
	// GOAT quits (or restarts its Pen run): no registration.
	f.h.c.Close()
	awaitEnded(t, f.ctx, f.ended, f.h.reply["id"])
	f.plain(t, "no registration", p, askingGoatService())
	// GOAT registers again; its list has not arrived.
	h := register(t, f.a, "goat2", f.prog.port(), f.prog.key)
	f.plain(t, "a new registration without its list", p, askingGoatService())
	h.setList(t, 1, p)
	sec, err := dialAs(f.ctx, f.rs, p, f.a, askingGoatService())
	if err != nil {
		t.Fatalf("listed again: %v", err)
	}
	sec.Close(wire.CodeNormal)
}

func TestOnlyTheGoat2ServiceExplains(t *testing.T) {
	f := newClientFixture(t)
	p := phone(t)
	other := newProgram(t, "other", newKey(t))
	other.serve()
	register(t, f.a, "other", other.port(), other.key)
	f.h.setList(t, 1)
	f.plain(t, "another service name", p, session.Payload{V: 1, Stream: "service", Name: "other", Refusal: 1})
}
