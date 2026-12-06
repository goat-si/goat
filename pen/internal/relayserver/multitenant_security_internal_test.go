package relayserver

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func dialWSRaw(t *testing.T, baseURL, pathAndQuery string, headers http.Header) (*websocket.Conn, *http.Response, error) {
	t.Helper()
	path, query, hasQuery := strings.Cut(pathAndQuery, "?")
	u, err := wire.WebSocketURL(baseURL, path)
	if err != nil {
		t.Fatal(err)
	}
	if hasQuery {
		u += "?" + query
	}
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	var opts *websocket.DialOptions
	if len(headers) > 0 {
		opts = &websocket.DialOptions{HTTPHeader: headers}
	}
	ws, resp, err := websocket.Dial(ctx, u, opts)
	if err == nil && ws != nil {
		ws.SetReadLimit(MessageMax + 64)
	}
	return ws, resp, err
}

func assertWSClosedWith(t *testing.T, baseURL, path string, headers http.Header, wantCode int) {
	t.Helper()
	ws, resp, err := dialWSRaw(t, baseURL, path, headers)
	if err != nil {
		t.Fatalf("dial %s failed before WS close (resp=%v): %v", path, resp, err)
	}
	defer ws.CloseNow()
	if got := readClose(t, ws); got != wantCode {
		t.Fatalf("dial %s closed with %d, want %d", path, got, wantCode)
	}
}

// EA-M1.4 (1): Cross-account /v1/client/ and /v2/tunnel/ connections are rejected with 4403
// and never deliver an OPEN frame to the victim node's uplink.
func TestMultiTenantClientAndTunnelCrossAccountRejected4403(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true // multi-tenant: ExpectedRoom == ""
	lv.s.EnableV2Tunnel = true

	victimID := newID(t)
	peerSameAcctID := newID(t)
	attackerID := newID(t)

	sign := func(acct, node string, scopes []string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:    acct,
			NodeID:       node,
			Tier:         "early_access",
			RelayAllowed: true,
			Scopes:       scopes,
			ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	victimTok := sign("acct_alpha", victimID.NodeID(), []string{"relay", "uplink", "client", "control"})
	sameAcctPeerTok := sign("acct_alpha", peerSameAcctID.NodeID(), []string{"relay", "client", "tunnel", "control"})
	attackerTok := sign("acct_beta", attackerID.NodeID(), []string{"relay", "client", "tunnel", "control"})

	victim := lv.uplinkWithAuth(t, victimID, "Authorization", "Bearer "+victimTok, "")

	// Cross-account client (Authorization: Bearer and X-Pen-Entitlement) -> 4403.
	assertWSClosedWith(t, lv.url, "/v1/client/"+victimID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + attackerTok}}, int(wire.CodeRelayAuth))
	assertWSClosedWith(t, lv.url, "/v1/client/"+victimID.NodeID(),
		http.Header{"X-Pen-Entitlement": []string{attackerTok}}, int(wire.CodeRelayAuth))

	// Cross-account /v2/tunnel -> 4403.
	assertWSClosedWith(t, lv.url, "/v2/tunnel/"+victimID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + attackerTok}}, int(wire.CodeRelayAuth))

	// Same-account peer (different NodeID belonging to acct_alpha) succeeds on /v1/client/ and /v2/tunnel/.
	cOK, _, err := dialWSRaw(t, lv.url, "/v1/client/"+victimID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + sameAcctPeerTok}})
	if err != nil {
		t.Fatalf("same-account client dial failed: %v", err)
	}
	defer cOK.CloseNow()
	sid := victim.nextOpen(t)
	if sid != 1 {
		t.Fatalf("first OPEN sid = %d, want 1 (cross-account attempts must not consume victim SIDs)", sid)
	}
	victim.data(t, sid, 16)
	receive(t, cOK, 16)

	tunOK, _, err := dialWSRaw(t, lv.url, "/v2/tunnel/"+victimID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + sameAcctPeerTok}})
	if err != nil {
		t.Fatalf("same-account tunnel dial failed: %v", err)
	}
	defer tunOK.CloseNow()
	sendFrame(t, tunOK, wire.Frame{Type: wire.FrameOpen, SID: 7})
	upSid := victim.nextOpen(t)
	victim.data(t, upSid, 12)
	if f := readFrame(t, tunOK); f.Type != wire.FrameData || f.SID != 7 || len(f.Payload) != 12 {
		t.Fatalf("tunnel data = %+v, want DATA sid=7 len=12", f)
	}
}

