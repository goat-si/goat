package relayserver

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/netip"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func dialTunnelWithSubprotocols(t *testing.T, baseURL, pathAndQuery string, subprotocols []string, headers http.Header) (*websocket.Conn, *http.Response, error) {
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
	opts := &websocket.DialOptions{
		Subprotocols: subprotocols,
		HTTPHeader:   headers,
	}
	ws, resp, err := websocket.Dial(ctx, u, opts)
	if err == nil && ws != nil {
		ws.SetReadLimit(MessageMax + 64)
	}
	return ws, resp, err
}

func postWSTicket(t *testing.T, baseURL, origin, bearer string, body any) *http.Response {
	t.Helper()
	var payload []byte
	if body != nil {
		var err error
		payload, err = json.Marshal(body)
		if err != nil {
			t.Fatal(err)
		}
	}
	req, err := http.NewRequest(http.MethodPost, baseURL+"/v2/ws-ticket", bytes.NewReader(payload))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", "application/json")
	if origin != "" {
		req.Header.Set("Origin", origin)
	}
	if bearer != "" {
		req.Header.Set("Authorization", "Bearer "+bearer)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	return resp
}

func mintTicketOrFail(t *testing.T, baseURL, origin, bearer, nodeID string) wsTicketResponse {
	t.Helper()
	resp := postWSTicket(t, baseURL, origin, bearer, map[string]any{"nodeId": nodeID})
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("POST /v2/ws-ticket status = %d, want 200", resp.StatusCode)
	}
	if got := resp.Header.Get("Cache-Control"); got != "no-store" {
		t.Fatalf("Cache-Control = %q, want no-store", got)
	}
	if got := resp.Header.Get("Vary"); got != "Origin" {
		t.Fatalf("Vary = %q, want Origin", got)
	}
	if got := resp.Header.Get("Access-Control-Allow-Origin"); got != origin {
		t.Fatalf("Access-Control-Allow-Origin = %q, want %q", got, origin)
	}
	var out wsTicketResponse
	if err := json.NewDecoder(resp.Body).Decode(&out); err != nil {
		t.Fatalf("decode ws-ticket response: %v", err)
	}
	return out
}

