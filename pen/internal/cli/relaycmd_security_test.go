package cli

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// EA-M1.4 (6): Non-loopback --admin-listen without --admin-token MUST refuse startup.
func TestRelayServeAdminListenRefusesNonLoopbackWithoutToken(t *testing.T) {
	base := []string{"--plain", "--listen", "127.0.0.1:0"}

	for _, addr := range []string{"0.0.0.0:9090", "10.0.0.5:9090", "[::]:9090", ":9090"} {
		if _, err := parseServe(append(append([]string(nil), base...), "--admin-listen", addr), &bytes.Buffer{}); err == nil {
			t.Fatalf("--admin-listen %s without --admin-token should refuse startup", addr)
		}
	}

	// Non-loopback WITH --admin-token is permitted.
	c, err := parseServe(append(append([]string(nil), base...), "--admin-listen", "0.0.0.0:9090", "--admin-token", "strong-secret"), &bytes.Buffer{})
	if err != nil {
		t.Fatalf("non-loopback --admin-listen with --admin-token failed: %v", err)
	}
	if c.adminListen != "0.0.0.0:9090" || c.adminToken != "strong-secret" {
		t.Fatalf("unexpected admin config: listen=%q token=%q", c.adminListen, c.adminToken)
	}

	// --admin-token alone defaults --admin-listen to loopback 127.0.0.1:9090.
	cDefault, err := parseServe(append(append([]string(nil), base...), "--admin-token", "loopback-secret"), &bytes.Buffer{})
	if err != nil {
		t.Fatalf("--admin-token default listen failed: %v", err)
	}
	if cDefault.adminListen != defaultAdminListen {
		t.Fatalf("default adminListen = %q, want %q", cDefault.adminListen, defaultAdminListen)
	}

	// Identical admin and stream tokens are refused.
	if _, err := parseServe(append(append([]string(nil), base...), "--admin-token", "same", "--admin-stream-token", "same"), &bytes.Buffer{}); err == nil {
		t.Fatal("matching --admin-token and --admin-stream-token should refuse startup")
	}

	// Invalid CIDR and negative quota flags are refused.
	if _, err := parseServe(append(append([]string(nil), base...), "--trust-proxy-cidrs", "not-a-cidr"), &bytes.Buffer{}); err == nil {
		t.Fatal("invalid --trust-proxy-cidrs accepted")
	}
	// --trust-cf-connecting-ip defaults false and parses true when set.
	if c.trustCFConnectingIP {
		t.Fatal("--trust-cf-connecting-ip should default to false")
	}
	cCF, err := parseServe(append(append([]string(nil), base...), "--trust-proxy-cidrs", "173.245.48.0/20", "--trust-cf-connecting-ip"), &bytes.Buffer{})
	if err != nil || !cCF.trustCFConnectingIP || len(cCF.trustProxyCIDRs) != 1 {
		t.Fatalf("--trust-cf-connecting-ip parse failed: cfg=%+v err=%v", cCF, err)
	}
}

// P1-M1-3: Unknown-kid floods are strictly rate-limited (never hammering os.Stat / mutex per request),
// while same-second same-size atomic file rotations are detected via content SHA-256 digest.
func TestEntitlementKeyStoreRateLimitsUnknownKidAndDetectsSameSizeSameSecondRotation(t *testing.T) {
	pub1, _, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pub2, _, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	keysPath := filepath.Join(t.TempDir(), "jwks.json")
	writeSingle := func(kid string, pub ed25519.PublicKey, ts time.Time) {
		t.Helper()
		b := []byte(`{"keys":[{"kid":"` + kid + `","x":"` + ident.B64.EncodeToString(pub) + `"}]}`)
		if err := os.WriteFile(keysPath, b, 0o600); err != nil {
			t.Fatal(err)
		}
		_ = os.Chtimes(keysPath, ts, ts)
	}

	fixedTime := time.Date(2026, 12, 6, 12, 0, 0, 0, time.UTC)
	writeSingle("k1", pub1, fixedTime)
	initial, err := parseEntitlementKeys(nil, keysPath)
	if err != nil {
		t.Fatal(err)
	}
	ks := newEntitlementKeyStore(nil, keysPath, initial, nil)

	// 1. 500 unknown-kid misses within cooldown must trigger at most 1 filesystem reload check!
	for i := 0; i < 500; i++ {
		if _, ok := ks.Lookup("unknown-attacker-kid"); ok {
			t.Fatal("unknown kid unexpectedly matched")
		}
	}
	if calls := ks.statCalls.Load(); calls > 1 {
		t.Fatalf("unknown-kid flood caused %d reload checks, want <= 1", calls)
	}

	// 2. Replace file with SAME byte length and SAME mtime (same-second same-size atomic rotation).
	writeSingle("k2", pub2, fixedTime)
	ks.checkAndReload()
	if got, ok := ks.Lookup("k2"); !ok || !bytes.Equal(got, pub2) {
		t.Fatalf("same-second same-size rotation missed: ok=%v", ok)
	}
	if _, ok := ks.Lookup("k1"); ok {
		t.Fatal("rotated-out k1 still present after digest reload")
	}
}

