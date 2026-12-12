package daemon

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func bootTestNode(t *testing.T, name string, mod func(*Options)) *node {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	st := shortDir(t)
	id := identity(t, st, rs.URL, name)
	if _, err := mesh.Found(st, id, name, 1); err != nil {
		t.Fatal(err)
	}
	if mod == nil {
		mod = func(*Options) {}
	}
	return startWith(t, ctx, rs, st, mod)
}

func makeTestJWT(t *testing.T, claims map[string]any) string {
	t.Helper()
	hdr := base64.RawURLEncoding.EncodeToString([]byte(`{"alg":"EdDSA","typ":"JWT"}`))
	b, err := json.Marshal(claims)
	if err != nil {
		t.Fatal(err)
	}
	payload := base64.RawURLEncoding.EncodeToString(b)
	return hdr + "." + payload + ".sig"
}

func TestSignedOutMarkerBlocksZombieReauthAndEntitlementRefresh(t *testing.T) {
	a := bootTestNode(t, "mac-a", nil)
	f := loginFake(t)
	bindTo(t, a, f, f.Key())

	ent := makeTestJWT(t, map[string]any{
		"accountId":    "acct_signout_1",
		"tier":         "free",
		"relayAllowed": true,
		"exp":          time.Now().Add(time.Hour).Unix(),
	})
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_signout_1",
		Provider:       "google",
		LoginURL:       f.URL,
		EntitlementRaw: []byte(ent),
	})
	if st := a.d.AccountStatus(); !st.SignedIn || !st.Bound {
		t.Fatalf("expected SignedIn=true Bound=true before logout, got %+v", st)
	}

	if _, err := a.d.AccountLogout(); err != nil {
		t.Fatalf("AccountLogout: %v", err)
	}
	st := a.d.AccountStatus()
	if st.SignedIn {
		t.Fatalf("AccountStatus().SignedIn = true after AccountLogout (zombie reauth): %+v", st)
	}
	if _, _, _, ready := a.d.entitlementRefreshTarget(); ready {
		t.Fatal("entitlementRefreshTarget() returned ready=true after AccountLogout")
	}
	if applied := a.d.applyRefreshedEntitlement("acct_signout_1", "https://auth.example.com", ent); applied {
		t.Fatal("applyRefreshedEntitlement() recreated localAcct while signed out")
	}
	if a.d.signedIn() {
		t.Fatal("daemon became signedIn after applyRefreshedEntitlement while signed out")
	}

	// Signing back in clears the signed-out marker.
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_signout_1",
		Provider:       "google",
		LoginURL:       "https://auth.example.com",
		EntitlementRaw: []byte(ent),
	})
	if st2 := a.d.AccountStatus(); !st2.SignedIn {
		t.Fatalf("expected SignedIn=true after re-sign-in, got %+v", st2)
	}
}

func TestAccountRedeemEarlyAccessRefreshesEntitlementWhenOmitted(t *testing.T) {
	var refreshHits atomic.Int32
	refreshedJWT := makeTestJWT(t, map[string]any{
		"accountId":    "acct_redeem_1",
		"tier":         "free",
		"status":       "early_access",
		"relayAllowed": true,
		"exp":          time.Now().Add(time.Hour).Unix(),
	})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/v1/early-access/redeem":
			// Omits inline entitlement JWT!
			_ = json.NewEncoder(w).Encode(map[string]any{
				"redeemed":     true,
				"status":       "early_access",
				"tier":         "free",
				"relayAllowed": true,
			})
		case "/v1/entitlement/refresh":
			refreshHits.Add(1)
			_ = json.NewEncoder(w).Encode(map[string]any{
				"entitlement": refreshedJWT,
			})
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	a := bootTestNode(t, "mac-redeem", nil)
	waitlistJWT := makeTestJWT(t, map[string]any{
		"accountId":    "acct_redeem_1",
		"tier":         "waitlist",
		"status":       "waitlist",
		"relayAllowed": false,
		"exp":          time.Now().Add(time.Hour).Unix(),
	})
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_redeem_1",
		Provider:       "google",
		LoginURL:       srv.URL,
		EntitlementRaw: []byte(waitlistJWT),
	})

	if _, err := a.d.AccountRedeemEarlyAccessCode(context.Background(), "GOAT-ABCD-1234", srv.URL); err != nil {
		t.Fatalf("AccountRedeemEarlyAccessCode: %v", err)
	}
	if refreshHits.Load() < 1 {
		t.Fatal("expected AccountRedeemEarlyAccessCode to call /v1/entitlement/refresh when redeem omits entitlement")
	}
	ea := a.d.AccountStatus().EarlyAccess
	if ea == nil || !ea.RelayAllowed || ea.Tier != "free" {
		t.Fatalf("expected live refreshed EarlyAccess relayAllowed=true tier=free, got %+v", ea)
	}
}

