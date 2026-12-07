package daemon

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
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

// The service redeems the code when the poll reaches it, but its answer arrives after the poll's own deadline (#4131
// review): the answer must still be read, or the token is lost and every later poll of the code gets 410 ("the
// sign-in code expired"). The app's long poll that joined the flight gets the sign-in too.
func TestDeviceLoginPollAnsweredAfterTheDeadlineStillSignsIn(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.Start()
	t.Cleanup(rs.Close)
	st := shortDir(t)
	id := identity(t, st, rs.URL, "pc1")
	if _, err := mesh.Found(st, id, "pc1", 1); err != nil {
		t.Fatal(err)
	}
	f := logintest.New()
	f.MinPoll = 0
	f.Interval = 1
	var tokenDelay atomic.Int64
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/device/token" {
			f.ServeHTTP(w, r)
			return
		}
		rec := httptest.NewRecorder()
		f.ServeHTTP(rec, r) // the service decides (and redeems) now
		// discipline-allow: test-fixed-sleep the delayed answer is the behaviour under test; nothing is read back after it
		time.Sleep(time.Duration(tokenDelay.Load()))
		for k, v := range rec.Header() {
			w.Header()[k] = v
		}
		w.WriteHeader(rec.Code)
		w.Write(rec.Body.Bytes())
	}))
	t.Cleanup(srv.Close)
	f.URL = srv.URL
	n := startDaemonNoWait(t, ctx, Options{Store: st, ZeroRelayAnonymous: true})
	var s AccountLoginResult
	if err := Call(st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: f.URL}, &s); err != nil {
		t.Fatalf("account.login: %v", err)
	}
	if !f.Approve(s.UserCode, googleAcct) {
		t.Fatal("approve failed")
	}
	tokenDelay.Store(int64(2 * time.Second))

	// The callback's poll: interval 1, deadline 2 s. Its poll leaves at 1 s and is answered at 3 s.
	short := make(chan completeOutcome, 1)
	go func() {
		var o completeOutcome
		o.err = Call(st, completeReq(f, s, 1, 2), &o.res)
		short <- o
	}()
	waitCondition(t, 10*time.Second, func() bool {
		n.d.loginFlights.mu.Lock()
		defer n.d.loginFlights.mu.Unlock()
		return len(n.d.loginFlights.m) == 1
	})
	long := make(chan completeOutcome, 1)
	go func() {
		var o completeOutcome
		o.err = Call(st, completeReq(f, s, 2, 600), &o.res)
		long <- o
	}()
	for i, ch := range []chan completeOutcome{short, long} {
		select {
		case o := <-ch:
			if o.err != nil || !o.res.Account.Bound || o.res.Account.AccountID != googleAcct.AccountID {
				t.Fatalf("completion %d: err=%v account=%+v", i, o.err, o.res.Account)
			}
		case <-ctx.Done():
			t.Fatalf("completion %d never ended", i)
		}
	}
}