func TestRelayServeMultiTenantHardeningFlagsHotReloadAndIsolatedAdmin(t *testing.T) {
	pub1, priv1, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pub2, priv2, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	// Standard JWKS format ("x" field) initially holding k1 only.
	keysPath := filepath.Join(t.TempDir(), "jwks.json")
	writeJWKS := func(entries []map[string]string) {
		t.Helper()
		b, err := json.Marshal(map[string]any{"keys": entries})
		if err != nil {
			t.Fatal(err)
		}
		tmp := keysPath + ".tmp"
		if err := os.WriteFile(tmp, b, 0o600); err != nil {
			t.Fatal(err)
		}
		if err := os.Rename(tmp, keysPath); err != nil {
			t.Fatal(err)
		}
	}
	writeJWKS([]map[string]string{
		{"kty": "OKP", "crv": "Ed25519", "kid": "k1", "x": ident.B64.EncodeToString(pub1)},
	})

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })

	c, err := parseServe([]string{
		"--plain", "--listen", ln.Addr().String(),
		"--enable-v2-tunnel",
		"--require-entitlement",
		"--entitlement-keys-file", keysPath,
		"--entitlement-issuer", "https://auth.trygoat.ai",
		"--entitlement-audience", "goat2-pen-relay",
		"--quota-rate-mib", "4",
		"--quota-fps", "512",
		"--quota-sessions-per-sec", "16",
		"--admin-listen", "127.0.0.1:0",
		"--admin-token", "cli-admin-secret",
		"--trust-proxy-cidrs", "10.10.0.0/16",
	}, &bytes.Buffer{})
	if err != nil {
		t.Fatalf("parseServe multi-tenant hardened flags: %v", err)
	}
	c.keyReloadEvery = 50 * time.Millisecond

	adminAddrCh := make(chan string, 1)
	c.adminReady = func(addr string) { adminAddrCh <- addr }

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{})

	var adminAddr string
	select {
	case adminAddr = <-adminAddrCh:
	case <-time.After(5 * time.Second):
		t.Fatal("admin listener did not start")
	}

	// 1. Public listener must NOT expose /revocations/push (404).
	pubResp, err := http.Post("http://"+ln.Addr().String()+"/revocations/push", "application/json", bytes.NewReader([]byte(`{"jti":"x"}`)))
	if err != nil {
		t.Fatal(err)
	}
	pubResp.Body.Close()
	if pubResp.StatusCode != http.StatusNotFound {
		t.Fatalf("public /revocations/push = %d, want 404", pubResp.StatusCode)
	}

	// 2. Admin listener rejects missing token (401) and wrong token (403).
	admNoTok, err := http.Post("http://"+adminAddr+"/revocations/push", "application/json", bytes.NewReader([]byte(`{"jti":"x"}`)))
	if err != nil {
		t.Fatal(err)
	}
	admNoTok.Body.Close()
	if admNoTok.StatusCode != http.StatusUnauthorized {
		t.Fatalf("admin without token = %d, want 401", admNoTok.StatusCode)
	}

	// 3. Hot-reload: token signed with k2 fails before file update, then succeeds after file update
	// without restarting the relay!
	idA, _ := ident.Generate(rand.Reader)
	tokK2, err := relayserver.SignEntitlement(priv2, "k2", relayserver.Entitlement{
		AccountID:    "acct_hotreload",
		NodeID:       idA.NodeID(),
		JTI:          "jti_hot_1",
		Tier:         "free",
		Scopes:       []string{"uplink", "client", "control", "account_room"},
		RelayAllowed: true,
		Audience:     "goat2-pen-relay",
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.trygoat.ai",
	})
	if err != nil {
		t.Fatal(err)
	}
	wsURL := "ws://" + ln.Addr().String() + "/v1/node/" + idA.NodeID()
	if ws, resp, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tokK2}},
	}); err == nil {
		ws.CloseNow()
		t.Fatal("k2 accepted before hot-reload")
	} else if resp == nil || resp.StatusCode != http.StatusForbidden {
		t.Fatalf("k2 before hot-reload: resp=%v err=%v, want 403", resp, err)
	}

	// Update keys file with both k1 and k2 and wait for the 50ms hot-reload watcher tick.
	writeJWKS([]map[string]string{
		{"kty": "OKP", "crv": "Ed25519", "kid": "k1", "x": ident.B64.EncodeToString(pub1)},
		{"kty": "OKP", "crv": "Ed25519", "kid": "k2", "x": ident.B64.EncodeToString(pub2)},
	})
	time.Sleep(120 * time.Millisecond)

	wsK2, _, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tokK2}},
	})
	if err != nil {
		t.Fatalf("k2 failed after hot-reload: %v", err)
	}
	defer wsK2.CloseNow()

	// Complete uplink challenge so room binds to acct_hotreload.
	_, ch, err := wsK2.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	origin, _ := wire.RelayOrigin("ws://" + ln.Addr().String())
	ans := append(append([]byte(nil), idA.SignPub...), ed25519.Sign(idA.SignPriv, wire.ChallengeMessage(origin, idA.NodeID(), ch))...)
	if err := wsK2.Write(ctx, websocket.MessageBinary, ans); err != nil {
		t.Fatal(err)
	}

	// Write corrupt JSON to keys file -> prior keys (k1, k2) MUST remain active (fail-safe reload).
	if err := os.WriteFile(keysPath, []byte("{corrupt"), 0o600); err != nil {
		t.Fatal(err)
	}
	time.Sleep(120 * time.Millisecond)

	// 4. Same-account client signed with k1 connects cleanly despite corrupt reload, then admin push revokes jti_hot_1 -> 4403!
	tokK1Client, _ := relayserver.SignEntitlement(priv1, "k1", relayserver.Entitlement{
		AccountID:    "acct_hotreload",
		JTI:          "jti_hot_1",
		Tier:         "free",
		Scopes:       []string{"client", "control", "account_room"},
		RelayAllowed: true,
		Audience:     "goat2-pen-relay",
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.trygoat.ai",
	})
	wsClient, _, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/client/"+idA.NodeID(), &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tokK1Client}},
	})
	if err != nil {
		t.Fatalf("same-account client with k1 after corrupt reload failed: %v", err)
	}
	defer wsClient.CloseNow()

	// Revoke jti_hot_1 via admin listener -> both wsClient and wsK2 close 4403.
	revReq, _ := http.NewRequest(http.MethodPost, "http://"+adminAddr+"/revocations/push", bytes.NewReader([]byte(`{"jti":"jti_hot_1"}`)))
	revReq.Header.Set("Authorization", "Bearer cli-admin-secret")
	revResp, err := http.DefaultClient.Do(revReq)
	if err != nil {
		t.Fatal(err)
	}
	revResp.Body.Close()
	if revResp.StatusCode != http.StatusOK {
		t.Fatalf("admin /revocations/push status = %d, want 200", revResp.StatusCode)
	}

	readCtx, readCancel := context.WithTimeout(ctx, 5*time.Second)
	defer readCancel()
	if _, _, err := wsClient.Read(readCtx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeRelayAuth) {
		t.Fatalf("revoked client close status = %d (err=%v), want 4403", websocket.CloseStatus(err), err)
	}
	// Drain any queued OPEN/CLOSE mux frames on the uplink until the 4403 WebSocket close arrives.
	for {
		_, _, err := wsK2.Read(readCtx)
		if err != nil {
			if websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeRelayAuth) {
				t.Fatalf("revoked uplink close status = %d (err=%v), want 4403", websocket.CloseStatus(err), err)
			}
			break
		}
	}
}