func TestDeleteCascadeClearsIntentAfterRemoteDeleteEvenIfPushFailsAndSetsVouched(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodDelete && r.URL.Path == "/v1/account" {
			w.Header().Set("Content-Type", "application/json")
			_ = json.NewEncoder(w).Encode(map[string]any{"deleted": true})
			return
		}
		http.NotFound(w, r)
	}))
	defer srv.Close()

	a := bootTestNode(t, "mac-del", func(o *Options) {
		o.OnPushRevoke = func(ctx context.Context, accountID string, deviceIDs []string) error {
			return errors.New("push gateway temporarily down")
		}
	})
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:     "acct_del_1",
		Provider:      "google",
		LoginURL:      srv.URL,
		PushDeviceIDs: []string{"push_dev_1"},
	})
	if err := a.st.WriteAtomic("login.json", []byte(`{"url":"https://auth.example.com"}`), 0o600); err != nil {
		t.Fatal(err)
	}
	// Seed a service registration with a paired phone client to verify reg.vouched = reg.gen.
	a.d.svc.mu.Lock()
	if a.d.svc.byName == nil {
		a.d.svc.byName = map[string]*serviceReg{}
	}
	a.d.svc.byName["goat2"] = &serviceReg{
		name:    "goat2",
		gen:     1,
		vouched: 1,
		clients: map[string]serviceClientEntry{"phone_key_1": {ID: "dev_phone_1", NoisePub: "phone_key_1"}},
	}
	a.d.svc.mu.Unlock()

	_, _ = a.d.DeleteAccountCascade(context.Background(), DeleteAccountOptions{
		Confirm:         true,
		ConfirmPhrase:   DeleteAccountConfirmPhrase,
		DisconnectRelay: true,
	})

	// Remote deletion succeeded and local state was wiped: delete_intent.json and login.json MUST be gone.
	if _, hasIntent, _ := a.d.loadDeleteIntent(); hasIntent {
		t.Fatal("stale delete_intent.json remained after RemoteDeleted=true and local wipe")
	}
	if _, err := os.Stat(a.st.Path("login.json")); !os.IsNotExist(err) {
		t.Fatalf("expected login.json removed on account delete, stat err = %v", err)
	}
	if st := a.d.AccountStatus(); st.Deleting || st.SignedIn {
		t.Fatalf("expected Deleting=false SignedIn=false after delete, got %+v", st)
	}
	a.d.svc.mu.Lock()
	reg := a.d.svc.byName["goat2"]
	gen, vouched := reg.gen, reg.vouched
	a.d.svc.mu.Unlock()
	if vouched != gen {
		t.Fatalf("revokeAllServiceClients left vouched=%d != gen=%d (phones would loop on 4401 instead of 4403)", vouched, gen)
	}
}