func TestWSTicketHappyPathAndSubprotocolEcho(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	lv.s.RequireBrowserWorkspaceClaim = true

	hostID := newID(t)
	hostTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_owner",
		NodeID:       hostID.NodeID(),
		Tier:         "ultra",
		RelayAllowed: true,
		Scopes:       []string{"uplink", "client", "control"},
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.trygoat.ai",
		JTI:          "jti_host_1",
	})
	if err != nil {
		t.Fatal(err)
	}
	browserTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:        "acct_owner",
		Tier:             "ultra",
		RelayAllowed:     true,
		BrowserWorkspace: true,
		Scopes:           []string{"client", "tunnel", "control"},
		ExpiresAt:        clk.Now().Add(time.Hour).Unix(),
		Issuer:           "https://auth.trygoat.ai",
		JTI:              "jti_browser_1",
	})
	if err != nil {
		t.Fatal(err)
	}

	up := lv.uplinkWithAuth(t, hostID, "Authorization", "Bearer "+hostTok, "")

	// Preflight OPTIONS for both default allowed origins.
	for _, origin := range DefaultWSTicketAllowedOrigins {
		req, err := http.NewRequest(http.MethodOptions, lv.url+"/v2/ws-ticket", nil)
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Origin", origin)
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode != http.StatusNoContent {
			t.Fatalf("OPTIONS origin %s status = %d, want 204", origin, resp.StatusCode)
		}
		if got := resp.Header.Get("Access-Control-Allow-Origin"); got != origin {
			t.Fatalf("OPTIONS ACAO = %q, want %q", got, origin)
		}
		if got := resp.Header.Get("Cache-Control"); got != "no-store" {
			t.Fatalf("OPTIONS Cache-Control = %q, want no-store", got)
		}
		if got := resp.Header.Get("Vary"); got != "Origin" {
			t.Fatalf("OPTIONS Vary = %q, want Origin", got)
		}
	}

	origin := "https://nightly.app.trygoat.ai"
	minted := mintTicketOrFail(t, lv.url, origin, browserTok, hostID.NodeID())
	rawBytes, err := base64.RawURLEncoding.DecodeString(minted.Ticket)
	if err != nil || len(rawBytes) != 32 {
		t.Fatalf("ticket = %q (decoded len=%d, err=%v), want 32-byte base64url", minted.Ticket, len(rawBytes), err)
	}
	wantExp := clk.Now().UTC().Add(DefaultWSTicketTTL).UnixMilli()
	if minted.ExpiresAtMs != wantExp {
		t.Fatalf("expiresAtMs = %d, want %d", minted.ExpiresAtMs, wantExp)
	}
	wantPath := "/v2/tunnel/" + hostID.NodeID()
	if minted.TunnelPath != wantPath {
		t.Fatalf("tunnelPath = %q, want %q", minted.TunnelPath, wantPath)
	}

	ws, resp, err := dialTunnelWithSubprotocols(
		t,
		lv.url,
		minted.TunnelPath,
		[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
		http.Header{"Origin": []string{origin}},
	)
	if err != nil {
		t.Fatalf("tunnel dial with ws-ticket failed: %v", err)
	}
	defer ws.CloseNow()

	// CRITICAL: server MUST echo ONLY "pen-v2" and NEVER echo "pen-ticket.<opaque>".
	echoed := resp.Header.Get("Sec-WebSocket-Protocol")
	if echoed != WSTunnelSubprotocol {
		t.Fatalf("Sec-WebSocket-Protocol = %q, want %q", echoed, WSTunnelSubprotocol)
	}
	if strings.Contains(echoed, WSTicketSubprotocolPrefix) || strings.Contains(echoed, minted.Ticket) {
		t.Fatalf("Sec-WebSocket-Protocol leaked secret ticket: %q", echoed)
	}
	if ws.Subprotocol() != WSTunnelSubprotocol {
		t.Fatalf("ws.Subprotocol() = %q, want %q", ws.Subprotocol(), WSTunnelSubprotocol)
	}

	// Verify multiplexed frames flow cleanly over the ticket-authenticated tunnel.
	sendFrame(t, ws, wire.Frame{Type: wire.FrameOpen, SID: 11})
	upSid := up.nextOpen(t)
	up.data(t, upSid, 24)
	if f := readFrame(t, ws); f.Type != wire.FrameData || f.SID != 11 || len(f.Payload) != 24 {
		t.Fatalf("tunnel frame = %+v, want DATA sid=11 len=24", f)
	}

	// Instant revocation of browser JTI kicks the active ticket-authenticated tunnel with 4403.
	if kicked := lv.s.RevokeEntitlement("jti_browser_1", time.Time{}); kicked != 1 {
		t.Fatalf("RevokeEntitlement kicked = %d, want 1", kicked)
	}
	if code := readClose(t, ws); code != int(wire.CodeRelayAuth) {
		t.Fatalf("revoked tunnel close = %d, want %d", code, wire.CodeRelayAuth)
	}
}

