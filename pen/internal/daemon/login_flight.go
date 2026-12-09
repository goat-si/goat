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

// errLoginFlightForgotten is returned to leaders and waiters whose in-flight device login was
// cancelled by a concurrent sign-out or account deletion.
var errLoginFlightForgotten = errors.New("login cancelled by sign-out or account deletion")

type deviceLoginFlight struct {
	done chan struct{}
	// Set before done closes.
	res AccountLoginResult
	err error
	// kept: the outcome is final for this code (redeemed, or the service ended the code); others may run again.
	kept      bool
	forgotten bool
	expires   time.Time
	cancel    context.CancelFunc
}

type deviceLoginFlights struct {
	mu sync.Mutex
	m  map[[32]byte]*deviceLoginFlight
}

// deviceLoginKey names one device code of one login service and provider; the code itself is never kept.
func deviceLoginKey(loginURL, provider, code string) [32]byte {
	return sha256.Sum256([]byte(loginURL + "\x00" + provider + "\x00" + code))
}

// acquire returns the flight for key and whether the caller leads it. A finished flight that is not kept is
// replaced by a new one the caller leads.
func (fs *deviceLoginFlights) acquire(key [32]byte, now time.Time) (*deviceLoginFlight, bool) {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	if fs.m == nil {
		fs.m = map[[32]byte]*deviceLoginFlight{}
	}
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

func (fs *deviceLoginFlights) attachCancel(f *deviceLoginFlight, cancel context.CancelFunc) bool {
	fs.mu.Lock()
	if f.forgotten {
		fs.mu.Unlock()
		cancel()
		return false
	}
	f.cancel = cancel
	fs.mu.Unlock()
	return true
}

func (fs *deviceLoginFlights) wasForgotten(f *deviceLoginFlight) bool {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	return f.forgotten
}

func (fs *deviceLoginFlights) finish(f *deviceLoginFlight, res AccountLoginResult, err error, kept bool, now time.Time) {
	// The codes of the call that led are not kept: each waiter gets its own back (completeDeviceOnce).
	res.DeviceCode, res.UserCode, res.VerificationURI = "", "", ""
	fs.mu.Lock()
	if f.forgotten {
		err = errLoginFlightForgotten
		// Keep forgotten flights for deviceLoginMemo so a late callback/poll for the same
		// device code cannot start a new leader and sign the node back in after logout/deletion.
		kept = true
	}
	f.res, f.err, f.kept, f.expires = res, err, kept, now.Add(deviceLoginMemo)
	f.cancel = nil
	close(f.done)
	fs.mu.Unlock()
}

// forget drops every non-forgotten finished outcome and marks + cancels any active in-flight poll
// so neither current waiters nor a late callback for the same device code can re-bind after logout/delete.
func (fs *deviceLoginFlights) forget() {
	fs.mu.Lock()
	var cancels []context.CancelFunc
	for k, f := range fs.m {
		if finished(f) {
			if !f.forgotten {
				delete(fs.m, k)
			}
		} else {
			f.forgotten = true
			if f.cancel != nil {
				cancels = append(cancels, f.cancel)
				f.cancel = nil
			}
		}
	}
	fs.mu.Unlock()
	for _, cancel := range cancels {
		cancel()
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

// completeDeviceOnce runs redeem as the one flight for key, or waits for the running one and returns its outcome.
// A waiter waits until its own deadline (its expiresIn, as its own poll would) and leads a new flight, still bound by
// that deadline (redeem takes it), when the leader stopped without a final outcome (its own deadline ended first).
func (d *Daemon) completeDeviceOnce(ctx context.Context, key [32]byte, pending AccountLoginResult, deadline time.Time,
	redeem func(flightCtx context.Context) (AccountLoginResult, bool, error)) (AccountLoginResult, error) {
	waitCtx, cancel := context.WithDeadline(ctx, deadline)
	defer cancel()
	for {
		f, lead := d.loginFlights.acquire(key, d.now())
		if lead {
			// Cancel flightCtx only on parent cancel or loginFlights.forget() — NOT on the poll
			// deadline, because redeemDeviceCode applies deadline to cl.Wait while still allowing
			// a token returned right after the deadline to finish registering and binding.
			flightCtx, flightCancel := context.WithCancel(ctx)
			if !d.loginFlights.attachCancel(f, flightCancel) {
				d.loginFlights.finish(f, pending, errLoginFlightForgotten, false, d.now())
				return pending, errLoginFlightForgotten
			}
			res, redeemed, err := redeem(flightCtx)
			flightCancel()
			if d.loginFlights.wasForgotten(f) {
				err = errLoginFlightForgotten
			}
			d.loginFlights.finish(f, res, err, keepDeviceLoginOutcome(redeemed, err), d.now())
			return res, err
		}
		select {
		case <-waitCtx.Done():
			return pending, waitCtx.Err()
		case <-f.done:
		}
		if d.loginFlights.wasForgotten(f) {
			return pending, errLoginFlightForgotten
		}
		if !f.kept && waitCtx.Err() == nil && (errors.Is(f.err, context.Canceled) || errors.Is(f.err, context.DeadlineExceeded)) {
			continue
		}
		res := f.res
		res.DeviceCode, res.UserCode, res.VerificationURI = pending.DeviceCode, pending.UserCode, pending.VerificationURI
		res.Interval, res.ExpiresIn, res.ExpiresAt = pending.Interval, pending.ExpiresIn, pending.ExpiresAt
		if f.err == nil {
			res.Account = d.AccountStatus()
			res.EarlyAccess = res.Account.EarlyAccess
		}
		return res, f.err
	}
}