// EA-M1.4 (2): Unauthenticated / invalid / anonymous-tier client & tunnel connections close 4401
// identically for online and offline nodes (zero online/offline presence oracle).
func TestMultiTenantUnauthenticatedClientAndTunnelRejected4401NoOracle(t *testing.T) {
	pub, priv := genEd25519(t)
	_, wrongPriv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true

	onlineID := newID(t)
	offlineID := newID(t)
	upTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_online",
		NodeID:       onlineID.NodeID(),
		Tier:         "free",
		Scopes:       []string{"uplink", "client", "control"},
		RelayAllowed: true,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.trygoat.ai",
	})
	if err != nil {
		t.Fatal(err)
	}
	_ = lv.uplinkWithAuth(t, onlineID, "Authorization", "Bearer "+upTok, "")

	forgedTok, _ := SignEntitlement(wrongPriv, "k1", Entitlement{
		AccountID: "acct_online", RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.trygoat.ai",
	})
	deniedTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: "acct_online", RelayAllowed: false, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.trygoat.ai",
	})
	anonTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: "acct_online", Tier: "anonymous", RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.trygoat.ai",
	})
	expiredTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: "acct_online", RelayAllowed: true, ExpiresAt: clk.Now().Add(-time.Hour).Unix(), Issuer: "https://auth.trygoat.ai",
	})

	cases := []struct {
		name    string
		headers http.Header
	}{
		{"missing", nil},
		{"forged", http.Header{"Authorization": []string{"Bearer " + forgedTok}}},
		{"relayAllowed=false", http.Header{"Authorization": []string{"Bearer " + deniedTok}}},
		{"tier=anonymous", http.Header{"X-Pen-Entitlement": []string{anonTok}}},
		{"expired", http.Header{"Authorization": []string{"Bearer " + expiredTok}}},
	}

	for _, nodeID := range []string{onlineID.NodeID(), offlineID.NodeID()} {
		for _, prefix := range []string{"/v1/client/", "/v2/tunnel/"} {
			for _, tc := range cases {
				t.Run(tc.name+prefix, func(t *testing.T) {
					assertWSClosedWith(t, lv.url, prefix+nodeID, tc.headers, int(wire.CodeNotAdmitted))
				})
			}
		}
	}
}

