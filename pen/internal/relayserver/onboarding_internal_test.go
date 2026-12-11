package relayserver

import (
	"context"
	"crypto/ed25519"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestOnboardingSockets(t *testing.T) {
	for _, room := range []string{"", "mesh_test"} {
		t.Run("room="+room, func(t *testing.T) {
			pub, priv := genEd25519(t)
			lv, clk := meterLive(t, 1<<20)
			lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: "https://auth.trygoat.ai", Now: clk.Now, ExpectedRoom: room}
			lv.s.RequireEntitlement = true
			lv.s.EnableV2Tunnel = true
			id := newID(t)
			sign := func(e Entitlement) string {
				t.Helper()
				e.Room = room
				e.Issuer = "https://auth.trygoat.ai"
				if e.IssuedAt == 0 {
					e.IssuedAt = clk.Now().Unix()
				}
				if e.ExpiresAt == 0 {
					e.ExpiresAt = clk.Now().Add(10 * time.Minute).Unix()
				}
				tok, err := SignEntitlement(priv, "k1", e)
				if err != nil {
					t.Fatal(err)
				}
				return tok
			}
			up := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+sign(Entitlement{AccountID: "acct_a", NodeID: id.NodeID(), Tier: "free", RelayAllowed: true, Scopes: []string{"uplink"}}), "")
			joiner := newID(t).NodeID()
			tok := sign(Entitlement{AccountID: "acct_a", NodeID: joiner, Tier: "free", Scopes: []string{"account", "onboarding", "control"}})
			headers := http.Header{"Authorization": []string{"Bearer " + tok}}
			for _, prefix := range []string{"/v1/client/", "/v2/tunnel/"} {
				t.Run(prefix, func(t *testing.T) {
					req := httptest.NewRequest(http.MethodGet, "/", nil)
					req.Header = headers.Clone()
					if _, code, reason := lv.s.verifyClientEntitlement(req); code != 0 {
						t.Fatalf("onboarding denied: %d %s", code, reason)
					}
					ws, _, err := dialWSRaw(t, lv.url, prefix+id.NodeID()+"?channel=control", headers)
					if err != nil {
						t.Fatal(err)
					}
					defer ws.CloseNow()
					if prefix == "/v2/tunnel/" {
						sendFrame(t, ws, wire.Frame{Type: wire.FrameOpen, SID: 7})
					}
					sid := up.nextOpen(t)
					up.data(t, sid, 16)
					if prefix == "/v2/tunnel/" {
						f := readFrame(t, ws)
						if f.Type != wire.FrameData || f.SID != 7 || len(f.Payload) != 16 {
							t.Fatalf("bad tunnel data: %+v", f)
						}
					} else {
						receive(t, ws, 16)
					}
					payload := []byte("join request")
					if prefix == "/v2/tunnel/" {
						sendFrame(t, ws, wire.Frame{Type: wire.FrameData, SID: 7, Payload: payload})
					} else if err := ws.Write(context.Background(), websocket.MessageBinary, payload); err != nil {
						t.Fatal(err)
					}
					if f := up.nextFrame(t, sid); f.Type != wire.FrameData || string(f.Payload) != string(payload) {
						t.Fatalf("join request not forwarded: %+v", f)
					}
					if u, ok := lv.s.Usage("acct_a"); !ok || u.ControlFree != 0 || u.Used == 0 {
						t.Fatalf("onboarding must be metered: %+v, ok=%v", u, ok)
					}
				})
			}
			other := sign(Entitlement{AccountID: "acct_b", NodeID: joiner, Tier: "free", Scopes: []string{"account", "onboarding"}})
			for _, prefix := range []string{"/v1/client/", "/v2/tunnel/"} {
				t.Run("cross"+prefix, func(t *testing.T) {
					assertWSClosedWith(t, lv.url, prefix+id.NodeID(), http.Header{"Authorization": []string{"Bearer " + other}}, int(wire.CodeOffline))
				})
			}
			// Only the sign-in's onboarding capability counts: a waitlist or relay-disabled account token ("account" alone),
			// a wildcard, one without the node it was issued to, or one that lives longer than an onboarding is refused.
			now := clk.Now()
			for name, e := range map[string]Entitlement{
				"no-scopes":    {AccountID: "acct_a", NodeID: joiner, Tier: "waitlist"},
				"anonymous":    {AccountID: "acct_a", NodeID: joiner, Tier: "anonymous", Scopes: []string{"account", "onboarding"}},
				"account-only": {AccountID: "acct_a", NodeID: joiner, Tier: "waitlist", Scopes: []string{"account"}},
				"wildcard":     {AccountID: "acct_a", NodeID: joiner, Tier: "free", Scopes: []string{"*"}},
				"no-node":      {AccountID: "acct_a", Tier: "free", Scopes: []string{"account", "onboarding"}},
				"long-lived":   {AccountID: "acct_a", NodeID: joiner, Tier: "free", Scopes: []string{"account", "onboarding"}, IssuedAt: now.Unix(), ExpiresAt: now.Add(time.Hour).Unix()},
			} {
				t.Run("invalid-"+name, func(t *testing.T) {
					assertWSClosedWith(t, lv.url, "/v1/client/"+id.NodeID(), http.Header{"Authorization": []string{"Bearer " + sign(e)}}, int(wire.CodeNotAdmitted))
				})
			}
			t.Run("uplink", func(t *testing.T) {
				ws, resp, err := dialWSRaw(t, lv.url, "/v1/node/"+id.NodeID(), headers)
				if err == nil {
					ws.CloseNow()
					t.Fatal("onboarding uplink accepted")
				}
				if resp == nil || resp.StatusCode != http.StatusForbidden {
					t.Fatalf("uplink status %v: %v", resp, err)
				}
			})
			t.Run("ticket", func(t *testing.T) {
				resp := postWSTicket(t, lv.url, "", tok, map[string]any{"nodeId": id.NodeID()})
				defer resp.Body.Close()
				if resp.StatusCode != http.StatusForbidden {
					t.Fatalf("ticket status %d", resp.StatusCode)
				}
			})
			t.Run("account-room", func(t *testing.T) {
				ws, resp, err := dialWSRaw(t, lv.url, "/v1/account-room/acct_a", headers)
				if err == nil {
					ws.CloseNow()
					t.Fatal("account room accepted onboarding")
				}
				if resp == nil || resp.StatusCode != http.StatusForbidden {
					t.Fatalf("account room status %v: %v", resp, err)
				}
			})
		})
	}
}