func TestOwnerLineageTombstonePreservedAndFreshReSignUpClaimsNextGen(t *testing.T) {
	a := bootTestNode(t, "mac-lineage", nil)
	g := a.d.OwnerLineageGuard()
	v := a.d.view()

	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "sub_same_1",
		LineageID:  v.MeshID,
		MeshID:     v.MeshID,
		Generation: 1,
	}); err != nil {
		t.Fatalf("initial claim: %v", err)
	}
	if !g.ForceReleaseOwnerLineage("sub_same_1") {
		t.Fatal("expected ForceReleaseOwnerLineage to release active slot")
	}
	// A-Gate P0-1: ReconcileView MUST still reject gen 1 after tombstone!
	staleView := &mesh.View{
		MeshID:  v.MeshID,
		Account: &mesh.Account{Sub: "sub_same_1"},
	}
	if _, _, err := g.ReconcileView(staleView); !errors.Is(err, ErrStaleOwnerLineageGeneration) {
		t.Fatalf("ReconcileView after tombstone = %v, want ErrStaleOwnerLineageGeneration", err)
	}
	// TombstoneMaxGen exposes maxGen so fresh verified re-sign-up can claim maxGen + 1.
	maxGen, ok := g.TombstoneMaxGen("sub_same_1")
	if !ok || maxGen != 1 {
		t.Fatalf("TombstoneMaxGen = (%d, %v), want (1, true)", maxGen, ok)
	}
	claimed, err := a.d.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "sub_same_1",
		LineageID:  "mesh_new_2",
		MeshID:     "mesh_new_2",
		Generation: maxGen + 1,
	})
	if err != nil || claimed.Generation != 2 {
		t.Fatalf("re-signup claim maxGen+1 failed: claimed=%+v err=%v", claimed, err)
	}
}

func TestLoginFlightsForgetCancelsActiveFlight(t *testing.T) {
	var flights deviceLoginFlights
	key := deviceLoginKey("https://auth.example.com", "google", "dev_cancel_1")
	started := make(chan struct{})
	canceled := make(chan struct{})

	if err := flights.noteStart("dev_cancel_1", flights.fenceNow(), time.Now().Add(time.Minute), time.Now()); err != nil {
		t.Fatal(err)
	}
	f, lead, err := flights.acquire(key, loginStartKey("dev_cancel_1"), time.Now())
	if err != nil || !lead {
		t.Fatalf("expected leader: %v", err)
	}
	flightCtx, cancel := context.WithCancel(context.Background())
	flights.attachCancel(f, cancel)
	go func() {
		close(started)
		<-flightCtx.Done()
		close(canceled)
	}()
	<-started
	flights.forget()

	select {
	case <-canceled:
	case <-time.After(time.Second):
		t.Fatal("flights.forget() did not cancel active in-flight login")
	}
}

