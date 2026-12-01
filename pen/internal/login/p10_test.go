package login_test

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
)

func TestMultiProviderGitHubDeviceFlowAndAppleSignInWithCanonicalAccount(t *testing.T) {
	s := fake(t)
	ctx := context.Background()
	c := client(s)

	if !login.ValidProvider(login.ProviderGoogle) || !login.ValidProvider(login.ProviderGitHub) || !login.ValidProvider(login.ProviderApple) || login.ValidProvider("mastodon") {
		t.Fatal("ValidProvider returned unexpected result")
	}

	// Apple is rejected on device flow.
	id := newID(t)
	if _, err := c.StartWithProvider(ctx, id, "mac", login.ProviderApple); err == nil {
		t.Fatal("StartWithProvider accepted apple")
	}
	if _, err := c.StartWithProvider(ctx, id, "mac", "unknown"); err == nil {
		t.Fatal("StartWithProvider accepted unknown provider")
	}

	// GitHub device flow carries provider, verificationUriComplete, canonical accountId and account_identities.
	canonical := login.Account{
		AccountID:   "acct_01J9CANONICAL",
		Sub:         "github|424242",
		Email:       "dev@example.com",
		Provider:    login.ProviderGitHub,
		DisplayName: "Alice Dev",
		Identities: []login.AccountIdentity{
			{Provider: login.ProviderGoogle, ProviderSub: "google-1001", Email: "dev@example.com", Verified: true, LinkedAt: 1764000000000},
			{Provider: login.ProviderGitHub, ProviderSub: "424242", Email: "dev@example.com", DisplayName: "alicedev", Verified: true, LinkedAt: 1764500000000},
		},
	}
	st, err := c.StartGitHub(ctx, id, "macbook")
	if err != nil {
		t.Fatalf("StartGitHub: %v", err)
	}
	if st.Provider != login.ProviderGitHub || st.VerificationURIComplete == "" {
		t.Fatalf("unexpected GitHub Start: %+v", st)
	}
	if !s.Approve(st.UserCode, canonical) {
		t.Fatal("Approve GitHub device failed")
	}
	ghTok, err := c.Wait(ctx, id, st)
	if err != nil {
		t.Fatalf("Wait GitHub: %v", err)
	}
	if ghTok.Account.CanonicalAccountID() != "acct_01J9CANONICAL" || len(ghTok.Account.Identities) != 2 {
		t.Fatalf("unexpected GitHub account: %+v", ghTok.Account)
	}
	if ghTok.Assertion.A.AccountID != "acct_01J9CANONICAL" || ghTok.Assertion.A.Provider != login.ProviderGitHub {
		t.Fatalf("unexpected GitHub assertion body: %+v", ghTok.Assertion.A)
	}

	// Apple Sign-In for the SAME canonical accountId.
	idApple := newID(t)
	appleAcct := canonical
	appleAcct.Sub = "apple|001992.abc"
	appleAcct.Provider = login.ProviderApple
	appleAcct.Identities = append(appleAcct.Identities, login.AccountIdentity{
		Provider: login.ProviderApple, ProviderSub: "001992.abc", Email: "dev@example.com", Verified: true,
	})
	s.RegisterAppleToken("apple-id-jwt-token-xyz", appleAcct)

	appleTok, err := c.SignInApple(ctx, idApple, "iphone", "apple-id-jwt-token-xyz", "auth-code-1", "nonce-42")
	if err != nil {
		t.Fatalf("SignInApple: %v", err)
	}
	if appleTok.Account.CanonicalAccountID() != "acct_01J9CANONICAL" || len(appleTok.Account.Identities) != 3 {
		t.Fatalf("unexpected Apple account: %+v", appleTok.Account)
	}
	if appleTok.Assertion.A.Provider != login.ProviderApple || !appleTok.Assertion.ForKeys(idApple.SignPub, idApple.NoisePub) {
		t.Fatalf("unexpected Apple assertion: %+v", appleTok.Assertion.A)
	}

	// Canonical mesh binding accepts BOTH GitHub and Apple assertions for the same canonical accountId.
	binding := login.Binding{LoginURL: s.URL, Key: s.Key(), AccountID: "acct_01J9CANONICAL"}
	if err := ghTok.Assertion.Check(binding, time.Now()); err != nil {
		t.Fatalf("Check GitHub assertion against canonical binding: %v", err)
	}
	if err := appleTok.Assertion.Check(binding, time.Now()); err != nil {
		t.Fatalf("Check Apple assertion against canonical binding: %v", err)
	}

	// P2 #13: Binding without AccountID MUST NOT cross-match Assertion.AccountID against Binding.Sub.
	subOnlyBinding := login.Binding{LoginURL: s.URL, Key: s.Key(), Sub: "acct_01J9CANONICAL"}
	if err := ghTok.Assertion.Check(subOnlyBinding, time.Now()); err == nil {
		t.Fatal("Check cross-matched Assertion.AccountID against Binding.Sub")
	}

	// P2 #13: Provider mismatch with identical Sub MUST be rejected.
	sameSubGoogle := login.Binding{LoginURL: s.URL, Key: s.Key(), Sub: "github|424242", Provider: login.ProviderGoogle}
	if err := ghTok.Assertion.Check(sameSubGoogle, time.Now()); err == nil {
		t.Fatal("Check accepted GitHub assertion against Google sub binding")
	}
	sameSubGitHub := login.Binding{LoginURL: s.URL, Key: s.Key(), Sub: "github|424242", Provider: login.ProviderGitHub}
	if err := ghTok.Assertion.Check(sameSubGitHub, time.Now()); err != nil {
		t.Fatalf("Check matching GitHub sub+provider failed: %v", err)
	}

	// Invalid AccountID format in assertion body rejected by Verify.
	for _, badAcct := range []string{"user@example.com", "-leading", "acct..bad"} {
		badA, err := login.IssueWithAccount(s.Signer(), s.URL, "sub1", "a@example.com", badAcct, login.ProviderGoogle, id.SignPub, id.NoisePub, time.Now())
		if err != nil {
			t.Fatal(err)
		}
		if err := badA.Verify(s.Key()); err == nil {
			t.Fatalf("Verify accepted invalid accountId %q", badAcct)
		}
	}

	// Denied Apple token returns ErrDenied.
	if _, err := c.SignInApple(ctx, idApple, "iphone", "bad-apple-token", "", ""); !errors.Is(err, login.ErrDenied) {
		t.Fatalf("bad Apple token: got %v, want ErrDenied", err)
	}
}

