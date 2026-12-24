package daemon

import (
	"cmp"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"slices"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// The login service hands a device code's token out once and answers every later poll with 410, which the client
// reads as login.ErrExpired. The desktop host can ask this daemon to finish one code several times at once: the
// app's long poll, the poll the loopback OAuth callback starts, and a new long poll after the host's own call timed
// out while this daemon still polled (#4131). Every such call joins one flight per code, and the flight's outcome
// is kept for the code's lifetime, so no caller ever polls a code this daemon already redeemed.
//
// A sign-out or account deletion fences every sign-in started before it (#5558). The host's own locks cannot: its
// call times out after 15 s while Pen may read the request later, the app's poll keeps running, and Pen may restart.
// So a code completes only when this daemon started it (account.login) since the last fence: the started codes are
// kept, hashed, in loginStartsFile, which every fence empties before anything else of the sign-out happens.

const (
	// deviceLoginMemo is how long a finished flight's outcome is kept: the service's device code lifetime.
	deviceLoginMemo = 10 * time.Minute
	// deviceLoginFlightCap bounds the codes kept at once; the oldest finished one goes first.
	deviceLoginFlightCap = 16
	// loginStartsFile lists the codes this daemon started since the last fence: sha256 digests and expiries only.
	loginStartsFile = "login-starts.json"
	// loginStartCap bounds the started codes kept at once; the one expiring first goes first.
	loginStartCap = 64
	// loginStartGrace keeps a started code a little past the service's lifetime for it.
	loginStartGrace = time.Minute
	// loginStartDefaultLife is a code's lifetime when the service names none (as the completion assumes).
	loginStartDefaultLife = 600 * time.Second
)

// errLoginFlightForgotten is returned to leaders and waiters whose in-flight device login was
// cancelled by a concurrent sign-out or account deletion, and to a completion whose code was started before one (or
// not by this daemon).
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
	// fence counts this process's fences (forget). started holds the codes this daemon started since the last fence,
	// by loginStartKey, with their expiry; st (nil in tests without state) persists them in loginStartsFile.
	fence   uint64
	started map[[32]byte]time.Time
	// resets marks the started codes whose sign-in is a fleet reset (login.IntentFleetReset); the others are ordinary.
	resets map[[32]byte]bool
	st     *state.Store
}

// deviceLoginKey names one device code of one login service and provider; the code itself is never kept.
func deviceLoginKey(loginURL, provider, code string) [32]byte {
	return sha256.Sum256([]byte(loginURL + "\x00" + provider + "\x00" + code))
}

// loginStartKey names one started device code for the fence: the code alone (trimmed), so the login URL or provider
// spelling a completion uses cannot make it look unknown.
func loginStartKey(code string) [32]byte {
	return sha256.Sum256([]byte("goat2-pen-login-start\x00" + code))
}

type loginStartsWire struct {
	Codes []loginStartWire `json:"codes"`
}

type loginStartWire struct {
	Key       string `json:"key"`
	ExpiresAt int64  `json:"expiresAtMs"`
	// Intent is login.IntentFleetReset, or absent for an ordinary sign-in.
	Intent string `json:"intent,omitempty"`
}

// loadStarts reads the codes started before this process (a restart in the middle of a sign-in). A missing file means
// none; an unreadable one is reported and also means none, so those codes fail closed and the person starts again.
func (fs *deviceLoginFlights) loadStarts(st *state.Store, now time.Time, logf func(string, ...any)) {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	fs.st = st
	fs.started = map[[32]byte]time.Time{}
	fs.resets = map[[32]byte]bool{}
	if st == nil {
		return
	}
	var w loginStartsWire
	if _, err := st.ReadJSON(loginStartsFile, &w); err != nil {
		logf("%s unreadable, sign-ins started before this restart cannot finish: %v", loginStartsFile, err)
		return
	}
	for _, c := range w.Codes {
		raw, err := hex.DecodeString(c.Key)
		if err != nil || len(raw) != sha256.Size {
			continue
		}
		if at := time.UnixMilli(c.ExpiresAt); now.Before(at) && len(fs.started) < loginStartCap {
			fs.started[[32]byte(raw)] = at
			if c.Intent == login.IntentFleetReset {
				fs.resets[[32]byte(raw)] = true
			}
		}
	}
}

// fenceNow is the fence a sign-in reads before it asks the login service for a code (noteStart).
func (fs *deviceLoginFlights) fenceNow() uint64 {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	return fs.fence
}

// noteStart records a code this daemon started under fence (read before the service was asked), expiring at
// expires. A fence since then ends the sign-in: errLoginFlightForgotten, nothing recorded. A failed write is returned
// with the code recorded in memory: it completes in this process, and after a restart it fails closed.
func (fs *deviceLoginFlights) noteStart(code string, fence uint64, expires, now time.Time) error {
	return fs.noteStartFor(code, login.IntentLogin, fence, expires, now)
}

