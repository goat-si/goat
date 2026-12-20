package relayserver

import (
	"context"
	"crypto/ed25519"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func dialUplinkRaw(t *testing.T, ctx context.Context, srvURL string, id *ident.Identity, headers http.Header) (*websocket.Conn, int, error) {
	t.Helper()
	wsURL := "ws" + strings.TrimPrefix(srvURL, "http") + "/v1/node/" + id.NodeID()
	ws, resp, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{
		HTTPHeader: headers,
	})
	status := 0
	if resp != nil {
		status = resp.StatusCode
	}
	return ws, status, err
}

func authUplinkRaw(t *testing.T, ctx context.Context, srvURL string, id *ident.Identity, ws *websocket.Conn) {
	t.Helper()
	typ, challenge, err := ws.Read(ctx)
	if err != nil {
		t.Fatalf("read challenge: %v", err)
	}
	if typ != websocket.MessageBinary || len(challenge) != challengeLen {
		t.Fatalf("bad challenge: typ=%v len=%d", typ, len(challenge))
	}
	origin, err := wire.RelayOrigin(srvURL)
	if err != nil {
		t.Fatal(err)
	}
	sig := ed25519.Sign(id.SignPriv, wire.ChallengeMessage(origin, id.NodeID(), challenge))
	ans := append(append([]byte(nil), id.SignPub...), sig...)
	if err := ws.Write(ctx, websocket.MessageBinary, ans); err != nil {
		t.Fatalf("write answer: %v", err)
	}
}

func waitForOnline(t *testing.T, srv *Server, nodeID string) {
	t.Helper()
	// Event-driven helper using a short deadline via OnUplink would be even faster, so tests
	// wire Hooks.OnUplink directly when waiting for authentication.
	if !srv.Online(nodeID) {
		t.Fatalf("node %s is not online", nodeID)
	}
}

func TestRouteTokenFormatAndConstantTimeVerification(t *testing.T) {
	good := "rt-0123456789abcdef_XYZ"
	if !ValidRouteToken(good) {
		t.Fatalf("expected %q to be valid", good)
	}
	digest, ok := RouteTokenDigest(good)
	if !ok {
		t.Fatal("RouteTokenDigest failed for valid token")
	}
	hexHash, ok := RouteTokenHash(good)
	if !ok || !ValidRouteTokenHash(hexHash) {
		t.Fatalf("RouteTokenHash = (%q, %v)", hexHash, ok)
	}
	const wantGolden = "c3ed7bead30021651257863bdba4f17e546f840cbcadfe64c2edbd77b844e72e"
	if hexHash != wantGolden {
		t.Fatalf("RouteTokenHash(%q) = %q, want golden %q", good, hexHash, wantGolden)
	}
	decoded, ok := DecodeRouteTokenHash(hexHash)
	if !ok || !EqualRouteTokenDigest(decoded, digest) {
		t.Fatal("DecodeRouteTokenHash roundtrip mismatch")
	}
	if !VerifyRouteTokenPreimage(good, digest) {
		t.Fatal("VerifyRouteTokenPreimage rejected valid preimage")
	}
	if VerifyRouteTokenPreimage("rt-wrong0123456789ab", digest) {
		t.Fatal("VerifyRouteTokenPreimage accepted wrong preimage")
	}
	for _, bad := range []string{
		"",
		"not-rt-0123456789abcdef",
		"rt-short",
		" rt-0123456789abcdef",
		"rt-0123456789abcdef ",
		"rt-0123456789abcde!",
		"rt-" + strings.Repeat("a", 257),
	} {
		if ValidRouteToken(bad) {
			t.Fatalf("ValidRouteToken(%q) = true, want false", bad)
		}
		if VerifyRouteTokenPreimage(bad, digest) {
			t.Fatalf("VerifyRouteTokenPreimage(%q) = true, want false", bad)
		}
	}
	// Uppercase hex is non-canonical and rejected.
	if ValidRouteTokenHash(strings.ToUpper(hexHash)) {
		t.Fatal("uppercase hex should be rejected as non-canonical")
	}
}

