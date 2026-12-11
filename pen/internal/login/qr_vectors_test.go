package login_test

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
)

func seqBytes(start byte, n int) []byte {
	b := make([]byte, n)
	for i := range b {
		b[i] = start + byte(i)
	}
	return b
}

func sha256Hex(b []byte) string {
	sum := sha256.Sum256(b)
	return hex.EncodeToString(sum[:])
}

func TestQRTranscriptGoldenVectors(t *testing.T) {
	// Deterministic fixed seed/key bytes shared across Go, Rust, and TS golden vector tests:
	//   approverSignSeed  = 0x01..0x20 (32B) -> ed25519.NewKeyFromSeed
	//   phoneNoisePub     = 0x21..0x40 (32B)
	//   handshakeHash     = 0x41..0x60 (32B)
	//   newDeviceSignPub  = 0x61..0x80 (32B)
	//   newDeviceNoisePub = 0x81..0xa0 (32B)
	//   webSignPub        = 0xa1..0xc0 (32B)
	//   webNoisePub       = 0xc1..0xe0 (32B)
	approverPriv := ed25519.NewKeyFromSeed(seqBytes(0x01, 32))
	approverSignPub := approverPriv.Public().(ed25519.PublicKey)
	phoneNoisePub := seqBytes(0x21, 32)
	handshakeHash := seqBytes(0x41, 32)
	newDeviceSignPub := seqBytes(0x61, 32)
	newDeviceNoisePub := seqBytes(0x81, 32)
	webSignPub := seqBytes(0xa1, 32)
	webNoisePub := seqBytes(0xc1, 32)

	b64 := base64.RawURLEncoding.Strict()

	// 1. DevicePubKeyHash
	pubHash, err := login.DevicePubKeyHash(newDeviceSignPub, newDeviceNoisePub)
	if err != nil {
		t.Fatalf("DevicePubKeyHash: %v", err)
	}
	webPubHash, err := login.DevicePubKeyHash(webSignPub, webNoisePub)
	if err != nil {
		t.Fatalf("DevicePubKeyHash(web): %v", err)
	}

	// 2. PhoneBindPairV1
	bindPair, err := login.PhoneBindPairV1(phoneNoisePub, handshakeHash, approverSignPub)
	if err != nil {
		t.Fatalf("PhoneBindPairV1: %v", err)
	}
	bindPairSig := b64.EncodeToString(ed25519.Sign(approverPriv, bindPair))

	// 3. PhoneBindSessionV1
	bindSession, err := login.PhoneBindSessionV1(
		"mmmmmmmmmmmmmmmmmmmmmmmmmm",
		"pppppppppppppppppppppppppp",
		7,
		phoneNoisePub,
		approverSignPub,
	)
	if err != nil {
		t.Fatalf("PhoneBindSessionV1: %v", err)
	}
	bindSessionSig := b64.EncodeToString(ed25519.Sign(approverPriv, bindSession))

	// 4. MeshJoinApproveV1
	meshJoin, err := login.MeshJoinApproveV1(
		"mmmmmmmmmmmmmmmmmmmmmmmmmm",
		"acct_01JTESTVECTOR000000001",
		"aaaaaaaaaaaaaaaaaaaaaaaaaa",
		"req_0123456789abcdef01",
		"chl_fedcba987654321098",
		1797000090000,
		newDeviceSignPub,
		newDeviceNoisePub,
		"ABCD EFGH IJKL MNOP",
		"482 917",
		"pppppppppppppppppppppppppp",
		approverSignPub,
		1797000010000,
	)
	if err != nil {
		t.Fatalf("MeshJoinApproveV1: %v", err)
	}
	meshJoinSig := b64.EncodeToString(ed25519.Sign(approverPriv, meshJoin))

	// 5. TempWebGrantV1Transcript + VerifyTempWebGrantV1Signature
	grant := &login.TempWebGrantV1{
		V:               1,
		GrantID:         "grt_0123456789abcdef01",
		AccountID:       "acct_01JTESTVECTOR000000001",
		MeshID:          "mmmmmmmmmmmmmmmmmmmmmmmmmm",
		TargetNodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		SessionID:       "ses_0123456789abcdef01",
		Nonce:           "non_0123456789abcdef01",
		Origin:          "https://app.trygoat.ai",
		WebSignPub:      b64.EncodeToString(webSignPub),
		WebNoisePub:     b64.EncodeToString(webNoisePub),
		Scope:           login.TempWebScope,
		IssuedAtMs:      1797000000000,
		ExpiresAtMs:     1797007200000, // +2h
		IdleTimeoutMs:   1800000,       // 30m
		ApproverPhoneID: "pppppppppppppppppppppppppp",
		ApproverSignPub: b64.EncodeToString(approverSignPub),
		BrowserLabel:    "Safari on macOS",
		IPRegion:        "Seoul, KR",
	}
	tempWeb, err := login.TempWebGrantV1Transcript(grant)
	if err != nil {
		t.Fatalf("TempWebGrantV1Transcript: %v", err)
	}
	tempWebSig := b64.EncodeToString(ed25519.Sign(approverPriv, tempWeb))
	grant.Sig = tempWebSig

	if err := login.VerifyTempWebGrantV1Signature(grant, approverSignPub); err != nil {
		t.Fatalf("VerifyTempWebGrantV1Signature valid: %v", err)
	}

	// Negative check: substituted pinned key must fail.
	otherPriv := ed25519.NewKeyFromSeed(seqBytes(0xe1, 32))
	otherPub := otherPriv.Public().(ed25519.PublicKey)
	if err := login.VerifyTempWebGrantV1Signature(grant, otherPub); err == nil {
		t.Fatal("VerifyTempWebGrantV1Signature accepted wrong pinned key")
	}

	// Negative check: mutated origin must fail signature verification.
	tampered := *grant
	tampered.Origin = "https://nightly.app.trygoat.ai"
	if err := login.VerifyTempWebGrantV1Signature(&tampered, approverSignPub); err == nil {
		t.Fatal("VerifyTempWebGrantV1Signature accepted mutated origin")
	}

	// Negative check: invalid scope must fail transcript generation.
	badScope := *grant
	badScope.Scope = "owner"
	if _, err := login.TempWebGrantV1Transcript(&badScope); err == nil {
		t.Fatal("TempWebGrantV1Transcript accepted non-temporary scope")
	}

	// Verify framing eliminates delimiter ambiguity: moving a char between adjacent strings changes transcript.
	altJoin, err := login.MeshJoinApproveV1(
		"mmmmmmmmmmmmmmmmmmmmmmmmmm",
		"acct_01JTESTVECTOR000000001a",
		"aaaaaaaaaaaaaaaaaaaaaaaaa",
		"req_0123456789abcdef01",
		"chl_fedcba987654321098",
		1797000090000,
		newDeviceSignPub,
		newDeviceNoisePub,
		"ABCD EFGH IJKL MNOP",
		"482 917",
		"pppppppppppppppppppppppppp",
		approverSignPub,
		1797000010000,
	)
	if err != nil {
		t.Fatalf("alt MeshJoinApproveV1: %v", err)
	}
	if bytes.Equal(meshJoin, altJoin) {
		t.Fatal("length-prefixed transcripts collided across adjacent field boundary")
	}

	const (
		wantApproverSignPub  = "ebVWLo_mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ"
		wantDevicePubKeyHash = "FRphVN8xzckzQ9nXC4YKfgK3MAJypABsJK-o_vM-PLw"
		wantWebPubKeyHash    = "z4I3_q4CP3_OEGNrIRbofsjFPymcAE_LNYOnzVHQgLs"
		wantBindPairSHA      = "281bf1d40678a1601a97f14b2bd90d95680f8279dfc86cb4f2c80c8aff39cb4d"
		wantBindPairSig      = "IAdqvwBDihTrCOgn0yme5ceSerT4u6WXYBQYPU2Sr1zg8fcWacashyl0UpJ0gO-iRYL3L0j4O7I5y_tfqtbSBQ"
		wantBindSessionSHA   = "2d316f11e84b379a6e00cd784b280d51f9a23aa9d1c8488cc7760cecdfbbe66a"
		wantBindSessionSig   = "qtt4Tn8CFXiKmrSX4C1hXDMywGbzPDh6t4vjg-vPsBY0tqqk5fTDr7EVdxgRqC8LDv-QutFPikvi-6PT0-d4DA"
		wantMeshJoinSHA      = "7b35859540c66af2f6122b77bfd9313731567852f5cfea006f87f71f4192ef20"
		wantMeshJoinSig      = "BpiNbYCTyp-BWgdYMf1ZBV4h0WqfNikn-vaRt4-7rY4mg5xR0myLwvev0tFvMuR21lp7qECJYULH_DL7IZwwCg"
		wantTempWebSHA       = "8428ca3d23e90265fb89a5e311001944439a475ef896cec6ba37cb12ef235a54"
		wantTempWebSig       = "DQHWxXSxRL5Qf4OzzWq3FzFnATi9Q_r-fBL-cOPZsC3vUgYy1CA0HSdnUlTcUnnG7msT5AZnC1FUiFPUk0_MCA"
	)

	if got := b64.EncodeToString(approverSignPub); got != wantApproverSignPub {
		t.Fatalf("approverSignPub = %s, want %s", got, wantApproverSignPub)
	}
	if pubHash != wantDevicePubKeyHash {
		t.Fatalf("DevicePubKeyHash = %s, want %s", pubHash, wantDevicePubKeyHash)
	}
	if webPubHash != wantWebPubKeyHash {
		t.Fatalf("DevicePubKeyHash(web) = %s, want %s", webPubHash, wantWebPubKeyHash)
	}
	if got := sha256Hex(bindPair); got != wantBindPairSHA || bindPairSig != wantBindPairSig {
		t.Fatalf("PhoneBindPairV1 sha=%s sig=%s, want sha=%s sig=%s", got, bindPairSig, wantBindPairSHA, wantBindPairSig)
	}
	if got := sha256Hex(bindSession); got != wantBindSessionSHA || bindSessionSig != wantBindSessionSig {
		t.Fatalf("PhoneBindSessionV1 sha=%s sig=%s, want sha=%s sig=%s", got, bindSessionSig, wantBindSessionSHA, wantBindSessionSig)
	}
	if got := sha256Hex(meshJoin); got != wantMeshJoinSHA || meshJoinSig != wantMeshJoinSig {
		t.Fatalf("MeshJoinApproveV1 sha=%s sig=%s, want sha=%s sig=%s", got, meshJoinSig, wantMeshJoinSHA, wantMeshJoinSig)
	}
	if got := sha256Hex(tempWeb); got != wantTempWebSHA || tempWebSig != wantTempWebSig {
		t.Fatalf("TempWebGrantV1Transcript sha=%s sig=%s, want sha=%s sig=%s", got, tempWebSig, wantTempWebSHA, wantTempWebSig)
	}

	t.Logf("GOLDEN approverSignPub=%s", wantApproverSignPub)
	t.Logf("GOLDEN devicePubKeyHash=%s", wantDevicePubKeyHash)
	t.Logf("GOLDEN webPubKeyHash=%s", wantWebPubKeyHash)
	t.Logf("GOLDEN PhoneBindPairV1.sha256=%s sig=%s", wantBindPairSHA, wantBindPairSig)
	t.Logf("GOLDEN PhoneBindSessionV1.sha256=%s sig=%s", wantBindSessionSHA, wantBindSessionSig)
	t.Logf("GOLDEN MeshJoinApproveV1.sha256=%s sig=%s", wantMeshJoinSHA, wantMeshJoinSig)
	t.Logf("GOLDEN TempWebGrantV1Transcript.sha256=%s sig=%s", wantTempWebSHA, wantTempWebSig)
}

