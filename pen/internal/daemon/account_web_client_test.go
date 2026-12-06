package daemon

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestSameAccountBrowserAssertionAdmittedWithAccountVerifiedHeader(t *testing.T) {
	fx := newClientFixture(t)
	lf := loginFake(t)
	bindTo(t, fx.a, lf, lf.Key())

	browser := phone(t)
	assertion := lf.Issue(testSub, "owner@trygoat.ai", browser.SignPub, browser.NoisePub, time.Now())

	payload := goatService()
	payload.Assertion = assertion
	sec, err := dialAs(fx.ctx, fx.rs, browser, fx.a, payload)
	if err != nil {
		t.Fatalf("same-account browser assertion dial failed: %v", err)
	}
	if err := echo(fx.ctx, sec, "live-threads"); err != nil {
		t.Fatalf("echo over account-verified browser stream: %v", err)
	}

	wantID := webAccountClientID(browser.NoisePub)
	want := `{"v":1,"mesh":"` + fx.a.ls(t).MeshID + `","self":"` + fx.a.d.NodeID() + `","client":{"id":"` + wantID +
		`","noisePub":"` + noiseText(browser) + `","accountVerified":true},"stream":"goat2"}`
	if j := <-fx.prog.identities; string(j) != want {
		t.Fatalf("identity line\n got %s\nwant %s", j, want)
	}

	// Updating the paired-phones list must NOT drop an active account-verified browser session.
	otherPhone := phone(t)
	fx.h.setList(t, 1, otherPhone)
	if err := echo(fx.ctx, sec, "still-alive"); err != nil {
		t.Fatalf("account-verified session dropped after phone list update: %v", err)
	}

	// Unbinding the mesh account closes active account-verified browser sessions with 4401.
	var r map[string]any
	if err := Call(fx.a.st, Request{Op: "account-unbind"}, &r); err != nil {
		t.Fatalf("unbind mesh account: %v", err)
	}
	if code := closedWith(fx.ctx, sec); code != wire.CodeNotAdmitted {
		t.Fatalf("after unbind, browser session closed with %d, want 4401", code)
	}
}

func TestSameAccountBrowserAssertionRejectsInvalidClaimsAndUnboundHosts(t *testing.T) {
	fx := newClientFixture(t)
	lf := loginFake(t)
	browser := phone(t)

	// 1. Unbound host rejects even a well-formed assertion (4401).
	unboundPayload := goatService()
	unboundPayload.Assertion = lf.Issue(testSub, "owner@trygoat.ai", browser.SignPub, browser.NoisePub, time.Now())
	if _, err := dialAs(fx.ctx, fx.rs, browser, fx.a, unboundPayload); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("unbound host: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// Bind host with a dedicated Ed25519 login key and canonical AccountID.
	loginPub, loginPriv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	loginKey := login.Key{Kid: login.Kid(loginPub), Pub: ident.B64.EncodeToString(loginPub)}
	var r map[string]any
	acct := &mesh.Account{
		LoginURL:  lf.URL,
		LoginKey:  mesh.LoginKey(loginKey),
		Sub:       testSub,
		AccountID: "acct_01JTESTCANONICAL00000001",
		Provider:  login.ProviderGoogle,
	}
	if err := Call(fx.a.st, Request{Op: "login-bind", Account: acct}, &r); err != nil {
		t.Fatalf("bind with accountId: %v", err)
	}

	// Helper to issue a canonical-accountId assertion using the given Ed25519 private key.
	issueWithAcct := func(priv ed25519.PrivateKey, sub, accountID string, signPub, noisePub []byte, now time.Time) *login.Assertion {
		t.Helper()
		a, err := login.IssueWithAccount(priv, lf.URL, sub, "owner@trygoat.ai", accountID, login.ProviderGoogle, signPub, noisePub, now)
		if err != nil {
			t.Fatal(err)
		}
		return a
	}

	// 2. Valid canonical AccountID assertion succeeds even if Sub differs from legacy Sub.
	validAcctAssertion := issueWithAcct(loginPriv, "sub-other", acct.AccountID, browser.SignPub, browser.NoisePub, time.Now())
	pOK := goatService()
	pOK.Assertion = validAcctAssertion
	secOK, err := dialAs(fx.ctx, fx.rs, browser, fx.a, pOK)
	if err != nil {
		t.Fatalf("valid canonical AccountID assertion failed: %v", err)
	}
	secOK.Close(wire.CodeNormal)
	<-fx.prog.identities

	// 3. Wrong accountId -> 4401.
	pWrongAcct := goatService()
	pWrongAcct.Assertion = issueWithAcct(loginPriv, testSub, "acct_01JOTHERACCOUNT000000000", browser.SignPub, browser.NoisePub, time.Now())
	if _, err := dialAs(fx.ctx, fx.rs, browser, fx.a, pWrongAcct); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("wrong account: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 4. Wrong noisePub (assertion bound to another key) -> 4401.
	someoneElse := phone(t)
	pWrongNoise := goatService()
	pWrongNoise.Assertion = issueWithAcct(loginPriv, testSub, acct.AccountID, browser.SignPub, someoneElse.NoisePub, time.Now())
	if _, err := dialAs(fx.ctx, fx.rs, browser, fx.a, pWrongNoise); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("wrong noisePub: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 5. Bad signature (signed by rogue Ed25519 key) -> 4401.
	_, roguePriv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pBadSig := goatService()
	pBadSig.Assertion = issueWithAcct(roguePriv, testSub, acct.AccountID, browser.SignPub, browser.NoisePub, time.Now())
	if _, err := dialAs(fx.ctx, fx.rs, browser, fx.a, pBadSig); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("bad signature: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 6. Corrupted signature bytes under valid kid -> 4401.
	corruptRaw, err := json.Marshal(validAcctAssertion)
	if err != nil {
		t.Fatal(err)
	}
	var corrupt login.Assertion
	if err := json.Unmarshal(corruptRaw, &corrupt); err != nil {
		t.Fatal(err)
	}
	corrupt.Sig[0] ^= 0xff
	pCorruptSig := goatService()
	pCorruptSig.Assertion = &corrupt
	if _, err := dialAs(fx.ctx, fx.rs, browser, fx.a, pCorruptSig); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("corrupted signature: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 7. Expired assertion -> 4401.
	pExpired := goatService()
	pExpired.Assertion = issueWithAcct(loginPriv, testSub, acct.AccountID, browser.SignPub, browser.NoisePub, time.Now().Add(-2*time.Hour))
	if _, err := dialAs(fx.ctx, fx.rs, browser, fx.a, pExpired); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("expired assertion: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 8. Revoked member key cannot re-enter via browser assertion -> 4401.
	b := joiner(t, fx.ctx, fx.rs, fx.a.invite(t, time.Minute), "revoked-peer")
	if err := Call(fx.a.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(b.id.SignPub)}, &r); err != nil {
		t.Fatalf("revoke member: %v", err)
	}
	pRevoked := goatService()
	pRevoked.Assertion = issueWithAcct(loginPriv, testSub, acct.AccountID, b.id.SignPub, b.id.NoisePub, time.Now())
	if _, err := dialAs(fx.ctx, fx.rs, b.id, fx.a, pRevoked); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("revoked member key: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// Ensure session.EncodePayload accepts assertion payload cleanly under 2048B.
	if _, err := session.EncodePayload(pOK); err != nil {
		t.Fatalf("EncodePayload with assertion failed: %v", err)
	}
}
