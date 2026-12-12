package daemon

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// #5558: a sign-in whose device code was started before a sign-out (or an account deletion) must never start a login
// flight after it, whenever its account.login.complete reaches Pen: the host's 15 s call may time out with the request
// still unread, the app's own poll may keep running, and Pen may restart in between.

type fenceRig struct {
	t     *testing.T
	ctx   context.Context
	st    *state.Store
	n     *node
	f     *logintest.Server
	url   string
	polls atomic.Int64
	// hold, when set, keeps /v1/device/start waiting until it is closed; entered says a start arrived.
	hold    atomic.Pointer[chan struct{}]
	entered chan struct{}
}

func newFenceRig(t *testing.T, ctx context.Context) *fenceRig {
	t.Helper()
	rs := relaytest.NewUnstarted()
	rs.Start()
	t.Cleanup(rs.Close)
	st := shortDir(t)
	id := identity(t, st, rs.URL, "pc1")
	if _, err := mesh.Found(st, id, "pc1", 1); err != nil {
		t.Fatal(err)
	}
	r := &fenceRig{t: t, ctx: ctx, st: st, f: logintest.New(), entered: make(chan struct{}, 4)}
	r.f.MinPoll = 0
	r.f.Interval = 1
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		switch req.URL.Path {
		case "/v1/device/token":
			r.polls.Add(1)
		case "/v1/device/start":
			if hold := r.hold.Load(); hold != nil {
				r.entered <- struct{}{}
				<-*hold
			}
		}
		r.f.ServeHTTP(w, req)
	}))
	t.Cleanup(srv.Close)
	// The fake serves through the counter under the counter's address (its assertions name the URL it is reached at).
	r.f.URL = srv.URL
	r.url = srv.URL
	r.n = startDaemonNoWait(t, ctx, Options{Store: st, ZeroRelayAnonymous: true})
	return r
}

func (r *fenceRig) start() AccountLoginResult {
	r.t.Helper()
	var s AccountLoginResult
	if err := Call(r.st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: r.url}, &s); err != nil {
		r.t.Fatalf("account.login: %v", err)
	}
	if s.DeviceCode == "" {
		r.t.Fatalf("account.login returned no device code: %+v", s)
	}
	return s
}

func (r *fenceRig) approve(s AccountLoginResult) {
	r.t.Helper()
	if !r.f.Approve(s.UserCode, googleAcct) {
		r.t.Fatalf("approve %q failed", s.UserCode)
	}
}

func (r *fenceRig) complete(s AccountLoginResult) (AccountLoginResult, error) {
	var res AccountLoginResult
	err := Call(r.st, Request{
		Op:         "account.login.complete",
		Provider:   login.ProviderGoogle,
		LoginURL:   r.url,
		DeviceCode: s.DeviceCode,
		UserCode:   s.UserCode,
		Interval:   1,
		ExpiresIn:  20,
	}, &res)
	return res, err
}

func (r *fenceRig) logout() {
	r.t.Helper()
	var out AccountLogoutResult
	if err := Call(r.st, Request{Op: "account.logout"}, &out); err != nil || !out.SignedOut {
		r.t.Fatalf("account.logout: %+v %v", out, err)
	}
}

func (r *fenceRig) restart() {
	r.t.Helper()
	stopNode(r.t, r.n)
	r.n = startDaemonNoWait(r.t, r.ctx, Options{Store: r.st, ZeroRelayAnonymous: true})
}

// refused checks a completion was refused as cancelled without asking the login service for the token.
func (r *fenceRig) refused(s AccountLoginResult, what string) {
	r.t.Helper()
	before := r.polls.Load()
	res, err := r.complete(s)
	if err == nil || !strings.Contains(err.Error(), errLoginFlightForgotten.Error()) {
		r.t.Fatalf("%s: completion = %+v, %v; want %q", what, res.Account, err, errLoginFlightForgotten)
	}
	if polls := r.polls.Load() - before; polls != 0 {
		r.t.Fatalf("%s: %d /v1/device/token polls; a fenced code must not start a login flight", what, polls)
	}
	if st := r.n.d.AccountStatus(); st.SignedIn || st.Bound {
		r.t.Fatalf("%s: signed in after the fence: %+v", what, st)
	}
}

func (r *fenceRig) signsIn(s AccountLoginResult, what string) {
	r.t.Helper()
	res, err := r.complete(s)
	if err != nil || !res.Account.Bound || res.Account.AccountID != googleAcct.AccountID {
		r.t.Fatalf("%s: completion = %+v, %v; want signed in", what, res.Account, err)
	}
}

func fenceCtx(t *testing.T) context.Context {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	t.Cleanup(cancel)
	return ctx
}

func TestDeviceLoginFenceRefusesACodeStartedBeforeSignOut(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	s := r.start()
	r.approve(s) // the person finished in the browser; the completion is still on its way to Pen
	r.logout()
	r.refused(s, "completion read after the sign-out")
}