func TestValidTempWebOriginAllowlist(t *testing.T) {
	allowed := []string{
		"https://app.trygoat.ai",
		"https://nightly.app.trygoat.ai",
	}
	for _, o := range allowed {
		if !login.ValidTempWebOrigin(o, false) {
			t.Fatalf("expected %q allowed (strict)", o)
		}
		if !login.ValidTempWebOrigin(o, true) {
			t.Fatalf("expected %q allowed (loopback enabled)", o)
		}
	}
	loopbacks := []string{
		"http://127.0.0.1:4173",
		"http://localhost:5173",
		"http://[::1]:8080",
	}
	for _, o := range loopbacks {
		if login.ValidTempWebOrigin(o, false) {
			t.Fatalf("loopback %q must be rejected when allowLoopback=false", o)
		}
		if !login.ValidTempWebOrigin(o, true) {
			t.Fatalf("loopback %q must be allowed when allowLoopback=true", o)
		}
	}
	denied := []string{
		"",
		"http://app.trygoat.ai",
		"https://app.trygoat.ai/",
		"https://app.trygoat.ai/path",
		"https://app.trygoat.ai.evil.com",
		"https://evil.trygoat.ai",
		"javascript:alert(1)",
		`https://app.trygoat.ai"injected`,
		"http://127.0.0.1:0",
		"http://127.0.0.1:080",
		"http://127.0.0.1:5173/foo",
	}
	for _, o := range denied {
		if login.ValidTempWebOrigin(o, true) {
			t.Fatalf("spoofed/malformed origin %q must be rejected", o)
		}
	}
}

