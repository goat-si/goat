package daemon

import (
	"errors"
	"strconv"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// GOAT 1 #3472/#3473 (P1-01.5): the node tells a phone that asks (Payload.Refusal 1) "this registration's list does
// not name you" apart from "GOAT is not registered, or has not sent its list yet". Only the first is definite: the
// phone hides what it kept from that machine until it is accepted again. The second keeps today's plain 4401, which
// the phone rechecks (GOAT 1 #3584, P1-03.4), and a phone that does not ask gets the plain 4401 in every case. A list
// counts only once the program vouched for it (service.clients.vouch, contract v1.8): an older program, or one that
// cannot read its own list of phones, sends lists it does not vouch for, and those stay plain.
func askingGoatService() session.Payload {
	p := goatService()
	p.Refusal = 1
	return p
}

// vouch sends service.clients.vouch for gen and returns the answer.
func (h *holder) vouch(t *testing.T, gen int) map[string]any {
	t.Helper()
	return h.op(t, `{"op":"service.clients.vouch","gen":`+strconv.Itoa(gen)+`}`)
}

// vouched requires gen vouched.
func (h *holder) vouched(t *testing.T, gen int) {
	t.Helper()
	if m := h.vouch(t, gen); m["t"] != "vouched" || m["gen"] != float64(gen) {
		t.Fatalf("vouch %d answered %v", gen, m)
	}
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

// unregistered requires the node's explained "unregistered" answer: no goat2 registration right now, which passes once
// GOAT registers again (contract v1.15). It is never the definite "unlisted".
func (f *clientFixture) unregistered(t *testing.T, why string, p *ident.Identity) {
	t.Helper()
	_, err := dialAs(f.ctx, f.rs, p, f.a, askingGoatService())
	if reason, ok := explainedAs(err); !ok || reason != session.RefusedUnregistered || relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("%s: got %v (explained %q), want the node's unregistered answer with 4401", why, err, reason)
	}
}

func TestAKeyTheGoatListDoesNotNameGetsTheDefiniteAnswerOnlyOnceAVouchedListApplies(t *testing.T) {
	f := newClientFixture(t)
	p, stranger := phone(t), phone(t)
	// Registered, no list yet (GOAT sends it right after registering): nothing is definite.
	f.plain(t, "before the first list", p, askingGoatService())
	f.h.setList(t, 1, p)
	// A list nobody vouched for (an older GOAT, or one that cannot read its phones): still plain.
	f.plain(t, "a list not vouched for", stranger, askingGoatService())
	f.h.vouched(t, 1)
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
	// The phone's machine removed it: its last phone, so the list is empty. Plain until GOAT vouches for that list.
	f.h.setList(t, 2)
	f.plain(t, "a new list not vouched for yet", p, askingGoatService())
	f.h.vouched(t, 2)
	f.definite(t, "a key the vouched list dropped", p)
	f.plain(t, "a dropped key that does not ask", p, goatService())
}

// Backlog P2 "Pen: answer no GOAT registration with a code other than 4401": GOAT quitting, crashing, updating or
// restarting leaves no goat2 registration for a while. A phone the vouched list named dials in that gap and hears
// "unregistered" (retry), never "unlisted" (pair again); a key the vouched list does not name still hears "unlisted"
// while GOAT is registered. A registration whose list has not arrived stays the plain 4401.
func TestAListedPhoneDialingWhileGoatIsNotRegisteredHearsUnregisteredNotUnlisted(t *testing.T) {
	f := newClientFixture(t)
	p, stranger := phone(t), phone(t)
	f.h.setList(t, 1, p)
	f.h.vouched(t, 1)
	sec, err := dialAs(f.ctx, f.rs, p, f.a, askingGoatService())
	if err != nil {
		t.Fatalf("a listed key that asks: %v", err)
	}
	sec.Close(wire.CodeNormal)
	f.definite(t, "a key the vouched list does not name", stranger)
	// GOAT quits (or restarts its Pen run): no registration.
	f.h.c.Close()
	awaitEnded(t, f.ctx, f.ended, f.h.reply["id"])
	f.unregistered(t, "the listed phone while GOAT is not registered", p)
	f.unregistered(t, "any key while GOAT is not registered", stranger)
	f.plain(t, "the listed phone not asking while GOAT is not registered", p, goatService())
	// GOAT registers again; its list has not arrived.
	h := register(t, f.a, "goat2", f.prog.port(), f.prog.key)
	f.plain(t, "a new registration without its list", p, askingGoatService())
	h.setList(t, 1, p)
	h.vouched(t, 1)
	sec, err = dialAs(f.ctx, f.rs, p, f.a, askingGoatService())
	if err != nil {
		t.Fatalf("listed again: %v", err)
	}
	sec.Close(wire.CodeNormal)
	f.definite(t, "a key the new vouched list does not name", stranger)
}

// A key the node never saw hears "unregistered" too while GOAT is not registered; only the goat2 service explains it.
func TestOnlyTheGoat2ServiceAnswersUnregistered(t *testing.T) {
	f := newClientFixture(t)
	f.h.c.Close()
	awaitEnded(t, f.ctx, f.ended, f.h.reply["id"])
	f.unregistered(t, "a fresh key", phone(t))
	f.plain(t, "another service name", phone(t), session.Payload{V: 1, Stream: "service", Name: "other", Refusal: 1})
}

func TestOnlyTheGoat2ServiceExplains(t *testing.T) {
	f := newClientFixture(t)
	p := phone(t)
	other := newProgram(t, "other", newKey(t))
	other.serve()
	register(t, f.a, "other", other.port(), other.key)
	f.h.setList(t, 1)
	f.h.vouched(t, 1)
	f.plain(t, "another service name", p, session.Payload{V: 1, Stream: "service", Name: "other", Refusal: 1})
}

// The vouch names the list applied on this registration and nothing else; only the goat2 registration takes it.
func TestAVouchIsRefusedUnlessItNamesTheListAppliedOnTheGoat2Registration(t *testing.T) {
	f := newClientFixture(t)
	refused := func(why string, h *holder, line string) {
		t.Helper()
		if m := h.op(t, line); m["t"] != "refused" || m["op"] != "service.clients.vouch" {
			t.Fatalf("%s: answered %v, want the vouch refused", why, m)
		}
	}
	refused("before any list", f.h, `{"op":"service.clients.vouch","gen":1}`)
	f.h.setList(t, 3)
	refused("an older gen", f.h, `{"op":"service.clients.vouch","gen":2}`)
	refused("a later gen", f.h, `{"op":"service.clients.vouch","gen":4}`)
	refused("an extra member", f.h, `{"op":"service.clients.vouch","gen":3,"all":true}`)
	refused("no gen", f.h, `{"op":"service.clients.vouch"}`)
	f.h.vouched(t, 3)
	other := newProgram(t, "other", newKey(t))
	other.serve()
	refused("another service", register(t, f.a, "other", other.port(), other.key), `{"op":"service.clients.vouch","gen":1}`)
	// A refused vouch changed nothing: the vouched list still explains.
	f.definite(t, "after the refusals", phone(t))
}