func TestRoutePreimagePreventsSpoofedOrStaleEvictionAndAllowsValidTakeover(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	authed := make(chan string, 8)
	srv := New(DefaultLimits())
	srv.Hooks.OnUplink = func(nodeID string) { authed <- nodeID }
	ts := httptest.NewServer(srv)
	defer func() { srv.Close(); ts.Close() }()

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	goodToken := "rt-livePublisherSecret0123456789"
	wrongToken := "rt-spoofedPublisherSecret9876543"

	// 1. Legitimate active publisher registers with goodToken.
	h1 := http.Header{RouteTokenHeader: []string{goodToken}}
	ws1, status, err := dialUplinkRaw(t, ctx, ts.URL, id, h1)
	if err != nil {
		t.Fatalf("active publisher dial failed (status=%d): %v", status, err)
	}
	defer ws1.CloseNow()
	authUplinkRaw(t, ctx, ts.URL, id, ws1)
	select {
	case <-authed:
	case <-ctx.Done():
		t.Fatal("active publisher never authenticated")
	}
	waitForOnline(t, srv, id.NodeID())

	// 2. Spoofed wrong preimage MUST fail pre-upgrade with 403 and MUST NOT evict active publisher.
	_, status, err = dialUplinkRaw(t, ctx, ts.URL, id, http.Header{RouteTokenHeader: []string{wrongToken}})
	if err == nil || status != http.StatusForbidden {
		t.Fatalf("wrong preimage dial = (status=%d, err=%v), want 403", status, err)
	}

	// 3. Stale/missing route token header MUST fail with 403 and MUST NOT evict active publisher.
	_, status, err = dialUplinkRaw(t, ctx, ts.URL, id, nil)
	if err == nil || status != http.StatusForbidden {
		t.Fatalf("missing preimage dial = (status=%d, err=%v), want 403", status, err)
	}

	// 4. Duplicate header smuggling (valid + invalid) MUST fail with 403 and MUST NOT evict active publisher.
	dupHdr := http.Header{}
	dupHdr.Add(RouteTokenHeader, goodToken)
	dupHdr.Add(RouteTokenHeader, wrongToken)
	_, status, err = dialUplinkRaw(t, ctx, ts.URL, id, dupHdr)
	if err == nil || status != http.StatusForbidden {
		t.Fatalf("duplicate header dial = (status=%d, err=%v), want 403", status, err)
	}

	// Verify active publisher ws1 is still alive and answering pings!
	if err := ws1.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatalf("active publisher ping failed after rejected attacks: %v", err)
	}
	typ, msg, err := ws1.Read(ctx)
	if err != nil || typ != websocket.MessageText || string(msg) != "pong" {
		t.Fatalf("active publisher pong = (%v, %q, %v), want pong", typ, msg, err)
	}

	// 5. Valid matching preimage succeeds and cleanly takes over (old uplink gets 4409).
	ws2, status, err := dialUplinkRaw(t, ctx, ts.URL, id, http.Header{RouteTokenHeader: []string{goodToken}})
	if err != nil {
		t.Fatalf("valid takeover dial failed (status=%d): %v", status, err)
	}
	defer ws2.CloseNow()
	authUplinkRaw(t, ctx, ts.URL, id, ws2)
	select {
	case <-authed:
	case <-ctx.Done():
		t.Fatal("valid replacement uplink never authenticated")
	}
	_, _, err = ws1.Read(ctx)
	if got := websocket.CloseStatus(err); uint16(got) != wire.CodeReplaced {
		t.Fatalf("replaced uplink close code = %d (%v), want 4409", got, err)
	}
	waitForOnline(t, srv, id.NodeID())
}

func TestRoutePreimageAtomicRaceGuardUnderRoomLock(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	authed := make(chan string, 8)
	srv := New(DefaultLimits())
	srv.Hooks.OnUplink = func(nodeID string) { authed <- nodeID }
	ts := httptest.NewServer(srv)
	defer func() { srv.Close(); ts.Close() }()

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	goodToken := "rt-raceWinnerPublisherSecret1234"
	wrongToken := "rt-raceLoserSpoofedSecret5678901"

	// Both sockets upgrade while room is offline (Stage 1 passes for both because no active uplink yet).
	wsAttacker, status, err := dialUplinkRaw(t, ctx, ts.URL, id, http.Header{RouteTokenHeader: []string{wrongToken}})
	if err != nil {
		t.Fatalf("attacker pre-online upgrade failed (%d): %v", status, err)
	}
	defer wsAttacker.CloseNow()

	wsOwner, status, err := dialUplinkRaw(t, ctx, ts.URL, id, http.Header{RouteTokenHeader: []string{goodToken}})
	if err != nil {
		t.Fatalf("owner pre-online upgrade failed (%d): %v", status, err)
	}
	defer wsOwner.CloseNow()

	// Legitimate owner authenticates first, binding goodToken's digest to rm.uplink.
	authUplinkRaw(t, ctx, ts.URL, id, wsOwner)
	select {
	case <-authed:
	case <-ctx.Done():
		t.Fatal("owner never authenticated")
	}

	// Attacker now sends a valid Ed25519 challenge answer: Stage 2 under rm.mu MUST reject 4403
	// BEFORE dropUplink, leaving wsOwner live!
	authUplinkRaw(t, ctx, ts.URL, id, wsAttacker)
	_, _, err = wsAttacker.Read(ctx)
	if got := websocket.CloseStatus(err); uint16(got) != wire.CodeRelayAuth {
		t.Fatalf("raced attacker close code = %d (%v), want 4403", got, err)
	}

	// Owner is still live and responsive.
	if err := wsOwner.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatalf("owner ping after raced attack: %v", err)
	}
	typ, msg, err := wsOwner.Read(ctx)
	if err != nil || typ != websocket.MessageText || string(msg) != "pong" {
		t.Fatalf("owner pong = (%v, %q, %v), want pong", typ, msg, err)
	}
}

