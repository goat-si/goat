package daemon

import (
	"context"
	"errors"
	"net/http"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

type resetFixture struct {
	ctx  context.Context
	rs   *relaytest.Server
	f    *logintest.Server
	acct login.Account
	old  *node // the account's machine, about to be replaced
	n    *node // the new one
}

func newResetFixture(t *testing.T, name string) *resetFixture {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	t.Cleanup(cancel)
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	f := loginFake(t)
	f.Interval, f.FleetReset = 1, true
	x := &resetFixture{ctx: ctx, rs: rs, f: f, acct: recoveryAccount(name)}
	f.AutoApprove = &x.acct
	x.old = founder(t, ctx, rs, "old-laptop", nil)
	if _, err := x.old.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatal(err)
	}
	x.n = founderWith(t, ctx, rs, "new-laptop", fastJoin)
	return x
}

// begin starts a fleet reset sign-in on the new machine; the fake approves it at once.
func (x *resetFixture) begin(t *testing.T) FleetResetRequest {
	t.Helper()
	res, err := x.n.d.AccountLoginFor(x.ctx, login.ProviderGoogle, x.f.URL, login.IntentFleetReset)
	if err != nil || res.Intent != login.IntentFleetReset {
		t.Fatalf("start: intent %q, %v", res.Intent, err)
	}
	return FleetResetRequest{Provider: login.ProviderGoogle, LoginURL: x.f.URL, ConfirmPhrase: login.FleetResetConfirmPhrase,
		Start: login.Start{DeviceCode: res.DeviceCode, Interval: 1, ExpiresIn: 30}}
}

func (x *resetFixture) registered() string {
	m, _ := x.f.Registry(x.acct.AccountID)
	return m
}

func (x *resetFixture) wantReset(t *testing.T, res AccountLoginResult, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
	v := x.n.d.view()
	if !res.Account.SignedIn || !res.Account.Bound || res.Account.AccountID != x.acct.AccountID || v.Account == nil || x.registered() != v.MeshID {
		t.Fatalf("after the reset: %+v, registered %s, mesh %s", res.Account, x.registered(), v.MeshID)
	}
	if x.n.d.acctJoin.held != nil || x.n.d.loadFleetResetPending() != nil || x.n.d.joiningOut.Load() != 0 {
		t.Fatal("the finished reset left its sign-in, its record or the join mark behind")
	}
}

func wantCode(t *testing.T, err error, code string) {
	t.Helper()
	if err == nil || errorCode(err) != code {
		t.Fatalf("err = %v (code %q), want %s", err, errorCode(err), code)
	}
}

func TestFleetResetMakesThisMeshTheAccountsAndTheOldMachineLearnsIt(t *testing.T) {
	x := newResetFixture(t, "reset-ok")
	c := joiner(t, x.ctx, x.rs, x.n.invite(t, time.Minute), "third") // a fleet of several machines is kept whole
	members := len(x.n.ls(t).Members)
	req := x.begin(t)
	ctl := Request{Op: "account.fleet.reset.complete", Provider: req.Provider, LoginURL: req.LoginURL, DeviceCode: req.Start.DeviceCode, Interval: 1, ExpiresIn: 30, ConfirmPhrase: req.ConfirmPhrase}
	remote := ctl
	remote.Caller = "remote"
	var res AccountLoginResult
	if err := Call(x.n.st, remote, &res); err == nil || !strings.Contains(err.Error(), ErrRemoteSelfLockoutBlocked.Error()) {
		t.Fatalf("a remote caller: %v", err)
	}
	err := Call(x.n.st, ctl, &res)
	x.wantReset(t, res, err)
	if len(x.n.ls(t).Members) != members {
		t.Fatalf("members %d, want %d", len(x.n.ls(t).Members), members)
	}
	waitUntil(t, 10*time.Second, "the other member to hear of the binding", func() bool { return c.d.view().Account != nil })
	again, err := x.n.d.FleetResetComplete(x.ctx, req)
	x.wantReset(t, again, err)
	if x.f.FleetResets() != 1 {
		t.Fatalf("%d resets", x.f.FleetResets())
	}
	if _, err := x.old.d.refreshAccountEntitlement(x.ctx, login.New(x.f.URL), x.acct.AccountID); err == nil {
		t.Fatal("the old machine still refreshes")
	}
	if d := x.old.d.AccountStatus().FleetResetDisplaced; d == nil || d.ActorNodeName != "new-laptop" || d.DisplacedAtMs == 0 {
		t.Fatalf("the old machine shows %+v", d)
	}
}

