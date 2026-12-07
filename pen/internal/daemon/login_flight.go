package daemon

import (
	"context"
	"crypto/sha256"
	"errors"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
)

// The login service hands a device code's token out once and answers every later poll with 410, which the client
// reads as login.ErrExpired. The desktop host can ask this daemon to finish one code several times at once: the
// app's long poll, the poll the loopback OAuth callback starts, and a new long poll after the host's own call timed
// out while this daemon still polled (#4131). Every such call joins one flight per code, and the flight's outcome
// is kept for the code's lifetime, so no caller ever polls a code this daemon already redeemed.

const (
	// deviceLoginMemo is how long a finished flight's outcome is kept: the service's device code lifetime.
	deviceLoginMemo = 10 * time.Minute
	// deviceLoginFlightCap bounds the codes kept at once; the oldest finished one goes first.
	deviceLoginFlightCap = 16
)

type deviceLoginFlight struct {
	done chan struct{}
	// Set before done closes.
	res AccountLoginResult
	err error
	// kept: the outcome is final for this code (redeemed, or the service ended the code); others may run again.
	kept    bool
	expires time.Time
}

type deviceLoginFlights struct {
	mu sync.Mutex
	m  map[[32]byte]*deviceLoginFlight
}

func deviceLoginKey(code string) [32]byte { return sha256.Sum256([]byte(code)) }

// acquire returns the flight for code and whether the caller leads it. A finished flight that is not kept is
// replaced by a new one the caller leads.
func (fs *deviceLoginFlights) acquire(code string, now time.Time) (*deviceLoginFlight, bool) {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	if fs.m == nil {
		fs.m = map[[32]byte]*deviceLoginFlight{}
	}
	key := deviceLoginKey(code)
	for k, f := range fs.m {
		if finished(f) && (!f.kept || !now.Before(f.expires)) {
			delete(fs.m, k)
		}
	}
	if f := fs.m[key]; f != nil {
		return f, false
	}
	for len(fs.m) >= deviceLoginFlightCap {
		var oldest [32]byte
		var at time.Time
		found := false
		for k, f := range fs.m {
			if finished(f) && (!found || f.expires.Before(at)) {
				oldest, at, found = k, f.expires, true
			}
		}
		if !found {
			break // every kept code is still polling; let this one through unshared
		}
		delete(fs.m, oldest)
	}
	f := &deviceLoginFlight{done: make(chan struct{})}
	fs.m[key] = f
	return f, true
}

func finished(f *deviceLoginFlight) bool {
	select {
	case <-f.done:
		return true
	default:
		return false
	}
}

func (fs *deviceLoginFlights) finish(f *deviceLoginFlight, res AccountLoginResult, err error, kept bool, now time.Time) {
	fs.mu.Lock()
	f.res, f.err, f.kept, f.expires = res, err, kept, now.Add(deviceLoginMemo)
	close(f.done)
	fs.mu.Unlock()
}

// forget drops every finished outcome (a sign-out makes a remembered sign-in stale).
func (fs *deviceLoginFlights) forget() {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	for k, f := range fs.m {
		if finished(f) {
			delete(fs.m, k)
		}
	}
}

// keepDeviceLoginOutcome reports whether an outcome is final for its code: the code was redeemed (the token is
// gone whatever happened next), or the service ended it. A context or transport error before a token is not.
func keepDeviceLoginOutcome(redeemed bool, err error) bool {
	if redeemed || err == nil {
		return true
	}
	var conflict *login.ConflictError
	return errors.Is(err, login.ErrExpired) || errors.Is(err, login.ErrDenied) || errors.As(err, &conflict)
}

// completeDeviceOnce runs redeem as the one flight for code, or waits for the running one and returns its outcome.
// A waiter waits at most waitFor (its own expiresIn, as its own poll would) and leads a new flight when the
// leader stopped without a final outcome (the leader's own deadline or context ended first).
func (d *Daemon) completeDeviceOnce(ctx context.Context, code string, pending AccountLoginResult, waitFor time.Duration,
	redeem func() (AccountLoginResult, bool, error)) (AccountLoginResult, error) {
	waitCtx, cancel := context.WithTimeout(ctx, waitFor)
	defer cancel()
	for {
		f, lead := d.loginFlights.acquire(code, d.now())
		if lead {
			res, redeemed, err := redeem()
			d.loginFlights.finish(f, res, err, keepDeviceLoginOutcome(redeemed, err), d.now())
			return res, err
		}
		select {
		case <-waitCtx.Done():
			return pending, waitCtx.Err()
		case <-f.done:
		}
		if !f.kept && waitCtx.Err() == nil && (errors.Is(f.err, context.Canceled) || errors.Is(f.err, context.DeadlineExceeded)) {
			continue
		}
		res := f.res
		if f.err == nil {
			res.Account = d.AccountStatus()
			res.EarlyAccess = res.Account.EarlyAccess
		}
		return res, f.err
	}
}
