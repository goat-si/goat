package relay_test

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// Two uplinks of one node that keep replacing each other (two machines with one identity) never fight at the
// reconnect backoff: after each 4409 an uplink waits a step that doubles from ReplacedBackoff to ReplacedMaxBackoff,
// each delay drawn from the upper half of its step.
func TestTwoUplinksOfOneNodeThatKeepReplacingEachOtherWaitADoublingStepUpToTheCeiling(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	id := newID(t)
	const base, ceiling = 100 * time.Millisecond, 400 * time.Millisecond
	run := func() (chan time.Duration, chan error) {
		u := relay.NewUplink(rs.URL, id)
		u.MinBackoff = time.Millisecond
		u.ReplacedBackoff, u.ReplacedMaxBackoff = base, ceiling
		delays := make(chan time.Duration, 64)
		u.OnReplaced = func(d time.Duration) { delays <- d }
		done := make(chan error, 1)
		go func() { done <- u.Run(ctx) }()
		return delays, done
	}
	delaysA, doneA := run()
	if err := rs.WaitOnline(ctx, id.NodeID()); err != nil {
		t.Fatal(err)
	}
	_, doneB := run()
	for i := range 4 {
		step := min(base<<i, ceiling)
		select {
		case d := <-delaysA:
			if d < step/2 || d > step {
				t.Fatalf("replacement %d: waited %v, want within [%v, %v]", i+1, d, step/2, step)
			}
		case err := <-doneA:
			t.Fatalf("the replaced uplink stopped (%v); want it to wait and dial again", err)
		case <-time.After(30 * time.Second):
			t.Fatalf("replacement %d never came: the two uplinks stopped taking turns", i+1)
		}
	}
	cancel()
	for _, done := range []chan error{doneA, doneB} {
		if err := <-done; !errors.Is(err, context.Canceled) {
			t.Fatalf("an uplink ended with %v, want only its context's end", err)
		}
	}
}

// Redial ends a replaced uplink's wait at once (the daemon's wake redial and reconnect op): a node that a brief
// overlap replaced is back without waiting out its step, and takes the node back from the other uplink.
func TestRedialEndsAReplacedUplinksWaitAtOnce(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	id := newID(t)
	u := relay.NewUplink(rs.URL, id)
	u.MinBackoff = time.Millisecond
	u.ReplacedBackoff, u.ReplacedMaxBackoff = time.Hour, time.Hour
	ups := make(chan bool, 16)
	u.OnState = func(up bool) { ups <- up }
	replaced := make(chan time.Duration, 4)
	u.OnReplaced = func(d time.Duration) { replaced <- d }
	done := make(chan error, 1)
	go func() { done <- u.Run(ctx) }()
	if !<-ups {
		t.Fatal("the uplink did not come up")
	}
	// The other uplink keeps the strict behavior: once replaced, its Run returns ErrReplaced.
	_, _, otherDone := startUplink(t, ctx, rs, id)
	select {
	case <-replaced:
	case <-time.After(10 * time.Second):
		t.Fatal("the first uplink was never replaced")
	}
	if up := <-ups; up {
		t.Fatal("want the replaced uplink's down event")
	}
	u.Redial()
	select {
	case up := <-ups:
		if !up {
			t.Fatal("want the redialed uplink up")
		}
	case err := <-done:
		t.Fatalf("the replaced uplink stopped (%v)", err)
	case <-time.After(10 * time.Second):
		t.Fatal("Redial did not end the replaced uplink's hour-long wait")
	}
	if err := <-otherDone; !errors.Is(err, relay.ErrReplaced) {
		t.Fatalf("the strict uplink ended with %v, want ErrReplaced", err)
	}
}