func TestFleetResetAndSignInNeverFinishEachOther(t *testing.T) {
	x := newResetFixture(t, "reset-intent")
	req := x.begin(t)
	bad := req
	bad.ConfirmPhrase = "reset fleet"
	_, err := x.n.d.FleetResetComplete(x.ctx, bad)
	wantCode(t, err, codeFleetResetBlocked)
	if _, err := x.n.d.AccountLoginCompleteDevice(x.ctx, login.ProviderGoogle, x.f.URL, req.Start); err == nil {
		t.Fatal("a reset sign-in signed in")
	}
	// The intent holds across a restart.
	var fs deviceLoginFlights
	fs.loadStarts(x.n.st, time.Now(), t.Logf)
	if got := fs.intentOf(loginStartKey(req.Start.DeviceCode)); got != login.IntentFleetReset {
		t.Fatalf("after a restart the code is for %q", got)
	}
	plain, err := x.n.d.AccountLogin(x.ctx, login.ProviderGoogle, x.f.URL)
	if err != nil || plain.Intent != "" {
		t.Fatalf("an ordinary start: %q, %v", plain.Intent, err)
	}
	swap := req
	swap.Start.DeviceCode = plain.DeviceCode
	_, err = x.n.d.FleetResetComplete(x.ctx, swap)
	wantCode(t, err, login.FleetResetIntentRequired)
	var any map[string]any
	if err := Call(x.n.st, Request{Op: "account.login", LoginURL: x.f.URL, Intent: login.IntentFleetReset, Wait: true}, &any); err == nil {
		t.Fatal("a reset sign-in can be waited for")
	}
	if x.f.FleetResets() != 0 {
		t.Fatal("something was reset")
	}
	// Both refusals came before the code was redeemed, so it still works.
	res, err := x.n.d.FleetResetComplete(x.ctx, req)
	x.wantReset(t, res, err)
}

func TestARecoveryCodeIsAskedForWithoutANewSignIn(t *testing.T) {
	x := newResetFixture(t, "reset-code")
	x.f.RecoveryCode = "right"
	req := x.begin(t)
	_, err := x.n.d.FleetResetComplete(x.ctx, req)
	wantCode(t, err, login.FleetResetRecoveryCodeRequired)
	req.RecoveryCode = "wrong"
	_, err = x.n.d.FleetResetComplete(x.ctx, req)
	wantCode(t, err, login.FleetResetInvalidRecoveryCode)
	if x.n.d.view().Account != nil || x.n.d.joiningOut.Load() != 0 {
		t.Fatal("a refused reset changed this machine")
	}
	req.RecoveryCode = "right"
	res, err := x.n.d.FleetResetComplete(x.ctx, req)
	x.wantReset(t, res, err)
}

func TestASignOutOrDeletionDuringTheResetCallIsNotUndone(t *testing.T) {
	for name, during := range map[string]func(d *Daemon){
		"sign-out": func(d *Daemon) { d.AccountLogout() },
		"deletion": func(d *Daemon) { d.beginAccountDeletion() },
	} {
		t.Run(name, func(t *testing.T) {
			x := newResetFixture(t, "reset-during-"+name)
			x.f.OnFleetReset = func() { during(x.n.d) }
			if _, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t)); err == nil {
				t.Fatal("the reset went on")
			}
			if st := x.n.d.AccountStatus(); st.SignedIn || st.Bound || x.n.d.loadFleetResetPending() != nil {
				t.Fatalf("signedIn %v, bound %v, record %v", st.SignedIn, st.Bound, x.n.d.loadFleetResetPending())
			}
			if name != "sign-out" {
				return
			}
			x.f.OnFleetReset = nil
			if x.registered() != x.n.d.view().MeshID {
				t.Fatal("setup: the service did not act")
			}
			res, err := x.n.d.AccountLoginComplete(x.ctx, login.ProviderGoogle, x.f.URL)
			x.wantReset(t, res, err) // the service had done it: an ordinary sign-in binds
		})
	}
}