func TestConflict409VariantsUnwrapSentinelsAndExposeMetadata(t *testing.T) {
	ctx := context.Background()
	id := newID(t)

	cases := []struct {
		name      string
		path      string
		payload   map[string]any
		wantErr   error
		wantCode  string
		wantAcct  string
		wantMesh  string
		wantProv  string
		call      func(c *login.Client) error
	}{
		{
			name:     "register mesh_mismatch",
			path:     "/v1/mesh/register",
			payload:  map[string]any{"error": "mesh_mismatch", "message": "already on mesh-1", "existingMeshId": "mesh-1", "existingAccountId": "acct_1"},
			wantErr:  login.ErrOtherMesh,
			wantCode: "mesh_mismatch",
			wantAcct: "acct_1",
			wantMesh: "mesh-1",
			call: func(c *login.Client) error {
				a := fake(t).Issue("1001", "a@example.com", id.SignPub, id.NoisePub, time.Now())
				return c.Register(ctx, id, a, "mesh-2")
			},
		},
		{
			name:     "register assertion_used",
			path:     "/v1/mesh/register",
			payload:  map[string]any{"error": "assertion_used", "message": "already used"},
			wantErr:  login.ErrAssertionUsed,
			wantCode: "assertion_used",
			call: func(c *login.Client) error {
				a := fake(t).Issue("1001", "a@example.com", id.SignPub, id.NoisePub, time.Now())
				return c.Register(ctx, id, a, "mesh-2")
			},
		},
		{
			name:     "apple identity_already_linked",
			path:     "/v1/apple/signin",
			payload:  map[string]any{"error": "identity_already_linked", "existingAccountId": "acct_other", "provider": "apple"},
			wantErr:  login.ErrIdentityAlreadyLinked,
			wantCode: "identity_already_linked",
			wantAcct: "acct_other",
			wantProv: "apple",
			call: func(c *login.Client) error {
				_, err := c.SignInApple(ctx, id, "iphone", "tok", "", "")
				return err
			},
		},
		{
			name:     "poll email_conflict",
			path:     "/v1/device/token",
			payload:  map[string]any{"error": "email_conflict", "existingAccountId": "acct_existing", "provider": "github"},
			wantErr:  login.ErrEmailConflict,
			wantCode: "email_conflict",
			wantAcct: "acct_existing",
			wantProv: "github",
			call: func(c *login.Client) error {
				_, _, err := c.Poll(ctx, id, "devcode")
				return err
			},
		},
		{
			name:     "link identity_already_linked",
			path:     "/v1/account/identities/link",
			payload:  map[string]any{"error": "identity_already_linked", "existingAccountId": "acct_other", "provider": "github"},
			wantErr:  login.ErrIdentityAlreadyLinked,
			wantCode: "identity_already_linked",
			wantAcct: "acct_other",
			wantProv: "github",
			call: func(c *login.Client) error {
				a := fake(t).Issue("1001", "a@example.com", id.SignPub, id.NoisePub, time.Now())
				_, err := c.LinkIdentity(ctx, id, a, login.ProviderGitHub, "gh-tok", "", "")
				return err
			},
		},
		{
			name:     "delete account_deleting",
			path:     "/v1/account",
			payload:  map[string]any{"error": "account_deleting", "existingAccountId": "acct_del"},
			wantErr:  login.ErrAccountDeleting,
			wantCode: "account_deleting",
			wantAcct: "acct_del",
			call: func(c *login.Client) error {
				_, err := c.DeleteAccount(ctx, id, "acct_del", time.Now())
				return err
			},
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path != tc.path {
					t.Errorf("unexpected path %s, want %s", r.URL.Path, tc.path)
				}
				w.Header().Set("Content-Type", "application/json")
				w.WriteHeader(http.StatusConflict)
				json.NewEncoder(w).Encode(tc.payload)
			}))
			defer srv.Close()

			err := tc.call(login.New(srv.URL))
			if !errors.Is(err, tc.wantErr) {
				t.Fatalf("errors.Is(%v, %v) = false", err, tc.wantErr)
			}
			var ce *login.ConflictError
			if !errors.As(err, &ce) {
				t.Fatalf("expected *login.ConflictError, got %T", err)
			}
			if ce.Code != tc.wantCode || ce.ExistingAccountID != tc.wantAcct || ce.ExistingMeshID != tc.wantMesh || ce.Provider != tc.wantProv {
				t.Fatalf("ConflictError = %+v", ce)
			}
		})
	}
}