func TestWSTicketSecurityNegativeGates(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.RequireBrowserWorkspaceClaim = true

	hostA := newID(t)
	hostB := newID(t)
	offlineNode := newID(t)

	sign := func(e Entitlement) string {
		if e.ExpiresAt == 0 {
			e.ExpiresAt = clk.Now().Add(time.Hour).Unix()
		}
		if e.Issuer == "" {
			e.Issuer = "https://auth.trygoat.ai"
		}
		tok, err := SignEntitlement(priv, "k1", e)
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	ownerBrowserTok := sign(Entitlement{
		AccountID:        "acct_alpha",
		Tier:             "ultra",
		RelayAllowed:     true,
		BrowserWorkspace: true,
		Scopes:           []string{"client", "tunnel", "control"},
		JTI:              "jti_alpha_ok",
	})

	// 0. Disabled when EnableV2Tunnel == false -> 404.
	{
		resp := postWSTicket(t, lv.url, "https://nightly.app.trygoat.ai", ownerBrowserTok, map[string]any{"nodeId": hostA.NodeID()})
		resp.Body.Close()
		if resp.StatusCode != http.StatusNotFound {
			t.Fatalf("POST /v2/ws-ticket with EnableV2Tunnel=false status = %d, want 404", resp.StatusCode)
		}
	}

	lv.s.EnableV2Tunnel = true

	// Bring hostA online under acct_alpha.
	hostATok := sign(Entitlement{
		AccountID:    "acct_alpha",
		NodeID:       hostA.NodeID(),
		Tier:         "ultra",
		RelayAllowed: true,
		Scopes:       []string{"uplink", "client", "control"},
	})
	_ = lv.uplinkWithAuth(t, hostA, "Authorization", "Bearer "+hostATok, "")

	// 1. Disallowed or missing Origin -> 403 and NO Access-Control-Allow-Origin.
	for _, badOrigin := range []string{"", "https://evil.example", "https://app.trygoat.ai.evil.com", "http://nightly.app.trygoat.ai"} {
		resp := postWSTicket(t, lv.url, badOrigin, ownerBrowserTok, map[string]any{"nodeId": hostA.NodeID()})
		resp.Body.Close()
		if resp.StatusCode != http.StatusForbidden {
			t.Fatalf("disallowed origin %q status = %d, want 403", badOrigin, resp.StatusCode)
		}
		if acao := resp.Header.Get("Access-Control-Allow-Origin"); acao != "" {
			t.Fatalf("disallowed origin %q leaked ACAO = %q", badOrigin, acao)
		}
		if cc := resp.Header.Get("Cache-Control"); cc != "no-store" {
			t.Fatalf("disallowed origin %q Cache-Control = %q, want no-store", badOrigin, cc)
		}
	}

	// 2. browserWorkspace == false rejected when RequireBrowserWorkspaceClaim is enabled -> 403.
	{
		noBrowserTok := sign(Entitlement{
			AccountID:        "acct_alpha",
			Tier:             "pro",
			RelayAllowed:     true,
			BrowserWorkspace: false,
			Scopes:           []string{"client", "tunnel"},
		})
		resp := postWSTicket(t, lv.url, "https://nightly.app.trygoat.ai", noBrowserTok, map[string]any{"nodeId": hostA.NodeID()})
		resp.Body.Close()
		if resp.StatusCode != http.StatusForbidden {
			t.Fatalf("browserWorkspace=false status = %d, want 403", resp.StatusCode)
		}
	}

	// 3. allow_proxy / allowProxy / proxy scope rejected -> 403.
	proxyTokens := []string{
		sign(Entitlement{AccountID: "acct_alpha", Tier: "ultra", RelayAllowed: true, BrowserWorkspace: true, AllowProxy: true, Scopes: []string{"client", "tunnel"}}),
		sign(Entitlement{AccountID: "acct_alpha", Tier: "ultra", RelayAllowed: true, BrowserWorkspace: true, AllowProxySnake: true, Scopes: []string{"client", "tunnel"}}),
		sign(Entitlement{AccountID: "acct_alpha", Tier: "ultra", RelayAllowed: true, BrowserWorkspace: true, Scopes: []string{"client", "tunnel", "proxy"}}),
		sign(Entitlement{AccountID: "acct_alpha", Tier: "ultra", RelayAllowed: true, BrowserWorkspace: true, Scopes: []string{"client", "tunnel", "relay:proxy"}}),
	}
	for i, pt := range proxyTokens {
		resp := postWSTicket(t, lv.url, "https://app.trygoat.ai", pt, map[string]any{"nodeId": hostA.NodeID()})
		resp.Body.Close()
		if resp.StatusCode != http.StatusForbidden {
			t.Fatalf("proxy token case %d status = %d, want 403", i, resp.StatusCode)
		}
	}
	for _, body := range []map[string]any{
		{"nodeId": hostA.NodeID(), "allowProxy": true},
		{"nodeId": hostA.NodeID(), "allow_proxy": true},
	} {
		resp := postWSTicket(t, lv.url, "https://app.trygoat.ai", ownerBrowserTok, body)
		resp.Body.Close()
		if resp.StatusCode != http.StatusForbidden {
			t.Fatalf("proxy body %v status = %d, want 403", body, resp.StatusCode)
		}
	}

	// 4. Ticket reuse -> 4403 (single-use atomic consume), subprotocol never echoes ticket.
	{
		origin := "https://nightly.app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())

		ws1, resp1, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("first ticket dial failed: %v", err)
		}
		if got := resp1.Header.Get("Sec-WebSocket-Protocol"); got != WSTunnelSubprotocol {
			t.Fatalf("first dial subprotocol = %q, want %q", got, WSTunnelSubprotocol)
		}
		ws1.CloseNow()

		// Second use of same ticket MUST fail 4403 and MUST NOT echo ticket.
		ws2, resp2, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("reuse dial failed before close: %v", err)
		}
		defer ws2.CloseNow()
		if got := resp2.Header.Get("Sec-WebSocket-Protocol"); got != WSTunnelSubprotocol || strings.Contains(got, WSTicketSubprotocolPrefix) {
			t.Fatalf("reuse dial subprotocol = %q, want %q without ticket", got, WSTunnelSubprotocol)
		}
		if code := readClose(t, ws2); code != int(wire.CodeRelayAuth) {
			t.Fatalf("reused ticket close = %d, want %d", code, wire.CodeRelayAuth)
		}
	}

	// 5. Expired ticket -> 4403.
	{
		origin := "https://app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())
		clk.Add(DefaultWSTicketTTL + time.Second)
		ws, resp, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("expired ticket dial failed before close: %v", err)
		}
		defer ws.CloseNow()
		if got := resp.Header.Get("Sec-WebSocket-Protocol"); got != WSTunnelSubprotocol {
			t.Fatalf("expired dial subprotocol = %q, want %q", got, WSTunnelSubprotocol)
		}
		if code := readClose(t, ws); code != int(wire.CodeRelayAuth) {
			t.Fatalf("expired ticket close = %d, want %d", code, wire.CodeRelayAuth)
		}
	}

	// 6. Wrong nodeId -> 4403 (and consumes ticket so retrying on hostA also fails 4403).
	{
		origin := "https://nightly.app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())
		wsWrong, _, err := dialTunnelWithSubprotocols(t, lv.url, "/v2/tunnel/"+hostB.NodeID(),
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("wrong nodeId dial failed before close: %v", err)
		}
		defer wsWrong.CloseNow()
		if code := readClose(t, wsWrong); code != int(wire.CodeRelayAuth) {
			t.Fatalf("wrong nodeId close = %d, want %d", code, wire.CodeRelayAuth)
		}

		wsRetry, _, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("retry after wrong nodeId failed before close: %v", err)
		}
		defer wsRetry.CloseNow()
		if code := readClose(t, wsRetry); code != int(wire.CodeRelayAuth) {
			t.Fatalf("retry after wrong nodeId close = %d, want %d", code, wire.CodeRelayAuth)
		}
	}

	// 7. Foreign accountId -> 4404 zero presence oracle (identical for online hostA and offline node).
	{
		origin := "https://nightly.app.trygoat.ai"
		foreignTok := sign(Entitlement{
			AccountID:        "acct_beta",
			Tier:             "ultra",
			RelayAllowed:     true,
			BrowserWorkspace: true,
			Scopes:           []string{"client", "tunnel"},
		})
		for _, target := range []string{hostA.NodeID(), offlineNode.NodeID()} {
			minted := mintTicketOrFail(t, lv.url, origin, foreignTok, target)
			ws, resp, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
				[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
				http.Header{"Origin": []string{origin}})
			if err != nil {
				t.Fatalf("foreign account dial to %s failed before close: %v", target, err)
			}
			if got := resp.Header.Get("Sec-WebSocket-Protocol"); got != WSTunnelSubprotocol {
				ws.CloseNow()
				t.Fatalf("foreign dial subprotocol = %q, want %q", got, WSTunnelSubprotocol)
			}
			code := readClose(t, ws)
			ws.CloseNow()
			if code != int(wire.CodeOffline) {
				t.Fatalf("foreign account dial to %s close = %d, want %d (zero oracle)", target, code, wire.CodeOffline)
			}
		}
	}

	// 8. Query-string ticket/JWT MUST NEVER be accepted -> 4403.
	{
		origin := "https://nightly.app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())
		for _, path := range []string{
			minted.TunnelPath + "?ticket=" + minted.Ticket,
			minted.TunnelPath + "?ws_ticket=" + minted.Ticket,
			minted.TunnelPath + "?token=" + ownerBrowserTok,
			minted.TunnelPath + "?entitlement=" + ownerBrowserTok,
		} {
			ws, _, err := dialTunnelWithSubprotocols(t, lv.url, path, []string{WSTunnelSubprotocol}, nil)
			if err != nil {
				t.Fatalf("query auth dial %s failed before close: %v", path, err)
			}
			code := readClose(t, ws)
			ws.CloseNow()
			if code != int(wire.CodeRelayAuth) {
				t.Fatalf("query auth %s close = %d, want %d", path, code, wire.CodeRelayAuth)
			}
		}
	}

	// 9. Subprotocol echo NEVER contains "pen-ticket." even when "pen-v2" is omitted by client.
	{
		origin := "https://nightly.app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())
		ws, resp, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("ticket-only subprotocol dial failed: %v", err)
		}
		defer ws.CloseNow()
		if got := resp.Header.Get("Sec-WebSocket-Protocol"); got != "" {
			t.Fatalf("ticket-only subprotocol echoed %q, want empty (never echo pen-ticket.*)", got)
		}
	}

	// 10. Ticket presented on /v1/client/<nodeId> is rejected 4403.
	{
		origin := "https://nightly.app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())
		ws, _, err := dialTunnelWithSubprotocols(t, lv.url, "/v1/client/"+hostA.NodeID(),
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("ticket on /v1/client failed before close: %v", err)
		}
		defer ws.CloseNow()
		if code := readClose(t, ws); code != int(wire.CodeRelayAuth) {
			t.Fatalf("ticket on /v1/client close = %d, want %d", code, wire.CodeRelayAuth)
		}
	}

	// 11. Mismatched Origin on WS upgrade -> 4403.
	{
		minted := mintTicketOrFail(t, lv.url, "https://nightly.app.trygoat.ai", ownerBrowserTok, hostA.NodeID())
		ws, _, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{"https://evil.example"}})
		if err != nil {
			t.Fatalf("origin mismatch dial failed before close: %v", err)
		}
		defer ws.CloseNow()
		if code := readClose(t, ws); code != int(wire.CodeRelayAuth) {
			t.Fatalf("origin mismatch close = %d, want %d", code, wire.CodeRelayAuth)
		}
	}

	// 12. Missing/invalid Bearer or query params on POST /v2/ws-ticket -> 401 / 400.
	{
		respMissing := postWSTicket(t, lv.url, "https://nightly.app.trygoat.ai", "", map[string]any{"nodeId": hostA.NodeID()})
		respMissing.Body.Close()
		if respMissing.StatusCode != http.StatusUnauthorized {
			t.Fatalf("missing bearer status = %d, want 401", respMissing.StatusCode)
		}

		reqQ, err := http.NewRequest(http.MethodPost, lv.url+"/v2/ws-ticket?token="+ownerBrowserTok, bytes.NewReader([]byte(`{"nodeId":"`+hostA.NodeID()+`"}`)))
		if err != nil {
			t.Fatal(err)
		}
		reqQ.Header.Set("Origin", "https://nightly.app.trygoat.ai")
		reqQ.Header.Set("Authorization", "Bearer "+ownerBrowserTok)
		reqQ.Header.Set("Content-Type", "application/json")
		respQ, err := http.DefaultClient.Do(reqQ)
		if err != nil {
			t.Fatal(err)
		}
		respQ.Body.Close()
		if respQ.StatusCode != http.StatusBadRequest {
			t.Fatalf("query params on POST /v2/ws-ticket status = %d, want 400", respQ.StatusCode)
		}
	}

	// 13. Revoking entitlement JTI before ticket consume rejects the unused ticket with 4403.
	{
		origin := "https://nightly.app.trygoat.ai"
		revTok := sign(Entitlement{
			AccountID:        "acct_alpha",
			Tier:             "ultra",
			RelayAllowed:     true,
			BrowserWorkspace: true,
			Scopes:           []string{"client", "tunnel"},
			JTI:              "jti_revoke_before_use",
		})
		minted := mintTicketOrFail(t, lv.url, origin, revTok, hostA.NodeID())
		lv.s.RevokeEntitlement("jti_revoke_before_use", time.Time{})
		ws, _, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("revoked-before-use dial failed before close: %v", err)
		}
		defer ws.CloseNow()
		if code := readClose(t, ws); code != int(wire.CodeRelayAuth) {
			t.Fatalf("revoked-before-use ticket close = %d, want %d", code, wire.CodeRelayAuth)
		}
	}

	// 14. Concurrent single-use consume race: exactly 1 succeeds and all other racers get 4403.
	{
		origin := "https://nightly.app.trygoat.ai"
		minted := mintTicketOrFail(t, lv.url, origin, ownerBrowserTok, hostA.NodeID())
		const racers = 6
		results := make(chan int, racers)
		start := make(chan struct{})
		for range racers {
			go func() {
				<-start
				ws, _, err := dialTunnelWithSubprotocols(t, lv.url, minted.TunnelPath,
					[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + minted.Ticket},
					http.Header{"Origin": []string{origin}})
				if err != nil {
					results <- -1
					return
				}
				// Send a ping: the winner gets a pong; losers immediately get close 4403.
				ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
				defer cancel()
				_ = ws.Write(ctx, websocket.MessageText, []byte("ping"))
				typ, msg, rerr := ws.Read(ctx)
				if rerr == nil && typ == websocket.MessageText && string(msg) == "pong" {
					ws.CloseNow()
					results <- 0
					return
				}
				code := int(websocket.CloseStatus(rerr))
				ws.CloseNow()
				results <- code
			}()
		}
		close(start)
		wins, rejected := 0, 0
		for range racers {
			code := <-results
			switch code {
			case 0:
				wins++
			case int(wire.CodeRelayAuth):
				rejected++
			default:
				t.Fatalf("concurrent ticket racer unexpected result = %d", code)
			}
		}
		if wins != 1 || rejected != racers-1 {
			t.Fatalf("concurrent ticket consume: wins=%d rejected=%d, want wins=1 rejected=%d", wins, rejected, racers-1)
		}
	}
}