func TestARecordTheSyncBringsStopsTheResetBeforeTheServiceIsAsked(t *testing.T) {
	defer func() { afterFleetResetSync = nil }()
	t.Run("a binding to another account", func(t *testing.T) {
		x := newResetFixture(t, "reset-foreign")
		other := &mesh.Account{LoginURL: x.f.URL, LoginKey: mesh.LoginKey{Kid: x.f.Key().Kid, Pub: x.f.Key().Pub}, Sub: "somebody-else", AccountID: "acct_other", Provider: login.ProviderGoogle}
		afterFleetResetSync = func() {
			if _, err := x.n.d.mesh().Append(x.n.id, mesh.TypeAccount, time.Now().UnixMilli(), mesh.Fields{Bind: other}); err != nil {
				t.Error(err)
			}
		}
		_, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
		wantCode(t, err, codeFleetResetBlocked)
		if x.f.FleetResets() != 0 || x.n.d.view().Account.AccountID != "acct_other" {
			t.Fatalf("%d resets, binding %+v", x.f.FleetResets(), x.n.d.view().Account)
		}
	})
	t.Run("a revoke of this machine", func(t *testing.T) {
		x := newResetFixture(t, "reset-revoked")
		c := joiner(t, x.ctx, x.rs, x.n.invite(t, time.Minute), "third")
		afterFleetResetSync = func() {
			if _, err := c.d.mesh().Append(c.id, mesh.TypeRevoke, time.Now().UnixMilli(), mesh.Fields{Subjects: []string{ident.B64.EncodeToString(x.n.id.SignPub)}}); err != nil {
				t.Error(err)
			}
			if _, err := x.n.d.mesh().Merge(c.d.mesh().Records()); err != nil {
				t.Error(err)
			}
		}
		_, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
		wantCode(t, err, codeFleetResetBlocked)
		if x.f.FleetResets() != 0 {
			t.Fatal("the service was asked")
		}
	})
}

func TestABindThatFailsAfterTheResetIsFinishedByTheSameSignIn(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root writes anywhere")
	}
	x := newResetFixture(t, "reset-bind")
	req := x.begin(t)
	x.f.OnFleetReset = func() { os.Chmod(x.n.st.Dir, 0o500) }
	_, err := x.n.d.FleetResetComplete(x.ctx, req)
	os.Chmod(x.n.st.Dir, 0o700)
	wantCode(t, err, codeFleetResetBindPending)
	if x.registered() != x.n.d.view().MeshID {
		t.Fatal("the service did not act")
	}
	x.f.OnFleetReset = nil
	res, err := x.n.d.FleetResetComplete(x.ctx, req)
	x.wantReset(t, res, err)
	if x.f.FleetResets() != 1 {
		t.Fatalf("%d resets", x.f.FleetResets())
	}
}

func TestALostResetAnswerIsFinishedByANewResetSignIn(t *testing.T) {
	x := newResetFixture(t, "reset-lost")
	x.f.LoseFleetResetAnswer.Store(true)
	_, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	wantCode(t, err, codeFleetResetAnswerLost)
	x.f.LoseFleetResetAnswer.Store(false)
	res, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	x.wantReset(t, res, err)
	if x.f.FleetResets() != 1 {
		t.Fatalf("%d resets: the second sign-in displaced somebody again", x.f.FleetResets())
	}
}

func TestAResetThatCouldNotRegisterThisMachineIsFinishedByAnOrdinarySignIn(t *testing.T) {
	x := newResetFixture(t, "reset-unregistered")
	stale, err := x.n.d.AccountLogin(x.ctx, login.ProviderGoogle, x.f.URL)
	if err != nil {
		t.Fatal(err)
	}
	x.f.FleetResetUnregistered.Store(true)
	_, err = x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	wantCode(t, err, login.FleetResetApplied)
	// The same answer from this machine's own look at the list, when a new reset sign-in finds the mesh but not itself.
	_, err = x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	wantCode(t, err, login.FleetResetApplied)
	if x.f.FleetResets() != 1 || x.n.d.view().Account != nil {
		t.Fatalf("%d resets, binding %+v", x.f.FleetResets(), x.n.d.view().Account)
	}
	// A sign-in from before the reset leads nowhere.
	_, err = x.n.d.AccountLoginCompleteDevice(x.ctx, login.ProviderGoogle, x.f.URL, login.Start{DeviceCode: stale.DeviceCode, Interval: 1, ExpiresIn: 30})
	if !errors.Is(err, login.ErrFleetResetSuperseded) || !errors.Is(err, login.ErrExpired) {
		t.Fatalf("a sign-in from before the reset: %v", err)
	}
	res, err := x.n.d.AccountLoginComplete(x.ctx, login.ProviderGoogle, x.f.URL)
	x.wantReset(t, res, err)
}