func TestDeviceLoginFenceRefusesACodeThisDaemonDidNotStart(t *testing.T) {
	ctx := fenceCtx(t)
	r := newFenceRig(t, ctx)
	st, err := login.New(r.url).StartWithProvider(ctx, r.n.d.id, "pc1", login.ProviderGoogle)
	if err != nil {
		t.Fatal(err)
	}
	s := AccountLoginResult{DeviceCode: st.DeviceCode, UserCode: st.UserCode}
	r.approve(s)
	r.refused(s, "a code this daemon never started")
}

func TestDeviceLoginFenceSurvivesARestart(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	s := r.start()
	r.logout()
	r.restart()
	r.approve(s)
	r.refused(s, "completion after sign-out and restart")
}

func TestDeviceLoginFenceUnreadableStartsFailClosed(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	s := r.start()
	stopNode(t, r.n)
	if err := os.WriteFile(r.st.Path("login-starts.json"), []byte("{not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	r.n = startDaemonNoWait(t, r.ctx, Options{Store: r.st, ZeroRelayAnonymous: true})
	r.approve(s)
	r.refused(s, "completion with an unreadable started-code list")
}

func TestDeviceLoginFenceRefusesAStartThatSpannedASignOut(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	hold := make(chan struct{})
	r.hold.Store(&hold)
	type started struct {
		res AccountLoginResult
		err error
	}
	done := make(chan started, 1)
	go func() {
		var s started
		s.err = Call(r.st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: r.url}, &s.res)
		done <- s
	}()
	<-r.entered
	r.logout()
	r.hold.Store(nil)
	close(hold)
	got := <-done
	if got.err == nil {
		// A start that still handed out its code must never complete.
		r.approve(got.res)
		r.refused(got.res, "a code started across a sign-out")
	} else if !strings.Contains(got.err.Error(), errLoginFlightForgotten.Error()) {
		t.Fatalf("start across a sign-out: %v", got.err)
	}
}

// account.login with wait starts and completes in one call: a sign-out during its start ends it too.
func TestDeviceLoginFenceEndsAWaitingLoginWhoseStartSpannedASignOut(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	r.f.AutoApprove = &googleAcct
	hold := make(chan struct{})
	r.hold.Store(&hold)
	done := make(chan error, 1)
	go func() {
		var res AccountLoginResult
		done <- Call(r.st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: r.url, Wait: true}, &res)
	}()
	<-r.entered
	r.logout()
	r.hold.Store(nil)
	close(hold)
	if err := <-done; err == nil || !strings.Contains(err.Error(), errLoginFlightForgotten.Error()) {
		t.Fatalf("waiting login across a sign-out: %v", err)
	}
	if polls := r.polls.Load(); polls != 0 {
		t.Fatalf("%d /v1/device/token polls after the sign-out", polls)
	}
	if st := r.n.d.AccountStatus(); st.SignedIn || st.Bound {
		t.Fatalf("signed in after the sign-out: %+v", st)
	}
}

func TestDeviceLoginFenceRefusesACodeStartedBeforeAccountDeletion(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	s := r.start()
	var res DeleteAccountResult
	if err := Call(r.st, Request{Op: "account.delete", DeleteAccount: &DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}}, &res); err != nil {
		t.Fatalf("account.delete: %v", err)
	}
	r.approve(s)
	r.refused(s, "completion after account deletion")
}

// The fence ends sign-ins started before a sign-out, never later ones or a restart alone.
func TestDeviceLoginFenceKeepsLaterSignInsAndRestarts(t *testing.T) {
	r := newFenceRig(t, fenceCtx(t))
	r.logout()
	s := r.start()
	r.restart() // Pen restarts while the person signs in
	r.approve(s)
	r.signsIn(s, "a code started after the sign-out, completed after a restart")
	// The app's long poll after the callback's poll redeemed the code gets the same outcome.
	r.signsIn(s, "a second completion of the redeemed code")
}

// A fence the disk refuses is reported (the sign-out returns it) and still holds in this process.
func TestDeviceLoginFenceWriteFailureIsReportedAndStillFences(t *testing.T) {
	if runtime.GOOS == "windows" || os.Geteuid() == 0 {
		t.Skip("needs a folder this user cannot write")
	}
	st := shortDir(t)
	var fs deviceLoginFlights
	fs.loadStarts(st, time.Now(), t.Logf)
	now := time.Now()
	if err := fs.noteStart("dev_disk", fs.fenceNow(), now.Add(time.Minute), now); err != nil {
		t.Fatal(err)
	}
	stale := fs.fenceNow()
	if err := os.Chmod(st.Dir, 0o500); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.Chmod(st.Dir, 0o700) })
	if err := fs.forget(); err == nil {
		t.Fatal("forget did not report a fence it could not write")
	}
	if _, _, err := fs.acquire(deviceLoginKey("http://login", login.ProviderGoogle, "dev_disk"), loginStartKey("dev_disk"), now); !errors.Is(err, errLoginFlightForgotten) {
		t.Fatalf("a code from before the fence got a flight: %v", err)
	}
	if err := fs.noteStart("dev_late", stale, now.Add(time.Minute), now); !errors.Is(err, errLoginFlightForgotten) {
		t.Fatalf("a start that spanned the fence was kept: %v", err)
	}
}
