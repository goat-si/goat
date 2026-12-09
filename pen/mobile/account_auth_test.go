package mobile

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestDeriveChannelEpochRoomKeyIsolation(t *testing.T) {
	base := make([]byte, 32)
	if _, err := rand.Read(base); err != nil {
		t.Fatal(err)
	}
	acct := "acct_channel_iso_01"

	origChannel := state.Channel
	t.Cleanup(func() { state.Channel = origChannel })

	state.Channel = ""
	relEpoch1, err := DeriveChannelEpochRoomKey(acct, base, 1)
	if err != nil {
		t.Fatalf("release epoch 1: %v", err)
	}
	relEpoch2, err := DeriveChannelEpochRoomKey(acct, base, 2)
	if err != nil {
		t.Fatalf("release epoch 2: %v", err)
	}

	state.Channel = "dev"
	devEpoch1, err := DeriveChannelEpochRoomKey(acct, base, 1)
	if err != nil {
		t.Fatalf("dev epoch 1: %v", err)
	}

	if bytes.Equal(relEpoch1, devEpoch1) {
		t.Fatalf("channel isolation broken: dev and release derived identical room keys")
	}
	if bytes.Equal(relEpoch1, relEpoch2) {
		t.Fatalf("epoch isolation broken: epoch 1 and epoch 2 derived identical room keys")
	}
	if bytes.Equal(deriveAccountRoomTag(acct, relEpoch1), deriveAccountRoomTag(acct, devEpoch1)) {
		t.Fatalf("channel isolation broken: dev and release derived identical room tags")
	}
	if _, err := DeriveChannelEpochRoomKey(acct, base, 0); err == nil {
		t.Fatalf("expected epoch=0 to be rejected")
	}
}

func TestPublishPresenceWithMetaBoundsAndValidation(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()

	phoneA, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	phoneB, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	nodeIdent, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	baseKey := make([]byte, 32)
	if _, err := rand.Read(baseKey); err != nil {
		t.Fatal(err)
	}
	accountID := "acct_meta_01"
	entTok := testAccountRoomEntitlement(t, rs, accountID)

	lisA := newTestRoomListener()
	subA, err := SubscribeChannelAccountRoom(phoneA, accountID, baseKey, 1, rs.URL, entTok, lisA)
	if err != nil {
		t.Fatal(err)
	}
	defer subA.Stop()
	lisA.waitState(t, "connected")

	lisB := newTestRoomListener()
	subB, err := SubscribeChannelAccountRoom(phoneB, accountID, baseKey, 1, rs.URL, entTok, lisB)
	if err != nil {
		t.Fatal(err)
	}
	defer subB.Stop()
	lisB.waitState(t, "connected")

	// Reject malformed and oversized metadata fail-closed.
	if err := subA.PublishPresenceWithMeta(nodeIdent.NodeID(), "mac", true, rs.URL, "[1,2,3]"); err == nil {
		t.Fatalf("expected non-object metaJSON to be rejected")
	}
	oversized := `{"pad":"` + strings.Repeat("a", accountRoomMaxMetaBytes+10) + `"}`
	if err := subA.PublishPresenceWithMeta(nodeIdent.NodeID(), "mac", true, rs.URL, oversized); err == nil {
		t.Fatalf("expected oversized metaJSON to be rejected")
	}

	validMeta := `{"v":1,"channel":"release","meshId":"mesh_01","noisePub":"` + ident.B64.EncodeToString(nodeIdent.NoisePub) + `","relays":["` + rs.URL + `"]}`
	if err := subA.PublishPresenceWithMeta(nodeIdent.NodeID(), "studio-mac", true, rs.URL, validMeta); err != nil {
		t.Fatalf("PublishPresenceWithMeta valid: %v", err)
	}

	select {
	case snapJSON := <-lisB.presence:
		var snap presenceSnapshotOut
		if err := json.Unmarshal([]byte(snapJSON), &snap); err != nil {
			t.Fatalf("unmarshal snapshot: %v", err)
		}
		if len(snap.Nodes) != 1 || snap.Nodes[0].MetaJSON != validMeta {
			t.Fatalf("unexpected presence snapshot: %+v", snap)
		}
	case <-time.After(5 * time.Second):
		t.Fatalf("timed out waiting for presence with metaJSON")
	}
}