// EA-M1.4 (3): ?channel=control free allowance is strictly restricted to entitlements holding an
// explicit control scope ("control", "relay:control", or "*"), preventing 4430 cap bypass.
func TestMultiTenantControlChannelScopeBlocksOverCapBypass(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 2000)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true

	id := newID(t)
	sign := func(scopes []string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:    "acct_cap_check",
			NodeID:       id.NodeID(),
			Tier:         "early_access",
			CapBytes:     2000,
			ControlRate:  1024,
			ControlBurst: 4096,
			RelayAllowed: true,
			Scopes:       scopes,
			ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	upTok := sign([]string{"relay", "uplink"})
	noCtrlExplicitTok := sign([]string{"relay", "client", "tunnel"})
	noCtrlEmptyScopeTok := sign(nil)
	withCtrlTok := sign([]string{"relay", "client", "tunnel", "control"})

	n := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+upTok, "")

	// 1. Under cap: caller without control scope asking for ?channel=control is downgraded to metered.
	cBypass, _, err := dialWSRaw(t, lv.url, "/v1/client/"+id.NodeID()+"?"+wire.ChannelParam+"="+wire.ChannelControl,
		http.Header{"Authorization": []string{"Bearer " + noCtrlExplicitTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer cBypass.CloseNow()
	sid := n.nextOpen(t)
	n.data(t, sid, 1000)
	receive(t, cBypass, 1000)
	if u, ok := lv.s.Usage("acct_cap_check"); !ok || u.Used != 1000 || u.ControlFree != 0 {
		t.Fatalf("unscoped ?channel=control usage = %+v (ok=%v), want Used=1000 ControlFree=0", u, ok)
	}

	// Push to cap (2000/2000) -> unscoped ?channel=control session closes 4430!
	n.data(t, sid, 1000)
	receive(t, cBypass, 1000)
	if got := readClose(t, cBypass); got != int(wire.CodeOverCap) {
		t.Fatalf("unscoped ?channel=control at cap closed %d, want %d", got, wire.CodeOverCap)
	}
	n.wantClose(t, sid, wire.CodeOverCap)

	// 2. Over cap: new ?channel=control dials without control scope MUST be refused 4430 on
	// /v1/client/ and /v2/tunnel/ (and empty-scope tokens are rejected 4403 in multi-tenant mode).
	assertWSClosedWith(t, lv.url, "/v1/client/"+id.NodeID()+"?"+wire.ChannelParam+"="+wire.ChannelControl,
		http.Header{"Authorization": []string{"Bearer " + noCtrlExplicitTok}}, int(wire.CodeOverCap))
	assertWSClosedWith(t, lv.url, "/v1/client/"+id.NodeID()+"?"+wire.ChannelParam+"="+wire.ChannelControl,
		http.Header{"Authorization": []string{"Bearer " + noCtrlEmptyScopeTok}}, int(wire.CodeRelayAuth))
	tun, _, err := dialWSRaw(t, lv.url, "/v2/tunnel/"+id.NodeID()+"?"+wire.ChannelParam+"="+wire.ChannelControl,
		http.Header{"Authorization": []string{"Bearer " + noCtrlExplicitTok}})
	if err != nil {
		t.Fatal(err)
	}
	sendFrame(t, tun, wire.Frame{Type: wire.FrameOpen, SID: 1})
	if f := readFrame(t, tun); f.Type != wire.FrameClose || f.SID != 1 || f.CloseCode() != wire.CodeOverCap {
		t.Fatalf("unscoped tunnel ?channel=control over cap = %+v (code %d), want CLOSE 4430", f, f.CloseCode())
	}
	tun.CloseNow()

	// 3. Over cap: authenticated caller WITH control scope still gets free control allowance!
	cCtrl, _, err := dialWSRaw(t, lv.url, "/v1/client/"+id.NodeID()+"?"+wire.ChannelParam+"="+wire.ChannelControl,
		http.Header{"Authorization": []string{"Bearer " + withCtrlTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer cCtrl.CloseNow()
	ctrlSid := n.nextOpen(t)
	n.data(t, ctrlSid, 256)
	receive(t, cCtrl, 256)
	if u, ok := lv.s.Usage("acct_cap_check"); !ok || u.ControlFree != 256 {
		t.Fatalf("authorized control scope usage = %+v (ok=%v), want ControlFree=256", u, ok)
	}
}

// EA-M1.4 (4): Live jti revocation (via AdminHandler POST /revocations/push) AND live entitlement
// expiry immediately close active uplink, client, and /v2/tunnel sockets with 4403.
func TestMultiTenantLiveJTIRevocationAndExpiryCloses4403(t *testing.T) {
	pub, priv := genEd25519(t)
	lv := newLive(t, DefaultLimits())
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Skew:   time.Millisecond,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	lv.s.RevocationAdminToken = "ea-admin-secret"
	lv.s.DisablePublicAdmin = true

	adminSrv := httptest.NewServer(lv.s.AdminHandler())
	t.Cleanup(adminSrv.Close)

	idRevoked := newID(t)
	idKeep := newID(t)
	idExpire := newID(t)

	sign := func(acct, node, jti string, exp time.Time) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:    acct,
			NodeID:       node,
			JTI:          jti,
			Tier:         "early_access",
			RelayAllowed: true,
			Scopes:       []string{"relay", "uplink", "client", "tunnel", "control"},
			ExpiresAt:    exp.Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	later := time.Now().Add(time.Hour)
	revUpTok := sign("acct_rev", idRevoked.NodeID(), "jti_revoke_live", later)
	revClientTok := sign("acct_rev", idRevoked.NodeID(), "jti_revoke_live", later)
	keepUpTok := sign("acct_keep", idKeep.NodeID(), "jti_keep_live", later)
	keepClientTok := sign("acct_keep", idKeep.NodeID(), "jti_keep_live", later)

	nRev := lv.uplinkWithAuth(t, idRevoked, "Authorization", "Bearer "+revUpTok, "")
	nKeep := lv.uplinkWithAuth(t, idKeep, "Authorization", "Bearer "+keepUpTok, "")

	cRev, _, err := dialWSRaw(t, lv.url, "/v1/client/"+idRevoked.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + revClientTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer cRev.CloseNow()
	sidRev := nRev.nextOpen(t)
	nRev.data(t, sidRev, 8)
	receive(t, cRev, 8)

	tunRev, _, err := dialWSRaw(t, lv.url, "/v2/tunnel/"+idRevoked.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + revClientTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer tunRev.CloseNow()
	sendFrame(t, tunRev, wire.Frame{Type: wire.FrameOpen, SID: 1})
	upTunSid := nRev.nextOpen(t)
	nRev.data(t, upTunSid, 8)
	_ = readFrame(t, tunRev)

	cKeep, _, err := dialWSRaw(t, lv.url, "/v1/client/"+idKeep.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + keepClientTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer cKeep.CloseNow()
	sidKeep := nKeep.nextOpen(t)
	nKeep.data(t, sidKeep, 8)
	receive(t, cKeep, 8)

	// Public relay port must return 404 for /revocations/push when DisablePublicAdmin=true.
	pubReq, _ := http.NewRequest(http.MethodPost, lv.url+"/revocations/push", bytes.NewReader([]byte(`{"jti":"jti_revoke_live"}`)))
	pubReq.Header.Set("Authorization", "Bearer ea-admin-secret")
	pubResp, err := http.DefaultClient.Do(pubReq)
	if err != nil {
		t.Fatal(err)
	}
	pubResp.Body.Close()
	if pubResp.StatusCode != http.StatusNotFound {
		t.Fatalf("public /revocations/push status = %d, want 404", pubResp.StatusCode)
	}

	// Push jti revocation via isolated AdminHandler -> client, tunnel, AND uplink close 4403!
	body, _ := json.Marshal(RevocationEvent{JTI: "jti_revoke_live"})
	req, _ := http.NewRequest(http.MethodPost, adminSrv.URL+"/revocations/push", bytes.NewReader(body))
	req.Header.Set("Authorization", "Bearer ea-admin-secret")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("admin /revocations/push status = %d, want 200", resp.StatusCode)
	}

	if got := readClose(t, cRev); got != int(wire.CodeRelayAuth) {
		t.Fatalf("revoked client closed %d, want 4403", got)
	}
	if got := readClose(t, tunRev); got != int(wire.CodeRelayAuth) {
		t.Fatalf("revoked tunnel closed %d, want 4403", got)
	}
	select {
	case err := <-nRev.end:
		if got := websocket.CloseStatus(err); got != websocket.StatusCode(wire.CodeRelayAuth) {
			t.Fatalf("revoked uplink closed %d (%v), want 4403", got, err)
		}
	case <-time.After(failsafe):
		t.Fatal("timed out waiting for revoked uplink close")
	}

	// Subsequent client/tunnel dial with revoked jti closes 4403.
	assertWSClosedWith(t, lv.url, "/v1/client/"+idKeep.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + revClientTok}}, int(wire.CodeRelayAuth))

	// Sibling unaffected session stays alive.
	nKeep.data(t, sidKeep, 10)
	receive(t, cKeep, 10)

	// Live entitlement expiry timer automatically closes live client & tunnel with 4403.
	upLongTok := sign("acct_exp", idExpire.NodeID(), "jti_exp_up", later)
	shortClientTok := sign("acct_exp", idExpire.NodeID(), "jti_exp_client", time.Now().Add(2*time.Second))
	nExp := lv.uplinkWithAuth(t, idExpire, "Authorization", "Bearer "+upLongTok, "")
	cExp, _, err := dialWSRaw(t, lv.url, "/v1/client/"+idExpire.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + shortClientTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer cExp.CloseNow()
	expSid := nExp.nextOpen(t)
	nExp.data(t, expSid, 4)
	receive(t, cExp, 4)
	tunExp, _, err := dialWSRaw(t, lv.url, "/v2/tunnel/"+idExpire.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + shortClientTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer tunExp.CloseNow()

	if got := readClose(t, cExp); got != int(wire.CodeRelayAuth) {
		t.Fatalf("expired live client closed %d, want 4403", got)
	}
	if got := readClose(t, tunExp); got != int(wire.CodeRelayAuth) {
		t.Fatalf("expired live tunnel closed %d, want 4403", got)
	}
}

// EA-M1.4 (5): Untrusted peer spoofing CF-Connecting-IP / X-Forwarded-For is ignored; trusted proxy
// CIDRs honor CF-Connecting-IP and right-to-left X-Forwarded-For skipping trusted hops.
func TestTrustProxyCIDRsIgnoresUntrustedCFConnectingIPAndXFF(t *testing.T) {
	// 1. Default (empty TrustProxyCIDRs) and non-matching TrustProxyCIDRs: spoofed headers ignored.
	for _, tc := range []struct {
		name  string
		cidrs []netip.Prefix
	}{
		{"empty_trust", nil},
		{"non_matching_cidr", []netip.Prefix{netip.MustParsePrefix("10.0.0.0/8")}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			lv := newLive(t, DefaultLimits())
			lv.s.MaxPerIP = 2
			lv.s.TrustProxyCIDRs = tc.cidrs

			id1, id2, id3 := newID(t), newID(t), newID(t)
			ws1, _, err := dialWSRaw(t, lv.url, "/v1/node/"+id1.NodeID(),
				http.Header{"CF-Connecting-IP": []string{"198.51.100.1"}, "X-Forwarded-For": []string{"198.51.100.1"}})
			if err != nil {
				t.Fatalf("socket 1 failed: %v", err)
			}
			defer ws1.CloseNow()

			ws2, _, err := dialWSRaw(t, lv.url, "/v1/node/"+id2.NodeID(),
				http.Header{"CF-Connecting-IP": []string{"198.51.100.2"}, "X-Forwarded-For": []string{"198.51.100.2"}})
			if err != nil {
				t.Fatalf("socket 2 failed: %v", err)
			}
			defer ws2.CloseNow()

			// 3rd socket from same loopback peer with spoofed CF-Connecting-IP MUST hit MaxPerIP -> HTTP 429.
			ws3, resp, err := dialWSRaw(t, lv.url, "/v1/node/"+id3.NodeID(),
				http.Header{"CF-Connecting-IP": []string{"198.51.100.3"}, "X-Forwarded-For": []string{"203.0.113.9"}})
			if err == nil {
				ws3.CloseNow()
				t.Fatal("3rd socket succeeded via spoofed CF-Connecting-IP despite untrusted peer")
			}
			if resp == nil || resp.StatusCode != http.StatusTooManyRequests {
				t.Fatalf("3rd socket status = %v (err=%v), want 429", resp, err)
			}
		})
	}

	// 2. Trusted proxy CIDR (127.0.0.1/32, ::1/128): distinct CF-Connecting-IP values get distinct buckets,
	// while prepended X-Forwarded-For spoofing is defeated by right-to-left traversal.
	lv := newLive(t, DefaultLimits())
	lv.s.MaxPerIP = 1
	lv.s.TrustProxyCIDRs = []netip.Prefix{
		netip.MustParsePrefix("127.0.0.1/32"),
		netip.MustParsePrefix("::1/128"),
	}

	id1, id2, id3 := newID(t), newID(t), newID(t)
	ws1, _, err := dialWSRaw(t, lv.url, "/v1/node/"+id1.NodeID(),
		http.Header{"CF-Connecting-IP": []string{"198.51.100.10"}})
	if err != nil {
		t.Fatalf("trusted proxy client 1 failed: %v", err)
	}
	defer ws1.CloseNow()

	ws2, _, err := dialWSRaw(t, lv.url, "/v1/node/"+id2.NodeID(),
		http.Header{"X-Forwarded-For": []string{"203.0.113.1, 198.51.100.20, 127.0.0.1"}})
	if err != nil {
		t.Fatalf("trusted proxy client 2 (XFF) failed: %v", err)
	}
	defer ws2.CloseNow()

	// Another request with different prepended spoofed IP but same rightmost untrusted hop (198.51.100.20)
	// MUST collide on 198.51.100.20 and hit MaxPerIP=1 -> HTTP 429!
	ws3, resp, err := dialWSRaw(t, lv.url, "/v1/node/"+id3.NodeID(),
		http.Header{"X-Forwarded-For": []string{"203.0.113.99, 198.51.100.20, 127.0.0.1"}})
	if err == nil {
		ws3.CloseNow()
		t.Fatal("spoofed leftmost XFF bypassed MaxPerIP")
	}
	if resp == nil || resp.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("colliding XFF status = %v (err=%v), want 429", resp, err)
	}
}

// #105: Phone-scoped JWT (["client", "control"], no "uplink") and empty-scope JWT MUST NOT open
// /v1/node/<nodeId> in multi-tenant mode (rejected 4403), while still allowed to dial /v1/client/
// and /v2/tunnel/ for the same account.
func TestMultiTenantPhoneScopeCannotSpoofHostUplink4403(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true // multi-tenant: ExpectedRoom == ""
	lv.s.EnableV2Tunnel = true

	hostID := newID(t)
	phoneID := newID(t)

	sign := func(node string, scopes []string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:    "acct_split_quota",
			NodeID:       node,
			Tier:         "free",
			RelayAllowed: true,
			Scopes:       scopes,
			ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	phoneTok := sign(phoneID.NodeID(), []string{"client", "control"})
	emptyScopeTok := sign(phoneID.NodeID(), nil)
	hostTok := sign(hostID.NodeID(), []string{"uplink", "client", "control"})

	// Phone-scoped JWT attempting to register as a 4th host uplink -> rejected 4403, node stays offline!
	assertWSClosedWith(t, lv.url, "/v1/node/"+phoneID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + phoneTok}}, int(wire.CodeRelayAuth))
	if lv.s.Online(phoneID.NodeID()) {
		t.Fatal("phone-scoped JWT must not bring node online")
	}

	// Empty-scope JWT attempting uplink or client in strict multi-tenant mode -> rejected 4403.
	assertWSClosedWith(t, lv.url, "/v1/node/"+phoneID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + emptyScopeTok}}, int(wire.CodeRelayAuth))
	assertWSClosedWith(t, lv.url, "/v1/client/"+hostID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + emptyScopeTok}}, int(wire.CodeRelayAuth))

	// Real host uplink succeeds.
	host := lv.uplinkWithAuth(t, hostID, "Authorization", "Bearer "+hostTok, "")

	// Phone-scoped JWT dialing /v1/client/ and /v2/tunnel/ for its own account's host succeeds!
	cPhone, _, err := dialWSRaw(t, lv.url, "/v1/client/"+hostID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + phoneTok}})
	if err != nil {
		t.Fatalf("phone client dial failed: %v", err)
	}
	defer cPhone.CloseNow()
	sid := host.nextOpen(t)
	host.data(t, sid, 16)
	receive(t, cPhone, 16)

	tunPhone, _, err := dialWSRaw(t, lv.url, "/v2/tunnel/"+hostID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + phoneTok}})
	if err != nil {
		t.Fatalf("phone tunnel dial failed: %v", err)
	}
	defer tunPhone.CloseNow()
	sendFrame(t, tunPhone, wire.Frame{Type: wire.FrameOpen, SID: 1})
	upSid := host.nextOpen(t)
	host.data(t, upSid, 12)
	if f := readFrame(t, tunPhone); f.Type != wire.FrameData || f.SID != 1 || len(f.Payload) != 12 {
		t.Fatalf("phone tunnel frame = %+v, want DATA sid=1 len=12", f)
	}
}

