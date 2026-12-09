package daemon

import (
	"context"
	"crypto/rand"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// #4131: after the Google OAuth callback the desktop host asks Pen to finish one device code twice: the app's
// long poll (POST /api/account/login/complete, interval 2) and the poll the loopback callback starts
// (account_oauth_handoff.rs spawn_pen_login_completion, interval 1). Once the host's 180 s call gives up the app
// sends another one while Pen still polls. The login service hands the token out once and answers every later
// poll with 410, which the client reads as "the sign-in code expired". These tests model that sequence.

func newDeviceLoginRig(t *testing.T, ctx context.Context, name string) (*node, *logintest.Server, AccountLoginResult) {
	t.Helper()
	rs := relaytest.NewUnstarted()
	rs.Start()
	t.Cleanup(rs.Close)
	st := shortDir(t)
	id := identity(t, st, rs.URL, name)
	if _, err := mesh.Found(st, id, name, 1); err != nil {
		t.Fatal(err)
	}
	f := loginFake(t)
	f.Interval = 1
	n := startDaemonNoWait(t, ctx, Options{Store: st, ZeroRelayAnonymous: true})
	var startRes AccountLoginResult
	if err := Call(st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: f.URL}, &startRes); err != nil {
		t.Fatalf("account.login: %v", err)
	}
	if startRes.DeviceCode == "" || startRes.UserCode == "" {
		t.Fatalf("account.login returned no device flow: %+v", startRes)
	}
	return n, f, startRes
}

// completeReq is one account.login.complete the host sends: the app's long poll or the callback's.
func completeReq(f *logintest.Server, s AccountLoginResult, interval, expiresIn int) Request {
	return Request{
		Op:         "account.login.complete",
		Provider:   login.ProviderGoogle,
		LoginURL:   f.URL,
		DeviceCode: s.DeviceCode,
		UserCode:   s.UserCode,
		Interval:   interval,
		ExpiresIn:  expiresIn,
	}
}

type completeOutcome struct {
	res AccountLoginResult
	err error
}

// completeBoth runs the app's long poll, approves the sign-in (the person finished OAuth in the browser) and then
// runs the callback's poll, both against the same device code, and returns both outcomes.
func completeBoth(t *testing.T, n *node, f *logintest.Server, s AccountLoginResult, acct login.Account) [2]completeOutcome {
	t.Helper()
	var out [2]completeOutcome
	var wg sync.WaitGroup
	call := func(i int, req Request) {
		defer wg.Done()
		out[i].err = Call(n.st, req, &out[i].res)
	}
	wg.Add(2)
	go call(0, completeReq(f, s, 2, 600)) // the app's /api/account/login/complete long poll
	if !f.Approve(s.UserCode, acct) {
		t.Fatalf("approve %q failed", s.UserCode)
	}
	go call(1, completeReq(f, s, 1, 120)) // spawn_pen_login_completion after the callback
	wg.Wait()
	return out
}

var googleAcct = login.Account{AccountID: "acct_4131", Sub: "google-sub-4131", Email: "pc1@example.com", Provider: login.ProviderGoogle}

func TestDeviceLoginConcurrentCompletionsShareOneRedemption(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	n, f, s := newDeviceLoginRig(t, ctx, "pc1")

	for i, o := range completeBoth(t, n, f, s, googleAcct) {
		if o.err != nil {
			t.Fatalf("completion %d failed: %v", i, o.err)
		}
		if !o.res.Account.Bound || o.res.Account.AccountID != googleAcct.AccountID {
			t.Fatalf("completion %d: account not bound: %+v", i, o.res.Account)
		}
	}
	if st := n.d.AccountStatus(); !st.Bound || st.AccountID != googleAcct.AccountID {
		t.Fatalf("daemon account after sign-in = %+v", st)
	}
}

func TestDeviceLoginCompletionAfterRedeemedReturnsSameOutcome(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	n, f, s := newDeviceLoginRig(t, ctx, "pc1")
	if !f.Approve(s.UserCode, googleAcct) {
		t.Fatal("approve failed")
	}
	var first AccountLoginResult
	if err := Call(n.st, completeReq(f, s, 1, 120), &first); err != nil {
		t.Fatalf("first completion: %v", err)
	}
	// The app's next long poll after the callback's poll already redeemed the code.
	var again AccountLoginResult
	if err := Call(n.st, completeReq(f, s, 2, 600), &again); err != nil {
		t.Fatalf("completion after the code was redeemed: %v", err)
	}
	if !again.Account.Bound || again.Account.AccountID != googleAcct.AccountID {
		t.Fatalf("late completion account = %+v", again.Account)
	}
}

// The second machine of an account whose first machine registered another mesh in the race between
// /v1/device/token (mesh: null) and /v1/mesh/register: the redemption that took the token fails at
// register, and every caller must see that failure, never "the sign-in code expired".
func TestDeviceLoginConcurrentCompletionsShareTheRealFailure(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	n, f, s := newDeviceLoginRig(t, ctx, "pc1")
	other, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	f.OmitOfferedMesh = true
	f.RegisterNode(googleAcct.AccountID, "mesh_of_the_first_mac_000", other, "mac")

	for i, o := range completeBoth(t, n, f, s, googleAcct) {
		if o.err == nil {
			t.Fatalf("completion %d succeeded, want the register conflict", i)
		}
		if strings.Contains(o.err.Error(), login.ErrExpired.Error()) {
			t.Fatalf("completion %d reported %q; the code was redeemed by this daemon and failed at register", i, o.err)
		}
		if !strings.Contains(o.err.Error(), login.ErrOtherMesh.Error()) {
			t.Fatalf("completion %d error = %v, want %v", i, o.err, login.ErrOtherMesh)
		}
	}
}

// When /v1/device/token offers another mesh for this account and this node is an unbound solo mesh,
// concurrent completions share the single auto-join outcome (never "the sign-in code expired").
func TestDeviceLoginConcurrentCompletionsShareAutoJoinOutcome(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	n, f, s := newDeviceLoginRig(t, ctx, "pc1")
	other, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	f.RegisterNode(googleAcct.AccountID, "mesh_of_the_first_mac_000", other, "mac")

	for i, o := range completeBoth(t, n, f, s, googleAcct) {
		if o.err != nil {
			t.Fatalf("completion %d failed: %v", i, o.err)
		}
		if o.res.MeshJoin == nil || o.res.MeshJoin.State != "waiting_for_online_member" {
			t.Fatalf("completion %d meshJoin = %+v, want waiting_for_online_member", i, o.res.MeshJoin)
		}
	}
}
