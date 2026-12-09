package daemon

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// P0 2026-12-09 (Nightly .2 "Connect device" NoPath): a signed-out solo host the zero-relay gate holds off the relays
// lists its configured relays, with the gate as their uplink, in its snapshot and its status (CONTRACT "Snapshot watch",
// "Status"). The host names those relays in a phone's pairing QR; the pairing invite then opens the uplinks (reach.go).
// It used to list none, so the host found no relay for the QR and cancelled the invite before the gate could open.
func TestAGatedSoloHostListsItsHeldRelaysAndItsPairingInviteOpensThem(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := gatedFounder(t, ctx, rs, "a")
	next := relayWatch(t, a)
	var gen uint64
	until(t, next, &gen, func(l relayLine) bool {
		return len(l.Relays) == 1 && l.Relays[0] == relayState{URL: rs.URL, Uplink: "anonymous"}
	})
	var s Status
	if err := Call(a.st, Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	if len(s.Relays) != 1 || s.Relays[0].URL != rs.URL || s.Relays[0].Uplink != "anonymous" || rs.Online(a.d.NodeID()) {
		t.Fatalf("status relays %+v online %v, want %s held (anonymous) and offline", s.Relays, rs.Online(a.d.NodeID()), rs.URL)
	}

	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)
	expires := time.Now().Add(time.Minute).UnixMilli()
	if m := h.op(t, inviteOp("QQQQQQQQQQQQQQQQ", ident.B64.EncodeToString(newKey(t)), expires)); m["t"] != "invite" {
		t.Fatalf("service.invite answered %v", m)
	}
	until(t, next, &gen, func(l relayLine) bool {
		return len(l.Relays) == 1 && l.Relays[0] == relayState{URL: rs.URL, Uplink: "up"}
	})
	eventually(t, 10*time.Second, "the pairing invite never brought the held relay up", func() bool { return rs.Online(a.d.NodeID()) })
	// A sign-out's stop keeps the cancelled slots: the snapshot still names them, with the halt reason.
	a.d.relaysMu.Lock()
	a.d.stopUplinks("signed-out")
	a.d.publishRelaysLocked()
	a.d.relaysMu.Unlock()
	until(t, next, &gen, func(l relayLine) bool {
		return len(l.Relays) == 1 && l.Relays[0] == relayState{URL: rs.URL, Uplink: "signed-out"}
	})
}

// Review A-gate P1: only the gate's own halts list the held relays. After an account deletion no invite opens them
// (deletionHolds), so the snapshot names none and the host shows no QR a phone could not use; a sign-out's stop, which
// keeps its cancelled slots, lists the configured relays with the halt reason.
func TestOnlyTheGatesHaltsListTheHeldRelays(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := gatedFounder(t, ctx, rs, "a")
	next := relayWatch(t, a)
	var gen uint64
	until(t, next, &gen, func(l relayLine) bool { return len(l.Relays) == 1 && l.Relays[0].Uplink == "anonymous" })
	halt := func(why string) {
		a.d.relaysMu.Lock()
		a.d.upMu.Lock()
		a.d.halted = why
		a.d.upMu.Unlock()
		a.d.publishRelaysLocked()
		a.d.relaysMu.Unlock()
	}
	halt("account-deleted")
	until(t, next, &gen, func(l relayLine) bool { return len(l.Relays) == 0 })
	halt("signed-out")
	until(t, next, &gen, func(l relayLine) bool {
		return len(l.Relays) == 1 && l.Relays[0] == relayState{URL: rs.URL, Uplink: "signed-out"}
	})
}