// #106: Ultra tier and explicit "unmetered" scope bypass 4430 monthly cap while free tier enforces
// the server default cap and closes 4430; "proxy" scope is preserved on verified Entitlements.
func TestMultiTenantUltraUnmeteredBypasses4430WhileFreeHitsCapAndProxyScopePreserved(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 2000) // server default cap = 2000 bytes
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true

	sign := func(acct, node, tier string, scopes []string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:    acct,
			NodeID:       node,
			Tier:         tier,
			CapBytes:     0, // 0 => fall back to server default for free/pro; unmetered for ultra/unmetered
			RelayAllowed: true,
			Scopes:       scopes,
			ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	freeID := newID(t)
	ultraID := newID(t)
	unmeteredID := newID(t)

	freeTok := sign("acct_free_tier", freeID.NodeID(), "free", []string{"uplink", "client", "control"})
	ultraTok := sign("acct_ultra_tier", ultraID.NodeID(), "ultra", []string{"uplink", "client", "control"})
	unmeteredTok := sign("acct_unmetered_scope", unmeteredID.NodeID(), "pro", []string{"uplink", "client", "control", "unmetered"})

	// Verify tier defaults and anti-covert-proxy posture (no "proxy" scope granted by default on any tier).
	freeEnt, err := lv.s.Entitlements.Verify(freeTok)
	if err != nil {
		t.Fatal(err)
	}
	if freeEnt.HasProxyScope() || freeEnt.IsUnmetered() || freeEnt.EffectiveRateBytesPerSec() != 2<<20 {
		t.Fatalf("free entitlement unexpected flags: proxy=%v unmetered=%v rate=%v", freeEnt.HasProxyScope(), freeEnt.IsUnmetered(), freeEnt.EffectiveRateBytesPerSec())
	}
	ultraEnt, err := lv.s.Entitlements.Verify(ultraTok)
	if err != nil {
		t.Fatal(err)
	}
	if ultraEnt.HasProxyScope() || !ultraEnt.IsUnmetered() || ultraEnt.EffectiveRateBytesPerSec() != 16<<20 {
		t.Fatalf("ultra entitlement unexpected flags: proxy=%v unmetered=%v rate=%v", ultraEnt.HasProxyScope(), ultraEnt.IsUnmetered(), ultraEnt.EffectiveRateBytesPerSec())
	}
	unmEnt, err := lv.s.Entitlements.Verify(unmeteredTok)
	if err != nil {
		t.Fatal(err)
	}
	if unmEnt.HasProxyScope() || !unmEnt.IsUnmetered() || unmEnt.EffectiveRateBytesPerSec() != 8<<20 {
		t.Fatalf("unmetered pro entitlement unexpected flags: proxy=%v unmetered=%v rate=%v", unmEnt.HasProxyScope(), unmEnt.IsUnmetered(), unmEnt.EffectiveRateBytesPerSec())
	}

	// 1. Free account (CapBytes=0 -> falls back to server default 2000) closes 4430 at 2000 bytes.
	nFree := lv.uplinkWithAuth(t, freeID, "Authorization", "Bearer "+freeTok, "")
	cFree, _, err := dialWSRaw(t, lv.url, "/v1/client/"+freeID.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + freeTok}})
	if err != nil {
		t.Fatal(err)
	}
	defer cFree.CloseNow()
	sidFree := nFree.nextOpen(t)
	nFree.data(t, sidFree, 2000)
	receive(t, cFree, 2000)
	if got := readClose(t, cFree); got != int(wire.CodeOverCap) {
		t.Fatalf("free account past cap closed %d, want 4430", got)
	}
	nFree.wantClose(t, sidFree, wire.CodeOverCap)

	// 2. Ultra account AND explicit "unmetered" scope account move 3x server cap (6000 bytes) with ZERO 4430!
	for _, tc := range []struct {
		name string
		id   *ident.Identity
		tok  string
	}{
		{"ultra", ultraID, ultraTok},
		{"unmetered_scope", unmeteredID, unmeteredTok},
	} {
		n := lv.uplinkWithAuth(t, tc.id, "Authorization", "Bearer "+tc.tok, "")
		c, _, err := dialWSRaw(t, lv.url, "/v1/client/"+tc.id.NodeID(),
			http.Header{"Authorization": []string{"Bearer " + tc.tok}})
		if err != nil {
			t.Fatalf("%s client dial: %v", tc.name, err)
		}
		defer c.CloseNow()
		sid := n.nextOpen(t)
		for range 3 {
			n.data(t, sid, 2000)
			receive(t, c, 2000)
		}
		// Session remains open for additional traffic well beyond 2000B cap.
		send(t, c, 512)
		if got := n.nextFrame(t, sid); len(got.Payload) != 512 {
			t.Fatalf("%s uplink got %d bytes, want 512", tc.name, len(got.Payload))
		}
	}
}