// intentOf is what the started code start signs in for, "" when it was not started here since the last fence.
func (fs *deviceLoginFlights) intentOf(start [32]byte) string {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	switch _, ok := fs.started[start]; {
	case !ok:
		return ""
	case fs.resets[start]:
		return login.IntentFleetReset
	}
	return login.IntentLogin
}

// noteStartFor is noteStart for a sign-in with intent.
func (fs *deviceLoginFlights) noteStartFor(code, intent string, fence uint64, expires, now time.Time) error {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	if fence != fs.fence {
		return errLoginFlightForgotten
	}
	if fs.started == nil {
		fs.started = map[[32]byte]time.Time{}
	}
	for k, at := range fs.started {
		if !now.Before(at) {
			delete(fs.started, k)
			delete(fs.resets, k)
		}
	}
	for len(fs.started) >= loginStartCap {
		var first [32]byte
		var at time.Time
		for k, exp := range fs.started {
			if at.IsZero() || exp.Before(at) {
				first, at = k, exp
			}
		}
		delete(fs.started, first)
		delete(fs.resets, first)
	}
	if fs.resets == nil {
		fs.resets = map[[32]byte]bool{}
	}
	delete(fs.resets, loginStartKey(code))
	if intent == login.IntentFleetReset {
		fs.resets[loginStartKey(code)] = true
	}
	fs.started[loginStartKey(code)] = expires
	return fs.persistStartsLocked()
}

func (fs *deviceLoginFlights) persistStartsLocked() error {
	if fs.st == nil {
		return nil
	}
	w := loginStartsWire{Codes: make([]loginStartWire, 0, len(fs.started))}
	for k, at := range fs.started {
		c := loginStartWire{Key: hex.EncodeToString(k[:]), ExpiresAt: at.UnixMilli()}
		if fs.resets[k] {
			c.Intent = login.IntentFleetReset
		}
		w.Codes = append(w.Codes, c)
	}
	slices.SortFunc(w.Codes, func(a, b loginStartWire) int { return cmp.Compare(a.ExpiresAt, b.ExpiresAt) })
	return fs.st.WriteJSON(loginStartsFile, w, 0o600)
}

// acquire returns the flight for key and whether the caller leads it. A finished flight that is not kept is
// replaced by a new one the caller leads. A code this daemon did not start since the last fence gets no flight
// (errLoginFlightForgotten); checked in the same hold forget takes, so no completion passes it and then starts its
// flight after a fence.
func (fs *deviceLoginFlights) acquire(key, start [32]byte, now time.Time) (*deviceLoginFlight, bool, error) {
	fs.mu.Lock()
	defer fs.mu.Unlock()
	if at, ok := fs.started[start]; !ok || !now.Before(at) {
		return nil, false, errLoginFlightForgotten
	}
	if fs.m == nil {
		fs.m = map[[32]byte]*deviceLoginFlight{}
	}
	for k, f := range fs.m {
		if finished(f) && (!f.kept || !now.Before(f.expires)) {
			delete(fs.m, k)
		}
	}
	if f := fs.m[key]; f != nil {
		return f, false, nil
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
	return f, true, nil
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

// forget is the fence of a sign-out or account deletion: it ends every code started so far (on disk first, so a
// restart keeps the fence), drops every non-forgotten finished outcome, and marks and cancels any active in-flight poll
// so neither current waiters nor a late callback for the same device code can re-bind after logout/delete. The fence
// holds in this process whatever the disk says; an error means it may not hold after a restart.
func (fs *deviceLoginFlights) forget() error {
	fs.mu.Lock()
	fs.fence++
	clear(fs.started)
	clear(fs.resets)
	var persistErr error
	if fs.st != nil {
		if err := fs.persistStartsLocked(); err != nil {
			// An empty list could not be written: no list at all fences the same.
			if rmErr := os.Remove(fs.st.Path(loginStartsFile)); rmErr != nil && !errors.Is(rmErr, os.ErrNotExist) {
				persistErr = fmt.Errorf("%s: %w", loginStartsFile, errors.Join(err, rmErr))
			}
		}
	}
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
	return persistErr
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
func (d *Daemon) completeDeviceOnce(ctx context.Context, key, start [32]byte, pending AccountLoginResult, deadline time.Time,
	redeem func(flightCtx context.Context) (AccountLoginResult, bool, error)) (AccountLoginResult, error) {
	waitCtx, cancel := context.WithDeadline(ctx, deadline)
	defer cancel()
	for {
		f, lead, err := d.loginFlights.acquire(key, start, d.now())
		if err != nil {
			return pending, err
		}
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
