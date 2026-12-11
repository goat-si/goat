package relayserver

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func observeCounts(t *testing.T, s *Server, token string) map[string]uint64 {
	t.Helper()
	req := httptest.NewRequest("GET", "/entitlement/observe", nil)
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	rec := httptest.NewRecorder()
	s.AdminHandler().ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("observe status=%d want 200", rec.Code)
	}
	var counts map[string]uint64
	if err := json.Unmarshal(rec.Body.Bytes(), &counts); err != nil {
		t.Fatal(err)
	}
	return counts
}

func TestEntitlementObserveAdminAuthorization(t *testing.T) {
	s := &Server{}
	req := httptest.NewRequest("GET", "/entitlement/observe", nil)
	rec := httptest.NewRecorder()
	s.AdminHandler().ServeHTTP(rec, req)
	if rec.Code != 404 {
		t.Fatalf("without configured token status=%d", rec.Code)
	}
	s.RevocationAdminToken = "secret"
	rec = httptest.NewRecorder()
	s.AdminHandler().ServeHTTP(rec, req)
	if rec.Code != 401 {
		t.Fatalf("without token status=%d want 401", rec.Code)
	}
	req.Header.Set("Authorization", "Bearer wrong")
	rec = httptest.NewRecorder()
	s.AdminHandler().ServeHTTP(rec, req)
	if rec.Code != 403 {
		t.Fatalf("wrong token status=%d want 403", rec.Code)
	}
	observeCounts(t, s, "secret")
}

func TestEntitlementObserveAnonymousUplink(t *testing.T) {
	lv := newLive(t, Limits{})
	lv.s.Entitlements = &EntitlementVerifier{}
	lv.s.RevocationAdminToken = "secret"
	lv.uplinkWithAuth(t, newID(t), "", "", "")
	got := observeCounts(t, lv.s, "secret")
	if got["admittedUplinks"] != 1 {
		t.Fatalf("admittedUplinks=%d want 1", got["admittedUplinks"])
	}
}

func TestEntitlementObserveRequiredRefusals(t *testing.T) {
	lv := newLive(t, Limits{})
	lv.s.Entitlements = &EntitlementVerifier{}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	lv.s.RevocationAdminToken = "secret"
	id := newID(t)
	u, _ := wire.WebSocketURL(lv.url, "/v1/node/"+id.NodeID())
	_, resp, err := websocket.Dial(context.Background(), u, nil)
	if err == nil || resp == nil || resp.StatusCode != 403 {
		t.Fatalf("uplink response=%v err=%v", resp, err)
	}
	u, _ = wire.WebSocketURL(lv.url, "/v1/client/"+id.NodeID())
	ws, _, err := websocket.Dial(context.Background(), u, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.CloseNow()
	_, _, err = ws.Read(context.Background())
	if websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeNotAdmitted) {
		t.Fatalf("client close=%v", err)
	}
	u, _ = wire.WebSocketURL(lv.url, "/v2/tunnel/"+id.NodeID())
	tunnel, _, err := websocket.Dial(context.Background(), u, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer tunnel.CloseNow()
	_, _, err = tunnel.Read(context.Background())
	if websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeNotAdmitted) {
		t.Fatalf("tunnel close=%v", err)
	}
	got := observeCounts(t, lv.s, "secret")
	if got["refusedUplinks"] != 1 || got["refusedClients"] != 1 || got["refusedTunnels"] != 1 {
		t.Fatalf("refused counts=%v", got)
	}
}

func TestEntitlementObserveClientTunnelAndInvalidToken(t *testing.T) {
	lv := newLive(t, Limits{})
	lv.s.Entitlements = &EntitlementVerifier{}
	lv.s.EnableV2Tunnel = true
	lv.s.RevocationAdminToken = "secret"
	id := newID(t)
	lv.uplinkWithAuth(t, id, "", "", "")
	for _, path := range []string{"/v1/client/", "/v2/tunnel/"} {
		ws := lv.dial(path + id.NodeID())
		if ws == nil {
			t.Fatalf("anonymous %s was refused", path)
		}
		defer ws.CloseNow()
	}
	deadline := time.Now().Add(failsafe)
	for {
		got := observeCounts(t, lv.s, "secret")
		if got["admittedClients"] == 1 && got["admittedTunnels"] == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("admitted counts=%v", got)
		}
		time.Sleep(time.Millisecond) // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
	}
	u, _ := wire.WebSocketURL(lv.url, "/v1/node/"+id.NodeID())
	_, resp, err := websocket.Dial(context.Background(), u, &websocket.DialOptions{HTTPHeader: http.Header{"Authorization": []string{"Bearer invalid"}}})
	if err == nil || resp == nil || resp.StatusCode != http.StatusForbidden {
		t.Fatalf("invalid token response=%v err=%v", resp, err)
	}
	if got := observeCounts(t, lv.s, "secret"); got["admittedUplinks"] != 1 {
		t.Fatalf("invalid token changed counts: %v", got)
	}
}

func TestEntitlementObserveCountsOnlyWithVerifier(t *testing.T) {
	lv := newLive(t, Limits{})
	lv.s.RevocationAdminToken = "secret"
	lv.uplinkWithAuth(t, newID(t), "", "", "")
	if got := observeCounts(t, lv.s, "secret"); got["admittedUplinks"] != 0 {
		t.Fatalf("unconfigured verifier counts=%v", got)
	}
}

func TestEntitlementObserveTrafficSummary(t *testing.T) {
	lv, _, log := trafficLive(t)
	lv.s.Entitlements = &EntitlementVerifier{}
	lv.uplinkWithAuth(t, newID(t), "", "", "")
	lv.s.Summarize()
	lines := log.lines(t, "relay")
	if len(lines) == 0 {
		t.Fatal("no relay summary for anonymous uplink")
	}
	counts, ok := lines[len(lines)-1]["entitlementObserve"].(map[string]any)
	if !ok || counts["admittedUplinks"] != float64(1) {
		t.Fatalf("observe summary=%v", lines)
	}
}