// #110: Anti-covert-proxy per-account JWT & tier rate shaping via quota.go:
// - Explicit JWT maxRateBytesPerSec / maxRateMiBs shapes per-account burst & sustained throughput (4429).
// - Higher-tier sibling account is unaffected.
// - Server Quota.BytesPerSec remains a hard ceiling (JWT cannot raise rate above relay ceiling).
func TestMultiTenantTierAndJWTRateShapingAntiCovertProxy(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<30)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	// Relay-wide hard ceiling = 16 MiB/s (ultra tier); individual accounts shaped lower via JWT/tier.
	lv.s.Quota = Quota{BytesPerSec: 16 << 20, BurstBytes: 32 << 20}

	sign := func(acct, node, tier string, maxRateBps float64) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:          acct,
			NodeID:             node,
			Tier:               tier,
			MaxRateBytesPerSec: maxRateBps,
			RelayAllowed:       true,
			Scopes:             []string{"uplink", "client", "control"},
			ExpiresAt:          clk.Now().Add(time.Hour).Unix(),
			Issuer:             "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	// Account A shaped tightly to 500 B/s (burst = 1000 B); Account B is ultra (16 MiB/s).
	idA, idB := newID(t), newID(t)
	tokA := sign("acct_shaped_free", idA.NodeID(), "free", 500)
	tokB := sign("acct_shaped_ultra", idB.NodeID(), "ultra", 0)

	nA := lv.uplinkWithAuth(t, idA, "Authorization", "Bearer "+tokA, "")
	nB := lv.uplinkWithAuth(t, idB, "Authorization", "Bearer "+tokB, "")

	cA, _, err := dialWSRaw(t, lv.url, "/v1/client/"+idA.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + tokA}})
	if err != nil {
		t.Fatal(err)
	}
	defer cA.CloseNow()
	sidA := nA.nextOpen(t)
	nA.data(t, sidA, 1000) // consumes full 1000B burst for acct_shaped_free
	receive(t, cA, 1000)

	// Next 100B exceeds acct_shaped_free's JWT rate cap -> closed 4429 + ByteRejects == 1!
	send(t, cA, 100)
	if got := readClose(t, cA); got != int(wire.CodeCaps) {
		t.Fatalf("rate-shaped account closed %d, want 4429", got)
	}
	nA.wantClose(t, sidA, wire.CodeCaps)
	if st := lv.s.QuotaStats("acct_shaped_free"); st.ByteRejects != 1 {
		t.Fatalf("acct_shaped_free quota stats = %+v, want ByteRejects=1", st)
	}

	// Ultra sibling account B moves 64 KiB cleanly with zero rejects.
	cB, _, err := dialWSRaw(t, lv.url, "/v1/client/"+idB.NodeID(),
		http.Header{"Authorization": []string{"Bearer " + tokB}})
	if err != nil {
		t.Fatal(err)
	}
	defer cB.CloseNow()
	sidB := nB.nextOpen(t)
	nB.data(t, sidB, 64<<10)
	receive(t, cB, 64<<10)
	if lv.s.QuotaRejects("acct_shaped_ultra") != 0 {
		t.Fatalf("acct_shaped_ultra rejects = %d, want 0", lv.s.QuotaRejects("acct_shaped_ultra"))
	}
}