func TestWebQRClientAndFakeServerFlow(t *testing.T) {
	s := logintest.New()
	s.Start()
	defer s.Close()

	cl := login.New(s.URL)
	ctx := context.Background()

	// Register an authorized host for revocation test.
	hostID, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	s.RegisterNode("acct_webqr_1", "mmmmmmmmmmmmmmmmmmmmmmmmmm", hostID, "mac-a")

	// Ephemeral browser keys.
	webID, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	phoneID, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	b64 := base64.RawURLEncoding.Strict()

	// Spoofed origin fails closed with 403.
	if _, err := cl.WebQRStart(ctx, login.WebQRStartRequest{
		Nonce:       "nonce_0123456789abcdef",
		Origin:      "https://app.trygoat.ai.evil.com",
		WebSignPub:  b64.EncodeToString(webID.SignPub),
		WebNoisePub: b64.EncodeToString(webID.NoisePub),
	}); !errors.Is(err, login.ErrWebQROriginForbidden) {
		t.Fatalf("spoofed origin err=%v, want ErrWebQROriginForbidden", err)
	}

	// Start valid challenge.
	startRes, err := cl.WebQRStart(ctx, login.WebQRStartRequest{
		Nonce:        "nonce_0123456789abcdef",
		Origin:       "https://app.trygoat.ai",
		WebSignPub:   b64.EncodeToString(webID.SignPub),
		WebNoisePub:  b64.EncodeToString(webID.NoisePub),
		BrowserLabel: "Chrome on macOS",
	})
	if err != nil {
		t.Fatalf("WebQRStart: %v", err)
	}
	if len(startRes.NumberMatch) != 2 {
		t.Fatalf("NumberMatch = %q, want 2 digits", startRes.NumberMatch)
	}

	// Inspect returns metadata and NEVER numberMatch.
	insp, err := cl.WebQRInspect(ctx, login.WebQRInspectRequest{
		QRSessionID:   startRes.QRSessionID,
		Nonce:         startRes.Nonce,
		WebPubKeyHash: startRes.WebPubKeyHash,
	})
	if err != nil {
		t.Fatalf("WebQRInspect: %v", err)
	}
	if insp.Origin != "https://app.trygoat.ai" || insp.BrowserLabel != "Chrome on macOS" {
		t.Fatalf("unexpected inspect response: %+v", insp)
	}

	// Build a valid signed TempWebGrantV1.
	nowMs := uint64(time.Now().UnixMilli())
	grant := &login.TempWebGrantV1{
		V:               1,
		GrantID:         "grt_fakeflow_01234567",
		AccountID:       "acct_webqr_1",
		MeshID:          "mmmmmmmmmmmmmmmmmmmmmmmmmm",
		TargetNodeID:    hostID.NodeID(),
		SessionID:       "ses_fakeflow_01234567",
		Nonce:           startRes.Nonce,
		Origin:          startRes.Origin,
		WebSignPub:      b64.EncodeToString(webID.SignPub),
		WebNoisePub:     b64.EncodeToString(webID.NoisePub),
		Scope:           login.TempWebScope,
		IssuedAtMs:      nowMs,
		ExpiresAtMs:     nowMs + uint64((2*time.Hour)/time.Millisecond),
		IdleTimeoutMs:   uint64((30 * time.Minute) / time.Millisecond),
		ApproverPhoneID: "pppppppppppppppppppppppppp",
		ApproverSignPub: b64.EncodeToString(phoneID.SignPub),
	}
	tr, err := login.TempWebGrantV1Transcript(grant)
	if err != nil {
		t.Fatal(err)
	}
	grant.Sig = b64.EncodeToString(ed25519.Sign(phoneID.SignPriv, tr))

	// Poll while pending returns pending.
	pollPending, err := cl.WebQRPoll(ctx, startRes.QRSessionID, startRes.Nonce, webID.SignPriv)
	if err != nil || pollPending.Status != "pending" {
		t.Fatalf("pending poll = %+v, err=%v", pollPending, err)
	}

	// Approve with exact 2-digit numberMatch succeeds.
	if _, err := cl.WebQRApprove(ctx, login.WebQRApproveRequest{
		QRSessionID: startRes.QRSessionID,
		Nonce:       startRes.Nonce,
		NumberMatch: startRes.NumberMatch,
		Grant:       grant,
	}); err != nil {
		t.Fatalf("WebQRApprove: %v", err)
	}

	// Poll redeems grant once; second poll fails expired.
	pollOK, err := cl.WebQRPoll(ctx, startRes.QRSessionID, startRes.Nonce, webID.SignPriv)
	if err != nil || pollOK.Status != "approved" || pollOK.Grant == nil || pollOK.Grant.GrantID != grant.GrantID {
		t.Fatalf("approved poll = %+v, err=%v", pollOK, err)
	}
	if _, err := cl.WebQRPoll(ctx, startRes.QRSessionID, startRes.Nonce, webID.SignPriv); !errors.Is(err, login.ErrWebQRChallengeExpired) {
		t.Fatalf("second poll err=%v, want ErrWebQRChallengeExpired", err)
	}

	// 1-strike burn on wrong 2-digit numberMatch: second attempt with RIGHT number still fails!
	start2, err := cl.WebQRStart(ctx, login.WebQRStartRequest{
		Nonce:       "nonce_burn_01234567890",
		Origin:      "https://app.trygoat.ai",
		WebSignPub:  b64.EncodeToString(webID.SignPub),
		WebNoisePub: b64.EncodeToString(webID.NoisePub),
	})
	if err != nil {
		t.Fatalf("WebQRStart #2: %v", err)
	}
	wrong := "00"
	if start2.NumberMatch == "00" {
		wrong = "01"
	}
	grant2 := *grant
	grant2.Nonce = start2.Nonce
	tr2, _ := login.TempWebGrantV1Transcript(&grant2)
	grant2.Sig = b64.EncodeToString(ed25519.Sign(phoneID.SignPriv, tr2))
	if _, err := cl.WebQRApprove(ctx, login.WebQRApproveRequest{
		QRSessionID: start2.QRSessionID,
		Nonce:       start2.Nonce,
		NumberMatch: wrong,
		Grant:       &grant2,
	}); !errors.Is(err, login.ErrWebQRChallengeBurned) {
		t.Fatalf("wrong numberMatch err=%v, want ErrWebQRChallengeBurned", err)
	}
	if _, err := cl.WebQRApprove(ctx, login.WebQRApproveRequest{
		QRSessionID: start2.QRSessionID,
		Nonce:       start2.Nonce,
		NumberMatch: start2.NumberMatch,
		Grant:       &grant2,
	}); !errors.Is(err, login.ErrWebQRChallengeBurned) {
		t.Fatalf("retry after burn err=%v, want ErrWebQRChallengeBurned", err)
	}

	// Rate limit: 3 more starts hit 5 total, 6th returns 429 ErrRateLimited.
	for i := 3; i <= 5; i++ {
		if _, err := cl.WebQRStart(ctx, login.WebQRStartRequest{
			Nonce:       "nonce_ratelimit_000000" + string(rune('0'+i)),
			Origin:      "https://app.trygoat.ai",
			WebSignPub:  b64.EncodeToString(webID.SignPub),
			WebNoisePub: b64.EncodeToString(webID.NoisePub),
		}); err != nil {
			t.Fatalf("WebQRStart #%d unexpected err=%v", i, err)
		}
	}
	if _, err := cl.WebQRStart(ctx, login.WebQRStartRequest{
		Nonce:       "nonce_ratelimit_0000006",
		Origin:      "https://app.trygoat.ai",
		WebSignPub:  b64.EncodeToString(webID.SignPub),
		WebNoisePub: b64.EncodeToString(webID.NoisePub),
	}); !errors.Is(err, login.ErrRateLimited) {
		t.Fatalf("6th WebQRStart err=%v, want ErrRateLimited", err)
	}

	// Revoke sessions endpoint.
	revRes, err := cl.RevokeWebSessions(ctx, hostID, "acct_webqr_1", grant.SessionID, grant.GrantID, false, time.Now())
	if err != nil || !revRes.OK || revRes.Revoked != 2 {
		t.Fatalf("RevokeWebSessions = %+v, err=%v", revRes, err)
	}
	if !s.IsWebSessionRevoked("session:"+grant.SessionID) || !s.IsWebSessionRevoked("grant:"+grant.GrantID) {
		t.Fatal("expected fake server to record session and grant revocations")
	}
}