func TestAFleetResetOfAnAccountWithoutAFleetRegistersThisOne(t *testing.T) {
	x := newResetFixture(t, "reset-none")
	x.f.Reset(x.acct.AccountID)
	res, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	x.wantReset(t, res, err)
}

func TestAWaitingSignInCannotReplaceTheMeshAResetKept(t *testing.T) {
	x := newResetFixture(t, "reset-waiting")
	unlockMesh(t, x.old)
	stop(t, x.old)
	res, err := x.n.d.AccountLoginComplete(x.ctx, login.ProviderGoogle, x.f.URL)
	if err != nil || res.MeshJoin == nil || res.MeshJoin.State != "waiting_for_online_member" || !res.MeshJoin.FleetResetSupported {
		t.Fatalf("meshJoin %+v, %v", res.MeshJoin, err)
	}
	kept := x.n.d.view().MeshID
	done, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	x.wantReset(t, done, err)
	start(t, x.ctx, x.rs, x.old.st, nil) // the old machine comes back
	// discipline-allow: test-fixed-sleep the quiet window of a negative check: the returned machine may not replace the kept mesh
	time.Sleep(500 * time.Millisecond)
	if got := x.n.d.view().MeshID; got != kept {
		t.Fatalf("mesh %s replaced the kept %s", got, kept)
	}
}

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestTheDisplacedNoticeIsAboutThisAccountAndMeshAndEndsWithASignIn(t *testing.T) {
	x := newResetFixture(t, "displaced")
	d, acct := x.old.d, x.acct.AccountID
	cl := login.New(x.f.URL)
	x.f.Displace(acct, d.NodeID(), "new\x1b[31m-laptop", time.UnixMilli(1_800_000_000_000))
	if _, err := d.refreshAccountEntitlement(x.ctx, cl, acct); err == nil {
		t.Fatal("refreshed")
	}
	got := d.AccountStatus().FleetResetDisplaced
	if got == nil || got.DisplacedAtMs != 1_800_000_000_000 || got.ActorNodeName != "new[31m-laptop" {
		t.Fatalf("status shows %+v", got)
	}
	d.displaced.rec = nil
	d.loadFleetDisplaced() // a restart
	if d.AccountStatus().FleetResetDisplaced == nil {
		t.Fatal("the notice did not survive a restart")
	}
	if d.fleetDisplaced("acct_other", d.view().MeshID) != nil || d.fleetDisplaced(acct, "another-mesh") != nil {
		t.Fatal("the notice is shown for another account or mesh")
	}
	// The answer to a refresh sent before a sign-in settled the matter changes nothing.
	late := login.New(x.f.URL)
	late.HTTP = &http.Client{Transport: roundTrip(func(r *http.Request) (*http.Response, error) {
		d.clearFleetDisplaced()
		return http.DefaultTransport.RoundTrip(r)
	})}
	var gone *login.DisplacedError
	if _, err := d.refreshAccountEntitlement(x.ctx, late, acct); !errors.As(err, &gone) {
		t.Fatalf("err = %v", err)
	}
	if d.AccountStatus().FleetResetDisplaced != nil {
		t.Fatal("a late answer brought the notice back")
	}
	// Any refresh that works ends it, whatever the token.
	d.refreshAccountEntitlement(x.ctx, cl, acct)
	if d.AccountStatus().FleetResetDisplaced == nil {
		t.Fatal("setup: no notice")
	}
	x.f.RegisterNode(acct, "", x.old.id, "old-laptop")
	x.f.SetRefreshEntitlement(func(string, string) (string, int64) { return "tok", 0 })
	if _, err := d.refreshAccountEntitlement(x.ctx, cl, acct); err != nil {
		t.Fatal(err)
	}
	if d.AccountStatus().FleetResetDisplaced != nil {
		t.Fatal("the notice outlived a refresh that worked")
	}
	if _, err := os.Stat(d.st.Path(fleetDisplacedFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("the file is still there: %v", err)
	}
}

// A person closes the confirmation page and starts over. The first sign-in's poll goes on, and holds up neither the
// second start nor a leave. A confirmation between two requests is not lost.
func TestAResetSignInNobodyConfirmsHoldsUpNothing(t *testing.T) {
	x := newResetFixture(t, "reset-abandoned")
	x.n.d.opt.FleetResetConfirmWait = 100 * time.Millisecond
	x.f.AutoApprove = nil
	abandoned := x.begin(t)
	for range 2 {
		_, err := x.n.d.FleetResetComplete(x.ctx, abandoned)
		wantCode(t, err, codeFleetResetWaiting)
	}
	if x.n.d.fleetResets.running.Load() || x.n.d.joiningOut.Load() != 0 {
		t.Fatal("an unconfirmed sign-in counts as a running reset")
	}
	start, err := x.n.d.AccountLoginFor(x.ctx, login.ProviderGoogle, x.f.URL, login.IntentFleetReset)
	if err != nil {
		t.Fatal(err)
	}
	req := abandoned
	req.Start.DeviceCode = start.DeviceCode
	_, err = x.n.d.FleetResetComplete(x.ctx, req)
	wantCode(t, err, codeFleetResetWaiting)
	if !x.f.Approve(start.UserCode, x.acct) {
		t.Fatal("not approved")
	}
	var res AccountLoginResult
	waitUntil(t, 20*time.Second, "the confirmed reset", func() bool {
		res, err = x.n.d.FleetResetComplete(x.ctx, req)
		return errorCode(err) != codeFleetResetWaiting
	})
	x.wantReset(t, res, err)
	if x.f.FleetResets() != 1 {
		t.Fatalf("%d resets", x.f.FleetResets())
	}
}

func TestAResetWithoutAnAccountIDOrDuringALeaveIsNeverAskedFor(t *testing.T) {
	x := newResetFixture(t, "reset-never")
	x.n.d.leaving.Store(true)
	_, err := x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	wantCode(t, err, codeFleetResetBlocked)
	x.n.d.leaving.Store(false)
	x.f.AutoApprove = &login.Account{Sub: x.acct.Sub, Email: x.acct.Email, Provider: login.ProviderGoogle}
	_, err = x.n.d.FleetResetComplete(x.ctx, x.begin(t))
	wantCode(t, err, codeFleetResetBlocked)
	if x.f.FleetResets() != 0 || x.n.d.view().Account != nil {
		t.Fatalf("%d resets, binding %+v", x.f.FleetResets(), x.n.d.view().Account)
	}
}

// The person leaves the confirmation page open, signs in normally instead, and confirms the old page afterwards.
func TestAnOldResetConfirmedLateDoesNotEndANewerSignIn(t *testing.T) {
	x := newResetFixture(t, "reset-late")
	x.n.d.opt.FleetResetConfirmWait = 100 * time.Millisecond
	x.f.AutoApprove = nil
	start, err := x.n.d.AccountLoginFor(x.ctx, login.ProviderGoogle, x.f.URL, login.IntentFleetReset)
	if err != nil {
		t.Fatal(err)
	}
	req := FleetResetRequest{Provider: login.ProviderGoogle, LoginURL: x.f.URL, ConfirmPhrase: login.FleetResetConfirmPhrase,
		Start: login.Start{DeviceCode: start.DeviceCode, Interval: 1, ExpiresIn: 30}}
	_, err = x.n.d.FleetResetComplete(x.ctx, req)
	wantCode(t, err, codeFleetResetWaiting)
	x.f.AutoApprove = &x.acct
	res, err := x.n.d.AccountLoginComplete(x.ctx, login.ProviderGoogle, x.f.URL)
	if err != nil {
		t.Fatal(err)
	}
	waitForPendingApproval(t, x.n.d, res.MeshJoin, 10*time.Second, "the new machine")
	if !x.f.Approve(start.UserCode, x.acct) {
		t.Fatal("not approved")
	}
	waitUntil(t, 20*time.Second, "the late confirmation", func() bool {
		_, err = x.n.d.FleetResetComplete(x.ctx, req)
		return errorCode(err) != codeFleetResetWaiting
	})
	wantCode(t, err, codeFleetResetSignIn)
	if st := x.n.d.AccountStatus().MeshJoin; st == nil || st.State != "pending_approval" || x.f.FleetResets() != 0 {
		t.Fatalf("meshJoin %+v after %d resets", st, x.f.FleetResets())
	}
}