func TestDeleteAccountSignedAuth403NotFound404And409(t *testing.T) {
	s := fake(t)
	ctx := context.Background()
	id := newID(t)
	stranger := newID(t)
	c := client(s)

	// P1 #2 + P2 #15: Unknown account returns ErrAccountNotFound (404), NEVER Deleted=true.
	if res, err := c.DeleteAccount(ctx, id, "acct_unknown", time.Now()); !errors.Is(err, login.ErrAccountNotFound) || res.Deleted {
		t.Fatalf("unknown account: res=%+v err=%v, want ErrAccountNotFound", res, err)
	}

	// Register id under acct_del_1.
	s.RegisterNode("acct_del_1", "mesh0000000000000000000001", id, "mac")

	// P2 #15: Unauthorized node key gets HTTP 403 Forbidden.
	if _, err := c.DeleteAccount(ctx, stranger, "acct_del_1", time.Now()); err == nil {
		t.Fatal("unauthorized key deleted account")
	} else {
		var he *login.HTTPError
		if !errors.As(err, &he) || he.Status != http.StatusForbidden {
			t.Fatalf("unauthorized delete err = %v, want HTTP 403", err)
		}
	}

	// Mark deleting -> 409 ErrAccountDeleting.
	s.SetAccountDeleting("acct_del_1", true)
	if _, err := c.DeleteAccount(ctx, id, "acct_del_1", time.Now()); !errors.Is(err, login.ErrAccountDeleting) {
		t.Fatalf("while deleting: got %v, want ErrAccountDeleting", err)
	}
	s.SetAccountDeleting("acct_del_1", false)

	// Stale timestamp rejected.
	if _, err := c.DeleteAccount(ctx, id, "acct_del_1", time.Now().Add(-5*time.Minute)); err == nil {
		t.Fatal("stale delete timestamp was accepted")
	}

	// First delete by registered node succeeds (200).
	res, err := c.DeleteAccount(ctx, id, "acct_del_1", time.Now())
	if err != nil {
		t.Fatalf("DeleteAccount: %v", err)
	}
	if !res.Deleted || res.Already || res.AccountID != "acct_del_1" {
		t.Fatalf("unexpected first delete response: %+v", res)
	}

	// P1 #2: Second delete returns ErrAccountNotFound (404), NEVER Deleted=true.
	if res2, err := c.DeleteAccount(ctx, id, "acct_del_1", time.Now()); !errors.Is(err, login.ErrAccountNotFound) || res2.Deleted {
		t.Fatalf("second delete: res=%+v err=%v, want ErrAccountNotFound", res2, err)
	}
}