func TestCrossLanguageGoldenSHA256Vectors(t *testing.T) {
	b64 := base64.RawURLEncoding.Strict()

	// Exact shared inputs & digests pinned identically in packages/shared/src/qrApproval.test.ts
	// and crates/goat2-host-mesh/src/qr_crypto.rs.
	pubHash, err := login.DevicePubKeyHash(seqBytes(0x10, 32), seqBytes(0x40, 32))
	if err != nil {
		t.Fatal(err)
	}
	if pubHash != "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI" {
		t.Fatalf("DevicePubKeyHash = %q, want dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI", pubHash)
	}

	pairBytes, err := login.PhoneBindPairV1(seqBytes(0x01, 32), seqBytes(0x21, 32), seqBytes(0x41, 32))
	if err != nil {
		t.Fatal(err)
	}
	if got := sha256Hex(pairBytes); got != "01c13c8cb542fab4b7ee4b5a13c1f326df29d02077bb508c62c082c4ca7f44e3" {
		t.Fatalf("PhoneBindPairV1 sha256 = %s", got)
	}

	sessBytes, err := login.PhoneBindSessionV1("mesh-golden-1", "phone-golden-1", 7, seqBytes(0x01, 32), seqBytes(0x41, 32))
	if err != nil {
		t.Fatal(err)
	}
	if got := sha256Hex(sessBytes); got != "a7c5e0a30d675c6aed92eb193c8922192393ee866a3204bf6ab0719e3350744c" {
		t.Fatalf("PhoneBindSessionV1 sha256 = %s", got)
	}

	meshBytes, err := login.MeshJoinApproveV1(
		"mesh-golden-1",
		"acct-golden-1",
		"node-approver-1",
		"req_0123456789abcdef01",
		"abcdefghijklmnopqrstuv",
		1_765_497_690_000,
		seqBytes(0x11, 32),
		seqBytes(0x31, 32),
		"fp-sha256-deadbeef",
		"482913",
		"phone-golden-1",
		seqBytes(0x51, 32),
		1_765_497_642_123,
	)
	if err != nil {
		t.Fatal(err)
	}
	if got := sha256Hex(meshBytes); got != "28bab026022fde730ce008f1131dc13ab9450bd0ec2aaf77ed48b5b3978bbf02" {
		t.Fatalf("MeshJoinApproveV1 sha256 = %s", got)
	}

	webBytes, err := login.TempWebGrantV1Transcript(&login.TempWebGrantV1{
		V:               1,
		GrantID:         "grant-golden-1",
		AccountID:       "acct-golden-1",
		MeshID:          "mesh-golden-1",
		TargetNodeID:    "node-target-1",
		SessionID:       "sess_0123456789abcdef0",
		Nonce:           "0123456789abcdefghijkl",
		Origin:          "https://app.trygoat.ai",
		WebSignPub:      b64.EncodeToString(seqBytes(0x71, 32)),
		WebNoisePub:     b64.EncodeToString(seqBytes(0x91, 32)),
		Scope:           login.TempWebScope,
		IssuedAtMs:      1_765_497_600_000,
		ExpiresAtMs:     1_765_504_800_000,
		IdleTimeoutMs:   1_800_000,
		ApproverPhoneID: "phone-golden-1",
		ApproverSignPub: b64.EncodeToString(seqBytes(0xb1, 32)),
	})
	if err != nil {
		t.Fatal(err)
	}
	if got := sha256Hex(webBytes); got != "d8dfa2a87b5b76725ade89cb2cb23e9dea5c538f57c97313b8361d8626e66c69" {
		t.Fatalf("TempWebGrantV1 sha256 = %s", got)
	}
}