func TestRoutePreimageEntitlementStatelessCommitmentAndRenewal(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	goodToken := "rt-entitlementBoundSecret0123456"
	wrongToken := "rt-entitlementWrongSecret0123456"
	goodHash, ok := RouteTokenHash(goodToken)
	if !ok {
		t.Fatal("RouteTokenHash")
	}
	otherHash, ok := RouteTokenHash(wrongToken)
	if !ok {
		t.Fatal("RouteTokenHash other")
	}

	now := time.Date(2026, 12, 20, 12, 0, 0, 0, time.UTC)
	ver := &EntitlementVerifier{
		Keys: map[string]ed25519.PublicKey{"k1": pub},
		Now:  func() time.Time { return now },
	}
	authed := make(chan string, 4)
	srv := New(DefaultLimits())
	srv.Entitlements = ver
	srv.RequireEntitlement = true
	srv.Hooks.OnUplink = func(nodeID string) { authed <- nodeID }
	ts := httptest.NewServer(srv)
	defer func() { srv.Close(); ts.Close() }()

	sign := func(exp time.Time, rth string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:      "acct-1",
			NodeID:         id.NodeID(),
			Scopes:         []string{"uplink"},
			RelayAllowed:   true,
			RouteTokenHash: rth,
			IssuedAt:       now.Unix(),
			ExpiresAt:      exp.Unix(),
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	entGood := sign(now.Add(10*time.Minute), goodHash)
	// Wrong preimage against stateless entitlement routeTokenHash -> 403 even on empty room!
	_, status, err := dialUplinkRaw(t, ctx, ts.URL, id, http.Header{
		"Authorization":  []string{"Bearer " + entGood},
		RouteTokenHeader: []string{wrongToken},
	})
	if err == nil || status != http.StatusForbidden {
		t.Fatalf("wrong preimage vs entitlement = (%d, %v), want 403", status, err)
	}
	// Missing preimage against entitlement routeTokenHash -> 403!
	_, status, err = dialUplinkRaw(t, ctx, ts.URL, id, http.Header{
		"Authorization": []string{"Bearer " + entGood},
	})
	if err == nil || status != http.StatusForbidden {
		t.Fatalf("missing preimage vs entitlement = (%d, %v), want 403", status, err)
	}

	// Matching preimage succeeds!
	ws, status, err := dialUplinkRaw(t, ctx, ts.URL, id, http.Header{
		"Authorization":  []string{"Bearer " + entGood},
		RouteTokenHeader: []string{goodToken},
	})
	if err != nil {
		t.Fatalf("valid entitlement+preimage dial = (%d, %v)", status, err)
	}
	defer ws.CloseNow()
	authUplinkRaw(t, ctx, ts.URL, id, ws)
	select {
	case <-authed:
	case <-ctx.Done():
		t.Fatal("uplink never authenticated")
	}
	// Read AuthRefreshCap.
	typ, capMsg, err := ws.Read(ctx)
	if err != nil || typ != websocket.MessageText || string(capMsg) != AuthRefreshCap {
		t.Fatalf("expected AuthRefreshCap, got (%v, %q, %v)", typ, capMsg, err)
	}

	// Stage 3 renewal with mismatched routeTokenHash -> refused!
	oldEvery := authRefreshEvery
	authRefreshEvery = 0
	t.Cleanup(func() { authRefreshEvery = oldEvery })

	entWrongHash := sign(now.Add(20*time.Minute), otherHash)
	if err := ws.Write(ctx, websocket.MessageText, []byte(wire.AuthRefreshPrefix+"1:"+entWrongHash)); err != nil {
		t.Fatal(err)
	}
	_, reply, err := ws.Read(ctx)
	if err != nil || string(reply) != wire.AuthRefreshNo+"1:entitlement route token mismatch" {
		t.Fatalf("mismatched renewal reply = (%q, %v)", reply, err)
	}

	// Stage 3 renewal stripping routeTokenHash -> refused!
	entStripped := sign(now.Add(20*time.Minute), "")
	if err := ws.Write(ctx, websocket.MessageText, []byte(wire.AuthRefreshPrefix+"2:"+entStripped)); err != nil {
		t.Fatal(err)
	}
	_, reply, err = ws.Read(ctx)
	if err != nil || string(reply) != wire.AuthRefreshNo+"2:entitlement route token mismatch" {
		t.Fatalf("stripped renewal reply = (%q, %v)", reply, err)
	}

	// Stage 3 renewal with matching routeTokenHash -> accepted!
	entRenewed := sign(now.Add(30*time.Minute), goodHash)
	if err := ws.Write(ctx, websocket.MessageText, []byte(wire.AuthRefreshPrefix+"3:"+entRenewed)); err != nil {
		t.Fatal(err)
	}
	_, reply, err = ws.Read(ctx)
	if err != nil || !strings.HasPrefix(string(reply), wire.AuthRefreshOK+"3:") {
		t.Fatalf("matching renewal reply = (%q, %v)", reply, err)
	}

	// Unbound uplink (joined without X-GOAT-Route-Token) MUST NOT adopt a routeTokenHash via renewal!
	id2, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	signID2 := func(exp time.Time, rth string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:      "acct-1",
			NodeID:         id2.NodeID(),
			Scopes:         []string{"uplink"},
			RelayAllowed:   true,
			RouteTokenHash: rth,
			IssuedAt:       now.Unix(),
			ExpiresAt:      exp.Unix(),
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}
	wsUnbound, status, err := dialUplinkRaw(t, ctx, ts.URL, id2, http.Header{
		"Authorization": []string{"Bearer " + signID2(now.Add(10*time.Minute), "")},
	})
	if err != nil {
		t.Fatalf("unbound uplink dial = (%d, %v)", status, err)
	}
	defer wsUnbound.CloseNow()
	authUplinkRaw(t, ctx, ts.URL, id2, wsUnbound)
	select {
	case <-authed:
	case <-ctx.Done():
		t.Fatal("unbound uplink never authenticated")
	}
	if _, _, err := wsUnbound.Read(ctx); err != nil {
		t.Fatalf("read AuthRefreshCap on unbound: %v", err)
	}
	entAdopt := signID2(now.Add(20*time.Minute), goodHash)
	if err := wsUnbound.Write(ctx, websocket.MessageText, []byte(wire.AuthRefreshPrefix+"1:"+entAdopt)); err != nil {
		t.Fatal(err)
	}
	_, reply, err = wsUnbound.Read(ctx)
	if err != nil || string(reply) != wire.AuthRefreshNo+"1:entitlement route token mismatch" {
		t.Fatalf("unbound adoption renewal reply = (%q, %v), want mismatch refusal", reply, err)
	}
}

func TestRoutePreimageBackwardCompatibilityAndRollout(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	authed := make(chan string, 8)
	srv := New(DefaultLimits())
	srv.Hooks.OnUplink = func(nodeID string) { authed <- nodeID }
	ts := httptest.NewServer(srv)
	defer func() { srv.Close(); ts.Close() }()

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}

	// Legacy publisher (no X-GOAT-Route-Token) works unchanged when RequireRouteToken is false.
	wsLegacy, status, err := dialUplinkRaw(t, ctx, ts.URL, id, nil)
	if err != nil {
		t.Fatalf("legacy dial failed (%d): %v", status, err)
	}
	defer wsLegacy.CloseNow()
	authUplinkRaw(t, ctx, ts.URL, id, wsLegacy)
	<-authed

	// Rolling upgrade from legacy publisher to rt-* publisher succeeds!
	goodToken := "rt-upgradedPublisherSecret012345"
	wsUpgraded, status, err := dialUplinkRaw(t, ctx, ts.URL, id, http.Header{RouteTokenHeader: []string{goodToken}})
	if err != nil {
		t.Fatalf("rolling upgrade dial failed (%d): %v", status, err)
	}
	defer wsUpgraded.CloseNow()
	authUplinkRaw(t, ctx, ts.URL, id, wsUpgraded)
	<-authed
	_, _, err = wsLegacy.Read(ctx)
	if got := websocket.CloseStatus(err); uint16(got) != wire.CodeReplaced {
		t.Fatalf("legacy uplink close = %d, want 4409", got)
	}

	// Client socket on /v1/client/<nodeId> needs no route token and works normally.
	clientURL := "ws" + strings.TrimPrefix(ts.URL, "http") + "/v1/client/" + id.NodeID()
	wsClient, _, err := websocket.Dial(ctx, clientURL, nil)
	if err != nil {
		t.Fatalf("client dial failed: %v", err)
	}
	wsClient.CloseNow()

	// Strict RequireRouteToken mode rejects tokenless publishers with 403.
	strictSrv := New(DefaultLimits())
	strictSrv.RequireRouteToken = true
	strictTS := httptest.NewServer(strictSrv)
	defer func() { strictSrv.Close(); strictTS.Close() }()

	_, status, err = dialUplinkRaw(t, ctx, strictTS.URL, id, nil)
	if err == nil || status != http.StatusForbidden {
		t.Fatalf("strict mode tokenless dial = (%d, %v), want 403", status, err)
	}
}