func makeSignedTestLoginToken(
	t *testing.T,
	loginPriv ed25519.PrivateKey,
	loginPub ed25519.PublicKey,
	phone *Identity,
	loginURL string,
	accountID string,
	iat, exp time.Time,
) (keysJSON string, tokenJSON string) {
	t.Helper()
	kid := login.Kid(loginPub)
	key := login.Key{Kid: kid, Pub: ident.B64.EncodeToString(loginPub)}
	a, err := login.IssueWithAccount(
		loginPriv,
		loginURL,
		"google-sub-1",
		"alice@example.com",
		accountID,
		login.ProviderGoogle,
		phone.id.SignPub,
		phone.id.NoisePub,
		iat,
	)
	if err != nil {
		t.Fatal(err)
	}
	_ = exp
	desktop, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	tok := login.Token{
		Assertion: a,
		Account: login.Account{
			AccountID:   accountID,
			Sub:         "google-sub-1",
			Email:       "alice@example.com",
			DisplayName: "Alice",
			Provider:    login.ProviderGoogle,
		},
		LoginKey: key,
		Mesh: &login.OfferedMesh{
			MeshID: "mesh_alice_01",
			Members: []login.OfferedMember{{
				NodeID:   desktop.NodeID(),
				SignPub:  ident.B64.EncodeToString(desktop.SignPub),
				NoisePub: ident.B64.EncodeToString(desktop.NoisePub),
				Name:     "Alice Mac",
			}},
		},
		Entitlement: "eyJhbGciOiJFZERTQSJ9.eyJzZWNyZXQiOiJqd3QifQ.sig",
	}
	kb, _ := json.Marshal(map[string]any{"keys": []login.Key{key}})
	tb, _ := json.Marshal(tok)
	return string(kb), string(tb)
}

func TestVerifyLoginTokenAnchoringAndExpiry(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	otherPhone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	roguePub, roguePriv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Unix(1_770_000_000, 0)
	loginURL := "https://auth.trygoat.ai"

	keysJSON, tokJSON := makeSignedTestLoginToken(t, priv, pub, phone, loginURL, "acct_alice_01", now.Add(-10*time.Second), now.Add(5*time.Minute))

	// 1. Valid anchored token succeeds and redacts entitlement/assertion bytes.
	summaryJSON, err := VerifyLoginToken(phone, loginURL, "google", keysJSON, tokJSON, now.Unix())
	if err != nil {
		t.Fatalf("VerifyLoginToken valid: %v", err)
	}
	if strings.Contains(summaryJSON, "eyJhbGci") || strings.Contains(summaryJSON, "sig") {
		t.Fatalf("VerifyLoginToken leaked raw token/sig: %s", summaryJSON)
	}
	var sum verifiedMobileTokenSummary
	if err := json.Unmarshal([]byte(summaryJSON), &sum); err != nil {
		t.Fatalf("unmarshal summary: %v", err)
	}
	if sum.AccountID != "acct_alice_01" || sum.MeshID != "mesh_alice_01" || len(sum.Members) != 1 {
		t.Fatalf("unexpected summary: %+v", sum)
	}

	// 2. Self-asserted rogue LoginKey NOT in /v1/keys fails closed (auth_key_untrusted).
	_, rogueTokJSON := makeSignedTestLoginToken(t, roguePriv, roguePub, phone, loginURL, "acct_alice_01", now.Add(-10*time.Second), now.Add(5*time.Minute))
	if _, err := VerifyLoginToken(phone, loginURL, "google", keysJSON, rogueTokJSON, now.Unix()); err == nil || err.Error() != ErrCodeAuthKeyUntrusted {
		t.Fatalf("expected auth_key_untrusted for unanchored key, got %v", err)
	}

	// 3. Expired assertion fails closed (auth_expired).
	if _, err := VerifyLoginToken(phone, loginURL, "google", keysJSON, tokJSON, now.Add(20*time.Minute).Unix()); err == nil || err.Error() != ErrCodeAuthExpired {
		t.Fatalf("expected auth_expired, got %v", err)
	}

	// 4. Token bound to another phone identity fails closed (auth_invalid_token).
	if _, err := VerifyLoginToken(otherPhone, loginURL, "google", keysJSON, tokJSON, now.Unix()); err == nil || err.Error() != ErrCodeAuthInvalidToken {
		t.Fatalf("expected auth_invalid_token for mismatched phone identity, got %v", err)
	}
}

func TestSignDeviceProofs(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	norm := NormalizePenDeviceName("Jun's iPhone 17")
	if norm != "juns-iphone-17" {
		t.Fatalf("NormalizePenDeviceName = %q, want %q", norm, "juns-iphone-17")
	}
	startProof, err := SignDeviceStartProof(phone, norm)
	if err != nil || startProof == "" {
		t.Fatalf("SignDeviceStartProof: %v", err)
	}
	sig, err := ident.B64.DecodeString(startProof)
	if err != nil || !ed25519.Verify(phone.id.SignPub, login.StartMessage(phone.id.SignPub, phone.id.NoisePub, norm), sig) {
		t.Fatalf("SignDeviceStartProof signature failed verification")
	}

	pollProof, err := SignDevicePollProof(phone, "devcode123")
	if err != nil || pollProof == "" {
		t.Fatalf("SignDevicePollProof: %v", err)
	}
	psig, err := ident.B64.DecodeString(pollProof)
	if err != nil || !ed25519.Verify(phone.id.SignPub, login.PollMessage("devcode123"), psig) {
		t.Fatalf("SignDevicePollProof signature failed verification")
	}
}