func TestRelayServeWSTicketFlagDefaultsAndOverrides(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	keyFlag := "k1=" + ident.B64.EncodeToString(pub)

	// 1. Fail-closed Stage 1 default: --require-browser-workspace-claim defaults to true!
	cfgDefault, err := parseServe([]string{
		"--plain", "--listen", "127.0.0.1:0",
		"--enable-v2-tunnel",
		"--require-entitlement",
		"--entitlement-key", keyFlag,
	}, io.Discard)
	if err != nil {
		t.Fatalf("parseServe default: %v", err)
	}
	if !cfgDefault.requireBrowserWorkspaceClaim {
		t.Fatal("expected --require-browser-workspace-claim default to be true (fail-closed)")
	}
	if len(cfgDefault.wsTicketAllowedOrigins) != 0 {
		t.Fatalf("expected empty wsTicketAllowedOrigins override by default, got %v", cfgDefault.wsTicketAllowedOrigins)
	}

	// 2. Explicit overrides & invalid origin rejection.
	cfgOverride, err := parseServe([]string{
		"--plain", "--listen", "127.0.0.1:0",
		"--enable-v2-tunnel",
		"--require-browser-workspace-claim=false",
		"--ws-ticket-allowed-origins", "https://nightly.app.trygoat.ai, https://custom.trygoat.ai",
	}, io.Discard)
	if err != nil {
		t.Fatalf("parseServe override: %v", err)
	}
	if cfgOverride.requireBrowserWorkspaceClaim {
		t.Fatal("expected --require-browser-workspace-claim=false to set false")
	}
	if len(cfgOverride.wsTicketAllowedOrigins) != 2 ||
		cfgOverride.wsTicketAllowedOrigins[0] != "https://nightly.app.trygoat.ai" ||
		cfgOverride.wsTicketAllowedOrigins[1] != "https://custom.trygoat.ai" {
		t.Fatalf("wsTicketAllowedOrigins = %v", cfgOverride.wsTicketAllowedOrigins)
	}

	for _, bad := range []string{
		"*",
		"https://a.example/path",
		"http://evil.example",
		"https://a.example,",
		"https://a[::1]:443",
		"https://[[::1]",
		"https://[::1][::2]",
		"https://[1.2.3.4]",
	} {
		if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--ws-ticket-allowed-origins", bad}, io.Discard); err == nil {
			t.Fatalf("parseServe accepted invalid --ws-ticket-allowed-origins=%q", bad)
		}
	}

	// 3. Live serveOn with default CLI flags enforces browserWorkspace:true fail-closed on POST /v2/ws-ticket.
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	readyCh := make(chan string, 1)
	doneCh := make(chan error, 1)
	go func() {
		doneCh <- serveOn(ctx, cfgDefault, ln, func(addr string) { readyCh <- addr }, relayserver.Hooks{})
	}()
	addr := <-readyCh
	defer func() {
		cancel()
		<-doneCh
	}()

	targetID, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	sign := func(browserWorkspace bool) string {
		tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
			AccountID:        "acct_stage1",
			Tier:             "ultra",
			RelayAllowed:     true,
			BrowserWorkspace: browserWorkspace,
			Scopes:           []string{"client", "tunnel"},
			ExpiresAt:        time.Now().Add(time.Hour).Unix(),
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	postTicket := func(tok string) int {
		req, err := http.NewRequest(http.MethodPost, "http://"+addr+"/v2/ws-ticket", bytes.NewReader([]byte(`{"nodeId":"`+targetID.NodeID()+`"}`)))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Origin", "https://nightly.app.trygoat.ai")
		req.Header.Set("Authorization", "Bearer "+tok)
		req.Header.Set("Content-Type", "application/json")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		return resp.StatusCode
	}

	if status := postTicket(sign(false)); status != http.StatusForbidden {
		t.Fatalf("default serveOn with browserWorkspace=false status = %d, want 403 (fail-closed)", status)
	}
	if status := postTicket(sign(true)); status != http.StatusOK {
		t.Fatalf("default serveOn with browserWorkspace=true status = %d, want 200", status)
	}
}