func TestWSTicketPerAccountCapIsolatesAccounts(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	lv.s.RequireBrowserWorkspaceClaim = true

	target := newID(t)
	sign := func(acct string) string {
		tok, err := SignEntitlement(priv, "k1", Entitlement{
			AccountID:        acct,
			Tier:             "ultra",
			RelayAllowed:     true,
			BrowserWorkspace: true,
			Scopes:           []string{"client", "tunnel"},
			ExpiresAt:        clk.Now().Add(time.Hour).Unix(),
			Issuer:           "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	tokA := sign("acct_flooder")
	tokB := sign("acct_innocent")
	origin := "https://nightly.app.trygoat.ai"

	// Account A fills its full per-account quota (DefaultMaxWSTicketsPerAccount = 64).
	for i := range DefaultMaxWSTicketsPerAccount {
		resp := postWSTicket(t, lv.url, origin, tokA, map[string]any{"nodeId": target.NodeID()})
		resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("account A mint #%d status = %d, want 200", i+1, resp.StatusCode)
		}
	}

	// Account A's 65th concurrent pending ticket MUST be rejected with 429.
	respOver := postWSTicket(t, lv.url, origin, tokA, map[string]any{"nodeId": target.NodeID()})
	respOver.Body.Close()
	if respOver.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("account A over-cap mint status = %d, want 429", respOver.StatusCode)
	}

	// Account B MUST remain completely unaffected and mint cleanly with 200!
	respB := postWSTicket(t, lv.url, origin, tokB, map[string]any{"nodeId": target.NodeID()})
	respB.Body.Close()
	if respB.StatusCode != http.StatusOK {
		t.Fatalf("account B mint while A is capped status = %d, want 200", respB.StatusCode)
	}

	// Advancing past TTL prunes A's expired tickets so A can mint again cleanly.
	clk.Add(DefaultWSTicketTTL + time.Second)
	respAfter := postWSTicket(t, lv.url, origin, tokA, map[string]any{"nodeId": target.NodeID()})
	respAfter.Body.Close()
	if respAfter.StatusCode != http.StatusOK {
		t.Fatalf("account A mint after TTL prune status = %d, want 200", respAfter.StatusCode)
	}
}

func TestWSTicketAndClientNodePinnedEntitlementBinding(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	lv.s.RequireBrowserWorkspaceClaim = true

	hostA := newID(t)
	hostB := newID(t)

	sign := func(e Entitlement) string {
		if e.ExpiresAt == 0 {
			e.ExpiresAt = clk.Now().Add(time.Hour).Unix()
		}
		if e.Issuer == "" {
			e.Issuer = "https://auth.trygoat.ai"
		}
		tok, err := SignEntitlement(priv, "k1", e)
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	// Bring both hostA and hostB online under acct_owner.
	for _, host := range []struct {
		id  *ident.Identity
		jti string
	}{
		{hostA, "jti_up_a"},
		{hostB, "jti_up_b"},
	} {
		upTok := sign(Entitlement{
			AccountID:    "acct_owner",
			NodeID:       host.id.NodeID(),
			Tier:         "ultra",
			RelayAllowed: true,
			Scopes:       []string{"uplink", "client", "control"},
			JTI:          host.jti,
		})
		_ = lv.uplinkWithAuth(t, host.id, "Authorization", "Bearer "+upTok, "")
	}

	pinnedHostATok := sign(Entitlement{
		AccountID:        "acct_owner",
		NodeID:           hostA.NodeID(),
		Tier:             "ultra",
		RelayAllowed:     true,
		BrowserWorkspace: true,
		Scopes:           []string{"client", "tunnel", "control"},
		JTI:              "jti_pinned_a",
	})
	acctWideTok := sign(Entitlement{
		AccountID:        "acct_owner",
		Tier:             "ultra",
		RelayAllowed:     true,
		BrowserWorkspace: true,
		Scopes:           []string{"client", "tunnel", "control"},
		JTI:              "jti_acct_wide",
	})
	origin := "https://nightly.app.trygoat.ai"

	// (a) POST /v2/ws-ticket: node-pinned token for hostA -> hostB MUST be 403; hostA -> 200;
	// account-wide token (NodeID == "") -> 200 for both hostA and hostB.
	respMismatch := postWSTicket(t, lv.url, origin, pinnedHostATok, map[string]any{"nodeId": hostB.NodeID()})
	respMismatch.Body.Close()
	if respMismatch.StatusCode != http.StatusForbidden {
		t.Fatalf("node-pinned hostA token minting ticket for hostB status = %d, want 403", respMismatch.StatusCode)
	}
	ticketPinnedA := mintTicketOrFail(t, lv.url, origin, pinnedHostATok, hostA.NodeID())
	_ = mintTicketOrFail(t, lv.url, origin, acctWideTok, hostA.NodeID())
	ticketAcctWideB := mintTicketOrFail(t, lv.url, origin, acctWideTok, hostB.NodeID())

	// (b) Minted tickets succeed on their matching target nodes (pinned hostA -> hostA; account-wide -> hostB).
	for _, tc := range []struct {
		name   string
		minted wsTicketResponse
	}{
		{"pinned-same-node-ticket", ticketPinnedA},
		{"acct-wide-other-node-ticket", ticketAcctWideB},
	} {
		ws, _, err := dialTunnelWithSubprotocols(t, lv.url, tc.minted.TunnelPath,
			[]string{WSTunnelSubprotocol, WSTicketSubprotocolPrefix + tc.minted.Ticket},
			http.Header{"Origin": []string{origin}})
		if err != nil {
			t.Fatalf("%s dial failed: %v", tc.name, err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		_ = ws.Write(ctx, websocket.MessageText, []byte("ping"))
		typ, msg, rerr := ws.Read(ctx)
		cancel()
		ws.CloseNow()
		if rerr != nil || typ != websocket.MessageText || string(msg) != "pong" {
			t.Fatalf("%s expected pong, got typ=%v msg=%q err=%v", tc.name, typ, string(msg), rerr)
		}
	}

	// (c) Defense-in-depth consumeWSTicket rejects entry whose ent.NodeID != nodeID even if entry.nodeID matches.
	{
		rawTicket, _, errStatus, errMsg := lv.s.mintWSTicket(&Entitlement{
			AccountID:        "acct_owner",
			NodeID:           hostA.NodeID(),
			Tier:             "ultra",
			RelayAllowed:     true,
			BrowserWorkspace: true,
			Scopes:           []string{"client", "tunnel"},
			ExpiresAt:        clk.Now().Add(time.Hour).Unix(),
		}, hostB.NodeID(), origin, clk.Now())
		if errStatus != 0 {
			t.Fatalf("mintWSTicket setup failed: %d %s", errStatus, errMsg)
		}
		req, err := http.NewRequest(http.MethodGet, lv.url+"/v2/tunnel/"+hostB.NodeID(), nil)
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Origin", origin)
		_, code, reason := lv.s.consumeWSTicket(req, rawTicket, hostB.NodeID())
		if code != wire.CodeRelayAuth {
			t.Fatalf("consumeWSTicket mismatched ent.NodeID code = %d (%q), want %d", code, reason, wire.CodeRelayAuth)
		}
	}
}

func TestWSTicketPreAuthSourceIPRateLimit(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk.Now,
	}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	lv.s.RequireBrowserWorkspaceClaim = true

	target := newID(t)
	origin := "https://nightly.app.trygoat.ai"
	validTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:        "acct_owner",
		Tier:             "ultra",
		RelayAllowed:     true,
		BrowserWorkspace: true,
		Scopes:           []string{"client", "tunnel"},
		ExpiresAt:        clk.Now().Add(time.Hour).Unix(),
		Issuer:           "https://auth.trygoat.ai",
	})
	if err != nil {
		t.Fatal(err)
	}

	// Unauthenticated / invalid-bearer flood from one source IP MUST hit 429 before Ed25519 verify.
	got429 := false
	for range 150 {
		resp := postWSTicket(t, lv.url, origin, "invalid.jwt.token", map[string]any{"nodeId": target.NodeID()})
		resp.Body.Close()
		if resp.StatusCode == http.StatusTooManyRequests {
			if ra := resp.Header.Get("Retry-After"); ra != "1" {
				t.Fatalf("429 Retry-After = %q, want 1", ra)
			}
			if acao := resp.Header.Get("Access-Control-Allow-Origin"); acao != origin {
				t.Fatalf("429 ACAO = %q, want %q", acao, origin)
			}
			got429 = true
			break
		}
	}
	if !got429 {
		t.Fatal("POST /v2/ws-ticket accepted 150 invalid-bearer requests from one IP without returning 429")
	}

	// CORS preflight OPTIONS MUST continue succeeding (204) even while POST is rate-limited.
	optReq, err := http.NewRequest(http.MethodOptions, lv.url+"/v2/ws-ticket", nil)
	if err != nil {
		t.Fatal(err)
	}
	optReq.Header.Set("Origin", origin)
	optResp, err := http.DefaultClient.Do(optReq)
	if err != nil {
		t.Fatal(err)
	}
	optResp.Body.Close()
	if optResp.StatusCode != http.StatusNoContent {
		t.Fatalf("OPTIONS while rate-limited status = %d, want 204", optResp.StatusCode)
	}

	// Advancing the clock refills the source IP bucket so a legitimate POST succeeds again.
	clk.Add(5 * time.Second)
	_ = mintTicketOrFail(t, lv.url, origin, validTok, target.NodeID())

	// Custom WSTicketRatePerIP / WSTicketBurstPerIP and per-source IP isolation via TrustProxyCIDRs.
	lv2, clk2 := meterLive(t, 1<<20)
	lv2.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.trygoat.ai",
		Now:    clk2.Now,
	}
	lv2.s.RequireEntitlement = true
	lv2.s.EnableV2Tunnel = true
	lv2.s.RequireBrowserWorkspaceClaim = true
	lv2.s.WSTicketRatePerIP = 1
	lv2.s.WSTicketBurstPerIP = 2
	lv2.s.TrustProxyCIDRs = []netip.Prefix{netip.MustParsePrefix("127.0.0.0/8"), netip.MustParsePrefix("::1/128")}

	postFromIP := func(ip string) int {
		payload, _ := json.Marshal(map[string]any{"nodeId": target.NodeID()})
		req, err := http.NewRequest(http.MethodPost, lv2.url+"/v2/ws-ticket", bytes.NewReader(payload))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Origin", origin)
		req.Header.Set("Authorization", "Bearer "+validTok)
		req.Header.Set("X-Forwarded-For", ip)
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		return resp.StatusCode
	}

	if got := postFromIP("198.51.100.10"); got != http.StatusOK {
		t.Fatalf("ip1 req #1 status = %d, want 200", got)
	}
	if got := postFromIP("198.51.100.10"); got != http.StatusOK {
		t.Fatalf("ip1 req #2 status = %d, want 200", got)
	}
	if got := postFromIP("198.51.100.10"); got != http.StatusTooManyRequests {
		t.Fatalf("ip1 req #3 status = %d, want 429", got)
	}
	// A distinct client IP behind the trusted proxy stays completely unaffected.
	if got := postFromIP("198.51.100.20"); got != http.StatusOK {
		t.Fatalf("ip2 req #1 while ip1 limited status = %d, want 200", got)
	}
}