func TestOnboardingLoginFlightForgetStopsWaitersAndPreAttachCancel(t *testing.T) {
	// 1. forget() racing between acquire() and attachCancel() cancels immediately.
	var flights deviceLoginFlights
	key1 := deviceLoginKey("https://auth.example.com", "google", "dev_race_attach")
	if err := flights.noteStart("dev_race_attach", flights.fenceNow(), time.Now().Add(time.Minute), time.Now()); err != nil {
		t.Fatal(err)
	}
	f, lead, err := flights.acquire(key1, loginStartKey("dev_race_attach"), time.Now())
	if err != nil || !lead {
		t.Fatalf("expected leader: %v", err)
	}
	flights.forget()
	ctx1, cancel1 := context.WithCancel(context.Background())
	if flights.attachCancel(f, cancel1) {
		t.Fatal("attachCancel must return false when flight was already forgotten")
	}
	if ctx1.Err() == nil {
		t.Fatal("expected context to be canceled immediately on forgotten attachCancel")
	}

	// 2. Concurrent waiter on completeDeviceOnce does NOT restart redeem after forget().
	a := bootTestNode(t, "mac-flight-waiter", nil)
	key2 := deviceLoginKey("https://auth.example.com", "google", "dev_waiter_stop")
	start2 := loginStartKey("dev_waiter_stop")
	if err := a.d.loginFlights.noteStart("dev_waiter_stop", a.d.loginFlights.fenceNow(), time.Now().Add(time.Minute), time.Now()); err != nil {
		t.Fatal(err)
	}
	var redeemCalls atomic.Int32
	leaderEntered := make(chan struct{})
	leaderDone := make(chan error, 1)
	waiterDone := make(chan error, 1)
	deadline := time.Now().Add(5 * time.Second)
	redeemFn := func(flightCtx context.Context) (AccountLoginResult, bool, error) {
		if redeemCalls.Add(1) == 1 {
			close(leaderEntered)
		}
		<-flightCtx.Done()
		return AccountLoginResult{}, false, flightCtx.Err()
	}
	go func() {
		_, err := a.d.completeDeviceOnce(context.Background(), key2, start2, AccountLoginResult{}, deadline, redeemFn)
		leaderDone <- err
	}()
	<-leaderEntered
	waiterStarted := make(chan struct{})
	go func() {
		close(waiterStarted)
		_, err := a.d.completeDeviceOnce(context.Background(), key2, start2, AccountLoginResult{}, deadline, redeemFn)
		waiterDone <- err
	}()
	<-waiterStarted
	a.d.loginFlights.forget()

	if err := <-leaderDone; !errors.Is(err, errLoginFlightForgotten) {
		t.Fatalf("leader err = %v, want errLoginFlightForgotten", err)
	}
	if err := <-waiterDone; !errors.Is(err, errLoginFlightForgotten) {
		t.Fatalf("waiter err = %v, want errLoginFlightForgotten", err)
	}
	if got := redeemCalls.Load(); got != 1 {
		t.Fatalf("redeem called %d times, want 1 (waiter must not restart forgotten flight)", got)
	}

	// 3. A late completeDeviceOnce for the SAME device code (e.g. OAuth callback arriving after logout)
	// must NOT become a new leader: the fence refuses its code (#5558) and it returns errLoginFlightForgotten.
	if _, err := a.d.completeDeviceOnce(context.Background(), key2, start2, AccountLoginResult{}, deadline, redeemFn); !errors.Is(err, errLoginFlightForgotten) {
		t.Fatalf("late caller err = %v, want errLoginFlightForgotten", err)
	}
	if got := redeemCalls.Load(); got != 1 {
		t.Fatalf("redeem called %d times after late caller, want 1", got)
	}

	// 4. setLocalAccountState with a cancelled flight context refuses under acctSave without clearing account-signed-out.
	a.d.setSignedOutMarker(true)
	canceledCtx, cancelFn := context.WithCancel(context.Background())
	cancelFn()
	if err := a.d.setLocalAccountState(canceledCtx, &LocalAccountState{AccountID: "acct_late_bind"}); !errors.Is(err, errLoginFlightForgotten) {
		t.Fatalf("setLocalAccountState(canceledCtx) = %v, want errLoginFlightForgotten", err)
	}
	if !a.d.isSignedOutMarker() || a.d.AccountStatus().SignedIn {
		t.Fatalf("cancelled login flight must not clear signed-out marker or bind account: status=%+v", a.d.AccountStatus())
	}
}

func TestOnboardingDeleteWithAccountIDAndEmptyLoginURLKeepsIntentAndBlocksWipe(t *testing.T) {
	a := bootTestNode(t, "mac-del-no-url", nil)
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_no_url_1",
		Provider:       "google",
		EntitlementRaw: []byte("hdr.eyJhY2NvdW50SWQiOiJhY2N0X25vX3VybF8xIn0.sig"),
		// LoginURL intentionally empty on a remotely entitled account!
	})
	res, err := a.d.DeleteAccountCascade(context.Background(), DeleteAccountOptions{
		Confirm:       true,
		ConfirmPhrase: DeleteAccountConfirmPhrase,
	})
	if err == nil || res.Completed || res.Deleted {
		t.Fatalf("expected blocked deletion without login URL, got res=%+v err=%v", res, err)
	}
	intent, hasIntent, loadErr := a.d.loadDeleteIntent()
	if loadErr != nil || !hasIntent || intent == nil || intent.RemoteDeleted {
		t.Fatalf("delete_intent.json must stay with RemoteDeleted=false, got has=%v intent=%+v err=%v", hasIntent, intent, loadErr)
	}
	if a.d.AccountStatus().AccountID != "acct_no_url_1" {
		t.Fatal("local account state must stay preserved for retry when remote deletion was blocked")
	}
}