func TestOnboardingObserveAnonymousUplink(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: "https://auth.trygoat.ai", Now: clk.Now}
	lv.s.EnableV2Tunnel = true
	id := newID(t)
	lv.uplinkWithAuth(t, id, "", "", "")
	tok, err := SignEntitlement(priv, "k1", Entitlement{AccountID: "acct_a", NodeID: newID(t).NodeID(), Tier: "free", Scopes: []string{"account", "onboarding"},
		IssuedAt: clk.Now().Unix(), ExpiresAt: clk.Now().Add(10 * time.Minute).Unix(), Issuer: "https://auth.trygoat.ai"})
	if err != nil {
		t.Fatal(err)
	}
	for _, prefix := range []string{"/v1/client/", "/v2/tunnel/"} {
		t.Run(prefix, func(t *testing.T) {
			assertWSClosedWith(t, lv.url, prefix+id.NodeID(), http.Header{"Authorization": []string{"Bearer " + tok}}, int(wire.CodeOffline))
		})
	}
}

func TestOnboardingRevocationAndExpiry(t *testing.T) {
	pub, priv := genEd25519(t)
	lv := newLive(t, DefaultLimits())
	lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: "https://auth.trygoat.ai", Skew: time.Millisecond}
	lv.s.RequireEntitlement = true
	lv.s.EnableV2Tunnel = true
	id := newID(t)
	sign := func(e Entitlement) string {
		t.Helper()
		e.AccountID = "acct_a"
		e.Issuer = "https://auth.trygoat.ai"
		tok, err := SignEntitlement(priv, "k1", e)
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}
	up := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+sign(Entitlement{NodeID: id.NodeID(), Tier: "free", RelayAllowed: true, Scopes: []string{"uplink"}, ExpiresAt: time.Now().Add(time.Hour).Unix()}), "")
	for _, mode := range []string{"revoke", "expire"} {
		t.Run(mode, func(t *testing.T) {
			exp := time.Now().Add(10 * time.Minute)
			if mode == "expire" {
				exp = time.Now().Add(2 * time.Second)
			}
			tok := sign(Entitlement{NodeID: newID(t).NodeID(), Tier: "free", Scopes: []string{"account", "onboarding"}, JTI: "onboarding_" + mode,
				IssuedAt: time.Now().Unix(), ExpiresAt: exp.Unix()})
			headers := http.Header{"Authorization": []string{"Bearer " + tok}}
			req := httptest.NewRequest(http.MethodGet, "/", nil)
			req.Header = headers.Clone()
			if _, code, reason := lv.s.verifyClientEntitlement(req); code != 0 {
				t.Fatalf("onboarding denied: %d %s", code, reason)
			}
			client, _, err := dialWSRaw(t, lv.url, "/v1/client/"+id.NodeID(), headers)
			if err != nil {
				t.Fatal(err)
			}
			defer client.CloseNow()
			sid := up.nextOpen(t)
			up.data(t, sid, 1)
			receive(t, client, 1)
			tunnel, _, err := dialWSRaw(t, lv.url, "/v2/tunnel/"+id.NodeID(), headers)
			if err != nil {
				t.Fatal(err)
			}
			defer tunnel.CloseNow()
			sendFrame(t, tunnel, wire.Frame{Type: wire.FrameOpen, SID: 1})
			sid2 := up.nextOpen(t)
			up.data(t, sid2, 1)
			readFrame(t, tunnel)
			if mode == "revoke" {
				lv.s.RevokeEntitlement("onboarding_revoke", time.Now().Add(time.Hour))
			}
			for _, ws := range []*websocket.Conn{client, tunnel} {
				if got := readClose(t, ws); got != int(wire.CodeRelayAuth) {
					t.Fatalf("%s close %d, want 4403", mode, got)
				}
			}
		})
	}
}
