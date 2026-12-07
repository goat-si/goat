package daemon

import (
	"context"
	"strings"
	"testing"
	"time"
)

// The flight's deadlines (login_flight.go): every call keeps its own expiresIn, whether it leads or waits.

// A leader whose own deadline ends before the sign-in finishes (the callback's 120 s poll) must not end the app's
// longer poll that joined it: the waiter leads a new flight and still signs in.
func TestDeviceLoginWaiterTakesOverWhenTheLeaderTimesOut(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	n, f, s := newDeviceLoginRig(t, ctx, "pc1")

	leader := make(chan error, 1)
	go func() {
		var res AccountLoginResult
		// Interval 5 > its 1 s deadline: the short poll ends without polling, so no poll of it can still be in flight
		// at the service (and redeem the code there) once the sign-in is approved below.
		leader <- Call(n.st, completeReq(f, s, 5, 1), &res)
	}()
	// The short poll leads: wait (bounded) until its flight exists before the long poll joins.
	waitCondition(t, 10*time.Second, func() bool {
		n.d.loginFlights.mu.Lock()
		defer n.d.loginFlights.mu.Unlock()
		return len(n.d.loginFlights.m) == 1
	})
	waiter := make(chan completeOutcome, 1)
	go func() {
		var o completeOutcome
		o.err = Call(n.st, completeReq(f, s, 2, 600), &o.res)
		waiter <- o
	}()
	select {
	case err := <-leader:
		if err == nil || !strings.Contains(err.Error(), context.DeadlineExceeded.Error()) {
			t.Fatalf("short poll = %v, want its own deadline", err)
		}
	case <-ctx.Done():
		t.Fatal("short poll never ended")
	}
	if !f.Approve(s.UserCode, googleAcct) {
		t.Fatal("approve failed")
	}
	select {
	case o := <-waiter:
		if o.err != nil || !o.res.Account.Bound {
			t.Fatalf("long poll after the short one timed out: err=%v account=%+v", o.err, o.res.Account)
		}
	case <-ctx.Done():
		t.Fatal("long poll never ended")
	}
}

// A short call that joins a longer flight ends at its own deadline; the flight keeps going and signs in.
func TestDeviceLoginShortWaiterEndsAtItsOwnDeadline(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	n, f, s := newDeviceLoginRig(t, ctx, "pc1")

	long := make(chan completeOutcome, 1)
	go func() {
		var o completeOutcome
		o.err = Call(n.st, completeReq(f, s, 2, 600), &o.res)
		long <- o
	}()
	waitCondition(t, 10*time.Second, func() bool {
		n.d.loginFlights.mu.Lock()
		defer n.d.loginFlights.mu.Unlock()
		return len(n.d.loginFlights.m) == 1
	})
	short := make(chan error, 1)
	go func() {
		var res AccountLoginResult
		short <- Call(n.st, completeReq(f, s, 1, 1), &res)
	}()
	select {
	case err := <-short:
		if err == nil || !strings.Contains(err.Error(), context.DeadlineExceeded.Error()) {
			t.Fatalf("short call = %v, want its own deadline", err)
		}
	case <-ctx.Done():
		t.Fatal("short call never ended")
	}
	if !f.Approve(s.UserCode, googleAcct) {
		t.Fatal("approve failed")
	}
	select {
	case o := <-long:
		if o.err != nil || !o.res.Account.Bound {
			t.Fatalf("long poll: err=%v account=%+v", o.err, o.res.Account)
		}
	case <-ctx.Done():
		t.Fatal("long poll never ended")
	}
}
