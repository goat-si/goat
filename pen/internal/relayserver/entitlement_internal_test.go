package relayserver

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func genEd25519(t *testing.T) (ed25519.PublicKey, ed25519.PrivateKey) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	return pub, priv
}

// uplinkWithAuth dials /v1/node/<nodeId> carrying an entitlement token via header or query,
// completes the Ed25519 challenge-response, and returns a liveNode.
func (lv *live) uplinkWithAuth(t *testing.T, id *ident.Identity, headerName, headerVal, queryTok string) *liveNode {
	t.Helper()
	u, err := wire.WebSocketURL(lv.url, "/v1/node/"+id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	if queryTok != "" {
		u += "?entitlement=" + queryTok
	}
	var opts *websocket.DialOptions
	if headerName != "" {
		opts = &websocket.DialOptions{HTTPHeader: http.Header{headerName: []string{headerVal}}}
	}
	ws, resp, err := websocket.Dial(context.Background(), u, opts)
	if err != nil {
		status := 0
		if resp != nil {
			status = resp.StatusCode
		}
		t.Fatalf("uplink dial failed (status %d): %v", status, err)
	}
	ws.SetReadLimit(-1)
	t.Cleanup(func() { ws.CloseNow() })
	origin, _ := wire.RelayOrigin(lv.url)
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	_, ch, err := ws.Read(ctx)
	if err != nil {
		t.Fatalf("read challenge: %v", err)
	}
	sig := ed25519.Sign(id.SignPriv, wire.ChallengeMessage(origin, id.NodeID(), ch))
	ans := append(append([]byte(nil), id.SignPub...), sig...)
	if err := ws.Write(ctx, websocket.MessageBinary, ans); err != nil {
		t.Fatalf("write answer: %v", err)
	}
	// Wait until the relay marks the node online.
	deadline := time.Now().Add(failsafe)
	for !lv.s.Online(id.NodeID()) {
		if time.Now().After(deadline) {
			t.Fatalf("node %s did not come online", id.NodeID())
		}
		time.Sleep(5 * time.Millisecond)
	}
	n := &liveNode{
		id:     id,
		ws:     ws,
		opened: make(chan uint32, 256),
		frames: make(chan wire.Frame, 256),
		pongs:  make(chan struct{}, 16),
		texts:  make(chan string, 16),
		end:    make(chan error, 1),
	}
	go func() {
		for {
			typ, p, err := ws.Read(context.Background())
			if err != nil {
				n.end <- err
				return
			}
			if typ == websocket.MessageText {
				if string(p) == "pong" {
					select {
					case n.pongs <- struct{}{}:
					default:
					}
				} else {
					select {
					case n.texts <- string(p):
					default:
					}
				}
				continue
			}
			f, err := wire.DecodeFrame(p)
			if err != nil {
				continue
			}
			if f.Type == wire.FrameOpen {
				n.mu.Lock()
				n.opens = append(n.opens, f.SID)
				n.mu.Unlock()
				select {
				case n.opened <- f.SID:
				default:
				}
				continue
			}
			select {
			case n.frames <- f:
			default:
			}
		}
	}()
	return n
}

func TestEntitlementVerifierChecksSignatureClaimsAndRejections(t *testing.T) {
	pub, priv := genEd25519(t)
	_, otherPriv := genEd25519(t)
	now := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)

	v := &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
		Skew:   60 * time.Second,
		Now:    func() time.Time { return now },
	}

	validEnt := Entitlement{
		AccountID:    "acct_01J9XYZ",
		Tier:         "pro",
		CapBytes:     50 << 20,
		ControlRate:  16 << 10,
		ControlBurst: 64 << 20,
		RelayAllowed: true,
		IssuedAt:     now.Add(-time.Minute).Unix(),
		NotBefore:    now.Add(-time.Minute).Unix(),
		ExpiresAt:    now.Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	}
	tok, err := SignEntitlement(priv, "k1", validEnt)
	if err != nil {
		t.Fatal(err)
	}
	got, err := v.Verify(tok)
	if err != nil {
		t.Fatalf("Verify valid token: %v", err)
	}
	if got.AccountID != "acct_01J9XYZ" || got.Tier != "pro" || got.CapBytes != 50<<20 || got.KeyID != "k1" || !got.CanRelay() {
		t.Fatalf("unexpected verified entitlement: %+v", got)
	}

	// Sub-only fallback works when accountId is omitted.
	subOnly := validEnt
	subOnly.AccountID = ""
	subOnly.Sub = "acct_sub_only"
	subTok, err := SignEntitlement(priv, "k1", subOnly)
	if err != nil {
		t.Fatal(err)
	}
	if gotSub, err := v.Verify(subTok); err != nil || gotSub.AccountID != "acct_sub_only" {
		t.Fatalf("sub-only entitlement: got %+v err %v", gotSub, err)
	}

	// Wrong alg ("HS256" and "none").
	parts := strings.Split(tok, ".")
	badAlgHdr, _ := json.Marshal(jwsHeader{Alg: "HS256", Typ: "JWT", Kid: "k1"})
	badAlgTok := rawURLB64.EncodeToString(badAlgHdr) + "." + parts[1] + "." + parts[2]
	if _, err := v.Verify(badAlgTok); !errors.Is(err, ErrEntitlementMalformed) {
		t.Fatalf("wrong alg: got %v, want ErrEntitlementMalformed", err)
	}

	// Unknown kid.
	unkTok, _ := SignEntitlement(priv, "unknown-kid", validEnt)
	if _, err := v.Verify(unkTok); !errors.Is(err, ErrEntitlementUntrusted) {
		t.Fatalf("unknown kid: got %v, want ErrEntitlementUntrusted", err)
	}

	// Wrong signing key.
	wrongKeyTok, _ := SignEntitlement(otherPriv, "k1", validEnt)
	if _, err := v.Verify(wrongKeyTok); !errors.Is(err, ErrEntitlementUntrusted) {
		t.Fatalf("wrong signing key: got %v, want ErrEntitlementUntrusted", err)
	}

	// Tampered payload.
	tamperedPay := []byte(parts[1])
	tamperedPay[len(tamperedPay)-1] ^= 1
	tamperedTok := parts[0] + "." + string(tamperedPay) + "." + parts[2]
	if _, err := v.Verify(tamperedTok); err == nil {
		t.Fatal("tampered payload was accepted")
	}

	// Expired beyond skew.
	expEnt := validEnt
	expEnt.ExpiresAt = now.Add(-2 * time.Minute).Unix()
	expTok, _ := SignEntitlement(priv, "k1", expEnt)
	if _, err := v.Verify(expTok); !errors.Is(err, ErrEntitlementExpired) {
		t.Fatalf("expired token: got %v, want ErrEntitlementExpired", err)
	}

	// Not yet valid (nbf beyond skew).
	nbfEnt := validEnt
	nbfEnt.NotBefore = now.Add(2 * time.Minute).Unix()
	nbfTok, _ := SignEntitlement(priv, "k1", nbfEnt)
	if _, err := v.Verify(nbfTok); !errors.Is(err, ErrEntitlementExpired) {
		t.Fatalf("future nbf: got %v, want ErrEntitlementExpired", err)
	}

	// Wrong issuer.
	issEnt := validEnt
	issEnt.Issuer = "https://other.example"
	issTok, _ := SignEntitlement(priv, "k1", issEnt)
	if _, err := v.Verify(issTok); !errors.Is(err, ErrEntitlementIssuer) {
		t.Fatalf("wrong issuer: got %v, want ErrEntitlementIssuer", err)
	}

	// Invalid accountId / conflicting accountId & sub / out-of-range capBytes / negative controlRate.
	for name, bad := range map[string]Entitlement{
		"empty account":      {ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"traversal account":  {AccountID: "acct..bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"at-sign account":    {AccountID: "user@example.com", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"leading punct":      {AccountID: "-acct_1", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"whitespace account": {AccountID: "acct 1", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"conflicting sub":    {AccountID: "acct_a", Sub: "acct_b", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"cap out of range":   {AccountID: "acct_ok", CapBytes: maxCount + 1, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"negative rate":      {AccountID: "acct_ok", ControlRate: -5, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"negative burst":     {AccountID: "acct_ok", ControlBurst: -1, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
	} {
		bt, err := SignEntitlement(priv, "k1", bad)
		if err != nil {
			t.Fatalf("%s sign: %v", name, err)
		}
		if _, err := v.Verify(bt); !errors.Is(err, ErrEntitlementMalformed) {
			t.Fatalf("%s: got %v, want ErrEntitlementMalformed", name, err)
		}
	}

	// ExpectedAudience enforcement.
	vAud := &EntitlementVerifier{
		Keys:             v.Keys,
		Issuer:           v.Issuer,
		Skew:             v.Skew,
		Now:              v.Now,
		ExpectedAudience: "wss://relay.example",
	}
	if _, err := vAud.Verify(tok); !errors.Is(err, ErrEntitlementAudience) {
		t.Fatalf("missing aud: got %v, want ErrEntitlementAudience", err)
	}
	audEnt := validEnt
	audEnt.Audience = "wss://other.example"
	badAudTok, _ := SignEntitlement(priv, "k1", audEnt)
	if _, err := vAud.Verify(badAudTok); !errors.Is(err, ErrEntitlementAudience) {
		t.Fatalf("wrong aud: got %v, want ErrEntitlementAudience", err)
	}
	audEnt.Audience = "wss://relay.example"
	goodAudTok, _ := SignEntitlement(priv, "k1", audEnt)
	if _, err := vAud.Verify(goodAudTok); err != nil {
		t.Fatalf("matching aud failed: %v", err)
	}

	// ValidAccountID canonicalization matches Rust (1..=128, [A-Za-z0-9][A-Za-z0-9._:-]*, no "..", no "@").
	for _, good := range []string{"a", "0", "acct_01:abc-2.3", strings.Repeat("a", 128)} {
		if !ValidAccountID(good) {
			t.Fatalf("ValidAccountID(%q) = false, want true", good)
		}
	}
	for _, badID := range []string{"", "_acct", "-acct", ".acct", ":acct", "a@b", "acct..1", "acct\n1", strings.Repeat("a", 129)} {
		if ValidAccountID(badID) {
			t.Fatalf("ValidAccountID(%q) = true, want false", badID)
		}
	}

	// Anonymous tier cannot relay even if RelayAllowed is true.
	anonEnt := validEnt
	anonEnt.Tier = "anonymous"
	if anonEnt.CanRelay() {
		t.Fatal("anonymous tier must not be allowed to relay")
	}
}

// Multiple nodes belonging to the same accountId share one billing account, one monthly cap,
// and one control bucket; hitting the cap on node A closes metered sessions on BOTH node A and
// node B with 4430 while keeping control sessions alive on both.
func TestAccountMeteringSharesCapAcrossNodes(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 100000) // default 100KB; entitlement overrides to 10KB
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
	}

	idA, idB := newID(t), newID(t)
	baseEnt := Entitlement{
		AccountID:    "acct_shared_alice",
		Tier:         "pro",
		CapBytes:     10000,
		ControlRate:  1000,
		ControlBurst: 4000,
		RelayAllowed: true,
		IssuedAt:     clk.Now().Unix(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	}
	entA := baseEnt
	entA.NodeID = idA.NodeID()
	tokA, err := SignEntitlement(priv, "k1", entA)
	if err != nil {
		t.Fatal(err)
	}
	entB := baseEnt
	entB.NodeID = idB.NodeID()
	tokB, err := SignEntitlement(priv, "k1", entB)
	if err != nil {
		t.Fatal(err)
	}

	// Node A authenticates via Authorization: Bearer; Node B via X-Pen-Entitlement.
	nodeA := lv.uplinkWithAuth(t, idA, "Authorization", "Bearer "+tokA, "")
	nodeB := lv.uplinkWithAuth(t, idB, "X-Pen-Entitlement", tokB, "")

	if gotA, gotB := lv.s.RoomAccount(idA.NodeID()), lv.s.RoomAccount(idB.NodeID()); gotA != "acct_shared_alice" || gotB != "acct_shared_alice" {
		t.Fatalf("room accounts: A=%q B=%q, want acct_shared_alice", gotA, gotB)
	}

	mA, sidA := lv.answered(t, nodeA, false, 4000)
	mB, sidB := lv.answered(t, nodeB, false, 3000)
	ctlA, csidA := lv.answered(t, nodeA, true, 100)
	ctlB, csidB := lv.answered(t, nodeB, true, 200)

	u, ok := lv.s.Usage("acct_shared_alice")
	if !ok || u.Used != 7000 || u.ControlFree != 300 {
		t.Fatalf("shared usage = %+v (ok=%v), want Used=7000 ControlFree=300", u, ok)
	}
	if _, nodeOnly := lv.s.Usage(idA.NodeID()); nodeOnly {
		t.Fatal("usage was billed to nodeID instead of canonical accountId")
	}

	// Push account over its 10000-byte cap from Node A: 3500 more -> 10500 total.
	nodeA.data(t, sidA, 3500)
	receive(t, mA, 3500)

	// Both Node A's and Node B's metered sessions must close with wire.CodeOverCap (4430).
	if got := readClose(t, mA); got != int(wire.CodeOverCap) {
		t.Fatalf("nodeA metered session closed %d, want %d", got, wire.CodeOverCap)
	}
	if got := readClose(t, mB); got != int(wire.CodeOverCap) {
		t.Fatalf("nodeB sibling metered session closed %d, want %d", got, wire.CodeOverCap)
	}
	nodeB.wantClose(t, sidB, wire.CodeOverCap)

	// New metered session on Node B is immediately refused 4430.
	if got := readClose(t, lv.dialChannel(t, nodeB, false)); got != int(wire.CodeOverCap) {
		t.Fatalf("new metered session on nodeB closed %d, want %d", got, wire.CodeOverCap)
	}

	// Control sessions on BOTH nodes keep flowing.
	send(t, ctlA, 500)
	if f := nodeA.nextFrame(t, csidA); f.Type != wire.FrameData || len(f.Payload) != 500 {
		t.Fatalf("ctlA frame: %+v", f)
	}
	send(t, ctlB, 500)
	if f := nodeB.nextFrame(t, csidB); f.Type != wire.FrameData || len(f.Payload) != 500 {
		t.Fatalf("ctlB frame: %+v", f)
	}

	// Verify persistence round-trip with canonical accountId.
	snap := snapshot(t, lv.s)
	next, nclk := meterLive(t, 100000)
	nclk.Add(clk.Now().Sub(nclk.Now()))
	if err := next.s.RestoreMeter(snap); err != nil {
		t.Fatalf("RestoreMeter with canonical accountId: %v", err)
	}
	restored, ok := next.s.Usage("acct_shared_alice")
	if !ok || restored.Used != 10500 || restored.ControlFree != 1300 {
		t.Fatalf("restored usage = %+v (ok=%v), want Used=10500 ControlFree=1300", restored, ok)
	}
}

func TestAnonymousZeroRelayUplinkGateRefusesWithoutValidRelayEntitlement(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	lv.s.RequireEntitlement = true

	id := newID(t)
	otherID := newID(t)
	wsURL, _ := wire.WebSocketURL(lv.url, "/v1/node/"+id.NodeID())

	tryDial := func(headerName, headerVal, queryTok string) int {
		t.Helper()
		u := wsURL
		if queryTok != "" {
			u += "?entitlement=" + queryTok
		}
		var opts *websocket.DialOptions
		if headerName != "" {
			opts = &websocket.DialOptions{HTTPHeader: http.Header{headerName: []string{headerVal}}}
		}
		ws, resp, err := websocket.Dial(context.Background(), u, opts)
		if err == nil {
			ws.CloseNow()
			return http.StatusSwitchingProtocols
		}
		if resp == nil {
			t.Fatalf("dial error without HTTP response: %v", err)
		}
		return resp.StatusCode
	}

	// 1. Missing entitlement (anonymous uplink) -> 403.
	if st := tryDial("", "", ""); st != http.StatusForbidden {
		t.Fatalf("anonymous uplink status = %d, want 403", st)
	}

	// 2. Entitlement with RelayAllowed=false -> 403.
	noRelayTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_free_01",
		Tier:         "free",
		RelayAllowed: false,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := tryDial("Authorization", "Bearer "+noRelayTok, ""); st != http.StatusForbidden {
		t.Fatalf("relayAllowed=false status = %d, want 403", st)
	}

	// 3. Entitlement with Tier="anonymous" -> 403.
	anonTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_anon_01",
		Tier:         "anonymous",
		RelayAllowed: true,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := tryDial("", "", anonTok); st != http.StatusForbidden {
		t.Fatalf("anonymous tier status = %d, want 403", st)
	}

	// 4. Node-bound entitlement for another node -> 403.
	wrongNodeTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_pro_01",
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       otherID.NodeID(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := tryDial("X-Pen-Entitlement", wrongNodeTok, ""); st != http.StatusForbidden {
		t.Fatalf("wrong nodeId entitlement status = %d, want 403", st)
	}

	// 4b. Node-unbound entitlement (empty NodeID) on /v1/node/ -> 403 (P2 #8).
	unboundTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_pro_01",
		Tier:         "pro",
		RelayAllowed: true,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := tryDial("Authorization", "Bearer "+unboundTok, ""); st != http.StatusForbidden {
		t.Fatalf("node-unbound entitlement status = %d, want 403", st)
	}

	// 4c. Wrong audience claim -> 403.
	wrongAudTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_pro_01",
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		Audience:     "wss://wrong-relay.example",
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := tryDial("Authorization", "Bearer "+wrongAudTok, ""); st != http.StatusForbidden {
		t.Fatalf("wrong audience status = %d, want 403", st)
	}

	// 4d. Query-parameter token is ignored/rejected (P2 #8: tokens never in URL query).
	goodTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_pro_01",
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := tryDial("", "", goodTok); st != http.StatusForbidden {
		t.Fatalf("query param entitlement status = %d, want 403", st)
	}

	// Zero rooms created by any refused uplink.
	if rooms := lv.s.Rooms(); rooms != 0 {
		t.Fatalf("refused uplinks created %d rooms, want 0", rooms)
	}

	// 5. Valid node-bound relay-allowed entitlement via header succeeds.
	n := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+goodTok, "")
	if !lv.s.Online(n.id.NodeID()) {
		t.Fatal("authorized uplink did not come online")
	}
}

func TestUplinkLiveEntitlementExpiryClosesActiveUplink(t *testing.T) {
	pub, priv := genEd25519(t)
	lv := newLive(t, DefaultLimits())
	lv.s.Entitlements = &EntitlementVerifier{
		Keys: map[string]ed25519.PublicKey{"k1": pub},
		Skew: 50 * time.Millisecond,
	}
	id := newID(t)
	// Expire within ~1.05s at most (next whole second + 50ms skew).
	tok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_exp_live",
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		ExpiresAt:    time.Now().Add(1 * time.Second).Unix(),
	})
	if err != nil {
		t.Fatal(err)
	}
	n := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+tok, "")
	select {
	case err := <-n.end:
		if got := websocket.CloseStatus(err); got != websocket.StatusCode(wire.CodeRelayAuth) {
			t.Fatalf("expired uplink closed with %d (%v), want %d", got, err, wire.CodeRelayAuth)
		}
	case <-time.After(4 * time.Second):
		t.Fatal("timed out waiting for live uplink to close on entitlement expiry")
	}
}

func TestAnonymousReconnectRebindsRoomAwayFromPreviousEntitlementAccount(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 100000)
	lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}}
	lv.s.AllowAnonymousUplink = true

	id := newID(t)
	tok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_prev",
		Tier:         "pro",
		CapBytes:     5000,
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
	})
	if err != nil {
		t.Fatal(err)
	}
	n1 := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+tok, "")
	if got := lv.s.RoomAccount(id.NodeID()); got != "acct_prev" {
		t.Fatalf("RoomAccount after authed uplink = %q, want acct_prev", got)
	}
	// Open a client so the room stays alive while a new anonymous uplink replaces n1.
	c, _ := lv.answered(t, n1, false, 100)
	defer c.CloseNow()

	// Reconnect anonymously: room MUST rebind to nodeID, NOT stay on acct_prev.
	n2 := lv.uplink(id, true)
	// Wait until n1 is replaced so n2 has completed server-side authentication.
	select {
	case err := <-n1.end:
		if got := websocket.CloseStatus(err); got != websocket.StatusCode(wire.CodeReplaced) {
			t.Fatalf("n1 closed %d, want %d", got, wire.CodeReplaced)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for n1 replacement")
	}
	if got := lv.s.RoomAccount(id.NodeID()); got != id.NodeID() {
		t.Fatalf("RoomAccount after anonymous reconnect = %q, want %q", got, id.NodeID())
	}
	// Metered bytes on n2 go to nodeID, not acct_prev.
	lv.answered(t, n2, false, 200)
	uAcct, _ := lv.s.Usage("acct_prev")
	uNode, okNode := lv.s.Usage(id.NodeID())
	if uAcct.Used != 100 || !okNode || uNode.Used != 200 {
		t.Fatalf("usage after anon reconnect: acct=%+v node=%+v (ok=%v)", uAcct, uNode, okNode)
	}
}

func TestAccountRoomEndpointFanoutReplayAndAuth(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	accountID := "acct_room_01"
	roomKey := make([]byte, 32)
	rand.Read(roomKey)

	makeRoomTag := func(key []byte) []byte {
		h := sha256.New()
		h.Write([]byte("pen-account-room-tag-v1\x00"))
		h.Write([]byte(accountID))
		h.Write([]byte{0})
		h.Write(key)
		return h.Sum(nil)
	}

	dialStatus := func(acct string, hdr http.Header) int {
		t.Helper()
		u, _ := wire.WebSocketURL(lv.url, "/v1/account-room/"+acct)
		var opts *websocket.DialOptions
		if hdr != nil {
			opts = &websocket.DialOptions{HTTPHeader: hdr}
		}
		ws, resp, err := websocket.Dial(context.Background(), u, opts)
		if err == nil {
			ws.CloseNow()
			return http.StatusSwitchingProtocols
		}
		if resp == nil {
			t.Fatalf("dial error without HTTP response: %v", err)
		}
		return resp.StatusCode
	}

	// P1 #1: When Entitlements == nil, /v1/account-room MUST refuse with 403 (never open!).
	if st := dialStatus(accountID, nil); st != http.StatusForbidden {
		t.Fatalf("account-room without Entitlements verifier: status=%d, want 403", st)
	}

	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
	}

	// P1 #1: Missing token, wrong accountId, and RelayAllowed=false all return 403.
	if st := dialStatus(accountID, nil); st != http.StatusForbidden {
		t.Fatalf("account-room without token: status=%d, want 403", st)
	}
	otherAcctTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_other_99",
		Tier:         "pro",
		RelayAllowed: true,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := dialStatus(accountID, http.Header{"Authorization": []string{"Bearer " + otherAcctTok}}); st != http.StatusForbidden {
		t.Fatalf("account-room wrong accountId: status=%d, want 403", st)
	}
	noRelayTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    accountID,
		Tier:         "free",
		RelayAllowed: false,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if st := dialStatus(accountID, http.Header{"Authorization": []string{"Bearer " + noRelayTok}}); st != http.StatusForbidden {
		t.Fatalf("account-room relayAllowed=false: status=%d, want 403", st)
	}

	validTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    accountID,
		Tier:         "pro",
		RelayAllowed: true,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	dialRoom := func(id *ident.Identity, tag []byte) (*websocket.Conn, error) {
		u, err := wire.WebSocketURL(lv.url, "/v1/account-room/"+accountID)
		if err != nil {
			return nil, err
		}
		origin, _ := wire.RelayOrigin(lv.url)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		ws, _, err := websocket.Dial(ctx, u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + validTok}},
		})
		if err != nil {
			return nil, err
		}
		_, ch, err := ws.Read(ctx)
		if err != nil {
			ws.CloseNow()
			return nil, err
		}
		sig := ed25519.Sign(id.SignPriv, AccountRoomChallengeMessage(origin, accountID, ch))
		ans := append(append([]byte(nil), id.SignPub...), sig...)
		ans = append(ans, tag...)
		if err := ws.Write(ctx, websocket.MessageBinary, ans); err != nil {
			ws.CloseNow()
			return nil, err
		}
		return ws, nil
	}

	// P2 #9: First joiner with a bogus roomTag MUST NOT squat on or lock out real devices using real tag.
	bogusTag := makeRoomTag(make([]byte, 32))
	squatter, err := dialRoom(newID(t), bogusTag)
	if err != nil {
		t.Fatalf("squatter dial: %v", err)
	}
	defer squatter.CloseNow()
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	if err := squatter.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if _, pong, err := squatter.Read(ctx); err != nil || string(pong) != "pong" {
		t.Fatalf("squatter ping: %q %v", pong, err)
	}

	tag := makeRoomTag(roomKey)
	p1, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	p2, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	defer p2.CloseNow()

	// Ping/pong keepalive proves p1 and p2 both joined the real (accountID, tag) room unimpeded.
	if err := p1.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if _, pong, err := p1.Read(ctx); err != nil || string(pong) != "pong" {
		t.Fatalf("ping reply = %q err=%v, want pong", pong, err)
	}
	if err := p2.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if _, pong, err := p2.Read(ctx); err != nil || string(pong) != "pong" {
		t.Fatalf("p2 ping reply = %q err=%v, want pong", pong, err)
	}

	// Broadcast opaque encrypted frame from p1 -> p2 receives it, squatter stays isolated, meter charged.
	payload := []byte("opaque-encrypted-presence-payload-v1")
	if err := p1.Write(ctx, websocket.MessageBinary, payload); err != nil {
		t.Fatal(err)
	}
	_, got, err := p2.Read(ctx)
	if err != nil || !bytes.Equal(got, payload) {
		t.Fatalf("p2 received %q err=%v, want %q", got, err, payload)
	}
	if u, ok := lv.s.Usage(accountID); !ok || u.ControlFree < uint64(len(payload)) {
		t.Fatalf("account-room traffic not metered: usage=%+v ok=%v", u, ok)
	}
	// Squatter receives its own pong cleanly without receiving p1's frame.
	if err := squatter.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if typ, msg, err := squatter.Read(ctx); err != nil || typ != websocket.MessageText || string(msg) != "pong" {
		t.Fatalf("squatter leaked frame or bad pong: typ=%v msg=%q err=%v", typ, msg, err)
	}

	// Late joiner p3 immediately receives the cached frame while p1 is connected.
	p3, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	defer p3.CloseNow()
	_, replay, err := p3.Read(ctx)
	if err != nil || !bytes.Equal(replay, payload) {
		t.Fatalf("p3 replay %q err=%v, want %q", replay, err, payload)
	}

	// P2 #10: When p1 disconnects, its cached frame is removed so p4 does NOT receive stale presence.
	p1.Close(websocket.StatusNormalClosure, "")
	// Wait briefly until server processes p1's leave.
	deadline := time.Now().Add(2 * time.Second)
	for {
		lv.s.acctMu.Lock()
		rm := lv.s.acctRooms[acctRoomKey{accountID: accountID, roomTag: string(tag)}]
		left := 0
		if rm != nil {
			rm.mu.Lock()
			left = len(rm.latest)
			rm.mu.Unlock()
		}
		lv.s.acctMu.Unlock()
		if left == 0 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("p1's cached frame still in latest (%d) after disconnect", left)
		}
		time.Sleep(10 * time.Millisecond)
	}
	p4, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	defer p4.CloseNow()
	if err := p4.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if typ, msg, err := p4.Read(ctx); err != nil || typ != websocket.MessageText || string(msg) != "pong" {
		t.Fatalf("p4 received stale frame instead of pong: typ=%v msg=%q err=%v", typ, msg, err)
	}
}

func TestAccountRoomReplayAboveOldQueueCapAndPerIPLimit(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}}
	accountID := "acct_replay_40"
	tok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    accountID,
		Tier:         "pro",
		RelayAllowed: true,
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
	})
	if err != nil {
		t.Fatal(err)
	}
	tag := make([]byte, 32)
	tag[0] = 0x42
	origin, _ := wire.RelayOrigin(lv.url)
	u, _ := wire.WebSocketURL(lv.url, "/v1/account-room/"+accountID)

	dialAuthed := func() *websocket.Conn {
		t.Helper()
		id := newID(t)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		ws, _, err := websocket.Dial(ctx, u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
		})
		if err != nil {
			t.Fatalf("dial account room: %v", err)
		}
		t.Cleanup(func() { ws.CloseNow() })
		_, ch, err := ws.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		sig := ed25519.Sign(id.SignPriv, AccountRoomChallengeMessage(origin, accountID, ch))
		ans := append(append([]byte(nil), id.SignPub...), sig...)
		ans = append(ans, tag...)
		if err := ws.Write(ctx, websocket.MessageBinary, ans); err != nil {
			t.Fatal(err)
		}
		return ws
	}

	// P2 #10: Populate 40 cached snapshots (> old queue size 32) and verify a fresh joiner
	// receives all 40 without overflowing or getting kicked.
	const nPubs = 40
	pubs := make([]*websocket.Conn, 0, nPubs)
	for i := range nPubs {
		ws := dialAuthed()
		pubs = append(pubs, ws)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		if err := ws.Write(ctx, websocket.MessageBinary, []byte{byte(i), 0xaa, 0xbb}); err != nil {
			cancel()
			t.Fatalf("pub %d write: %v", i, err)
		}
		cancel()
		// Drain anything queued to earlier publishers in background or wait for cache count.
	}
	// Wait until all 40 frames are cached in rm.latest.
	deadline := time.Now().Add(3 * time.Second)
	for {
		lv.s.acctMu.Lock()
		rm := lv.s.acctRooms[acctRoomKey{accountID: accountID, roomTag: string(tag)}]
		n := 0
		if rm != nil {
			rm.mu.Lock()
			n = len(rm.latest)
			rm.mu.Unlock()
		}
		lv.s.acctMu.Unlock()
		if n == nPubs {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("only %d/%d frames cached", n, nPubs)
		}
		time.Sleep(10 * time.Millisecond)
	}

	joiner := dialAuthed()
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	for i := range nPubs {
		typ, _, err := joiner.Read(ctx)
		if err != nil || typ != websocket.MessageBinary {
			t.Fatalf("joiner replay %d/%d failed: typ=%v err=%v", i+1, nPubs, typ, err)
		}
	}
	if err := joiner.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if _, pong, err := joiner.Read(ctx); err != nil || string(pong) != "pong" {
		t.Fatalf("joiner ping after 40 replays: %q %v", pong, err)
	}
	_ = pubs

	// P1 #1: MaxPerIP cap applies to account-room WebSockets via s.reserve.
	lv2, _ := meterLive(t, 1<<20)
	lv2.s.MaxPerIP = 1
	lv2.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}}
	u2, _ := wire.WebSocketURL(lv2.url, "/v1/account-room/"+accountID)
	ws1, _, err := websocket.Dial(ctx, u2, &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
	})
	if err != nil {
		t.Fatalf("first account-room socket: %v", err)
	}
	defer ws1.CloseNow()
	_, resp2, err := websocket.Dial(ctx, u2, &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
	})
	if err == nil || resp2 == nil || resp2.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("second account-room socket with MaxPerIP=1: err=%v resp=%v, want 429", err, resp2)
	}
}

func TestEntitlementDefaultClockSkewFiveMinutesBoundaries(t *testing.T) {
	if DefaultEntitlementSkew != 5*time.Minute {
		t.Fatalf("DefaultEntitlementSkew = %v, want 5m", DefaultEntitlementSkew)
	}
	pub, priv := genEd25519(t)
	now := time.Date(2026, 12, 2, 12, 0, 0, 0, time.UTC)

	// Skew == 0 uses DefaultEntitlementSkew (±5m).
	v := &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
		Now:    func() time.Time { return now },
	}
	base := Entitlement{
		AccountID:    "acct_skew_01",
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     now.Unix(),
		NotBefore:    now.Unix(),
		ExpiresAt:    now.Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	}

	sign := func(e Entitlement) string {
		t.Helper()
		tok, err := SignEntitlement(priv, "k1", e)
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	// exp: -4m59s accepted, -5m01s rejected.
	expInside := base
	expInside.ExpiresAt = now.Add(-(4*time.Minute + 59*time.Second)).Unix()
	if _, err := v.Verify(sign(expInside)); err != nil {
		t.Fatalf("exp -4m59s rejected: %v", err)
	}
	expOutside := base
	expOutside.ExpiresAt = now.Add(-(5*time.Minute + 1*time.Second)).Unix()
	if _, err := v.Verify(sign(expOutside)); !errors.Is(err, ErrEntitlementExpired) {
		t.Fatalf("exp -5m01s: got %v, want ErrEntitlementExpired", err)
	}

	// nbf: +4m59s accepted, +5m01s rejected.
	nbfInside := base
	nbfInside.NotBefore = now.Add(4*time.Minute + 59*time.Second).Unix()
	if _, err := v.Verify(sign(nbfInside)); err != nil {
		t.Fatalf("nbf +4m59s rejected: %v", err)
	}
	nbfOutside := base
	nbfOutside.NotBefore = now.Add(5*time.Minute + 1*time.Second).Unix()
	if _, err := v.Verify(sign(nbfOutside)); !errors.Is(err, ErrEntitlementExpired) {
		t.Fatalf("nbf +5m01s: got %v, want ErrEntitlementExpired", err)
	}

	// iat: +4m59s accepted, +5m01s rejected.
	iatInside := base
	iatInside.IssuedAt = now.Add(4*time.Minute + 59*time.Second).Unix()
	if _, err := v.Verify(sign(iatInside)); err != nil {
		t.Fatalf("iat +4m59s rejected: %v", err)
	}
	iatOutside := base
	iatOutside.IssuedAt = now.Add(5*time.Minute + 1*time.Second).Unix()
	if _, err := v.Verify(sign(iatOutside)); !errors.Is(err, ErrEntitlementExpired) {
		t.Fatalf("iat +5m01s: got %v, want ErrEntitlementExpired", err)
	}
}

func TestEntitlementJTIRoomScopesVMValidationAndEnforcement(t *testing.T) {
	pub, priv := genEd25519(t)
	now := time.Date(2026, 12, 2, 12, 0, 0, 0, time.UTC)

	v := &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
		Now:    func() time.Time { return now },
	}
	good := Entitlement{
		AccountID:    "acct_claims_01",
		JTI:          "jti_01JABC-xyz:1",
		Room:         "room_alpha.1",
		Scopes:       []string{"relay", "uplink", "account_room", "vm:exec"},
		VM:           "vm-us-east-01",
		Tier:         "pro",
		RelayAllowed: true,
		ExpiresAt:    now.Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	}
	tok, err := SignEntitlement(priv, "k1", good)
	if err != nil {
		t.Fatal(err)
	}
	got, err := v.Verify(tok)
	if err != nil {
		t.Fatalf("valid extended claims rejected: %v", err)
	}
	if got.JTI != good.JTI || got.Room != good.Room || got.VM != good.VM || len(got.Scopes) != 4 {
		t.Fatalf("parsed extended claims mismatch: got %+v", got)
	}
	if !got.HasScope("uplink") || !got.HasScope("vm:exec") || got.HasScope("admin") {
		t.Fatalf("HasScope unexpected results on %v", got.Scopes)
	}

	// Wildcard scope grants any scope.
	wild := good
	wild.Scopes = []string{"*"}
	if !wild.HasScope("uplink") || !wild.AllowsScope("account_room") {
		t.Fatal("wildcard scope did not grant requested scope")
	}
	// Empty scopes stays backward-compatible via AllowsScope while HasScope returns false.
	legacy := good
	legacy.Scopes = nil
	if legacy.HasScope("relay") || !legacy.AllowsScope("relay") {
		t.Fatal("legacy empty scopes unexpected behavior")
	}

	// Malformed jti, room, vm, scopes are all rejected fail-closed with ErrEntitlementMalformed.
	tooManyScopes := make([]string, maxEntitlementScopes+1)
	for i := range tooManyScopes {
		tooManyScopes[i] = "s" + string(rune('a'+i%26)) + string(rune('0'+i/26))
	}
	badCases := map[string]Entitlement{
		"jti traversal":     {AccountID: "acct_1", JTI: "jti..bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"jti whitespace":    {AccountID: "acct_1", JTI: "jti bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"jti control":       {AccountID: "acct_1", JTI: "jti\nbad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"jti too long":      {AccountID: "acct_1", JTI: strings.Repeat("j", 129), ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"room traversal":    {AccountID: "acct_1", Room: "room..bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"room slash":        {AccountID: "acct_1", Room: "room/bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"room leading dash": {AccountID: "acct_1", Room: "-room", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"room too long":     {AccountID: "acct_1", Room: strings.Repeat("r", 129), ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"vm traversal":      {AccountID: "acct_1", VM: "vm..bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"vm control":        {AccountID: "acct_1", VM: "vm\t1", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"vm too long":       {AccountID: "acct_1", VM: strings.Repeat("v", 129), ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"empty scope":       {AccountID: "acct_1", Scopes: []string{""}, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"space scope":       {AccountID: "acct_1", Scopes: []string{"relay "}, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"duplicate scope":   {AccountID: "acct_1", Scopes: []string{"relay", "relay"}, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"scope too long":    {AccountID: "acct_1", Scopes: []string{strings.Repeat("s", 65)}, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"too many scopes":   {AccountID: "acct_1", Scopes: tooManyScopes, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
	}
	for name, bad := range badCases {
		bt, err := SignEntitlement(priv, "k1", bad)
		if err != nil {
			t.Fatalf("%s sign: %v", name, err)
		}
		if _, err := v.Verify(bt); !errors.Is(err, ErrEntitlementMalformed) {
			t.Fatalf("%s: got %v, want ErrEntitlementMalformed", name, err)
		}
	}

	// Server-side room & scope enforcement on /v1/node/<nodeID> and /v1/account-room/<accountID>.
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
		ExpectedRoom: "mesh_01",
	}
	lv.s.RequireEntitlement = true
	id := newID(t)
	accountID := "acct_scope_room_01"

	dialStatus := func(path, token string) int {
		t.Helper()
		u, _ := wire.WebSocketURL(lv.url, path)
		ws, resp, err := websocket.Dial(context.Background(), u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + token}},
		})
		if err == nil {
			ws.CloseNow()
			return http.StatusSwitchingProtocols
		}
		if resp == nil {
			t.Fatalf("dial %s error without response: %v", path, err)
		}
		return resp.StatusCode
	}

	// Multi-tenant mode: RequireEntitlement=true with ExpectedRoom=="" accepts valid signed
	// entitlements across meshes while still enforcing signature, issuer, account and scopes.
	lv.s.Entitlements.ExpectedRoom = ""
	legacyToken, _ := SignEntitlement(priv, "k1", Entitlement{AccountID: accountID, NodeID: id.NodeID(), Room: "another_mesh", Scopes: []string{"uplink"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example"})
	if st := dialStatus("/v1/node/"+id.NodeID(), legacyToken); st != http.StatusSwitchingProtocols {
		t.Fatalf("multi-tenant required entitlement with no expected room: status=%d, want 101", st)
	}
	accountToken, err := SignEntitlement(priv, "k1", Entitlement{AccountID: accountID, Room: "another_mesh", RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example"})
	if err != nil {
		t.Fatal(err)
	}
	if st := dialStatus("/v1/account-room/"+accountID, accountToken); st != http.StatusSwitchingProtocols {
		t.Fatalf("multi-tenant required account room with no expected room: status=%d, want 101", st)
	}
	// Non-required legacy mode still accepts signed rooms without mesh isolation.
	lv.s.RequireEntitlement = false
	if st := dialStatus("/v1/node/"+id.NodeID(), legacyToken); st != http.StatusSwitchingProtocols {
		t.Fatalf("legacy signed room: status=%d", st)
	}
	// Setting ExpectedRoom still enforces strict single-mesh isolation.
	lv.s.RequireEntitlement = true
	lv.s.Entitlements.ExpectedRoom = "mesh_01"
	missing, _ := SignEntitlement(priv, "k1", Entitlement{AccountID: accountID, NodeID: id.NodeID(), RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example"})
	for _, path := range []string{"/v1/node/" + id.NodeID(), "/v1/account-room/" + accountID} {
		if st := dialStatus(path, missing); st != http.StatusForbidden {
			t.Fatalf("missing mesh %s: status=%d", path, st)
		}
	}

	// Node uplink: mismatched room -> 403; mismatched scope -> 403; matching room+scope -> 101.
	badRoomNodeTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: accountID, NodeID: id.NodeID(), Room: "wrong_room",
		Scopes: []string{"uplink"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if st := dialStatus("/v1/node/"+id.NodeID(), badRoomNodeTok); st != http.StatusForbidden {
		t.Fatalf("node uplink room mismatch: status=%d, want 403", st)
	}
	badScopeNodeTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: accountID, NodeID: id.NodeID(), Room: "mesh_01",
		Scopes: []string{"account_room"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if st := dialStatus("/v1/node/"+id.NodeID(), badScopeNodeTok); st != http.StatusForbidden {
		t.Fatalf("node uplink scope mismatch: status=%d, want 403", st)
	}
	goodNodeTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: accountID, NodeID: id.NodeID(), Room: "mesh_01", VM: "vm-01",
		Scopes: []string{"uplink"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if st := dialStatus("/v1/node/"+id.NodeID(), goodNodeTok); st != http.StatusSwitchingProtocols {
		t.Fatalf("node uplink matching room+scope: status=%d, want 101", st)
	}

	// Account room: mismatched room -> 403; mismatched scope -> 403; matching room+scope -> 101.
	badRoomAcctTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: accountID, Room: "other_room",
		Scopes: []string{"account_room"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if st := dialStatus("/v1/account-room/"+accountID, badRoomAcctTok); st != http.StatusForbidden {
		t.Fatalf("account-room room mismatch: status=%d, want 403", st)
	}
	badScopeAcctTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: accountID, Room: "mesh_01",
		Scopes: []string{"uplink"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if st := dialStatus("/v1/account-room/"+accountID, badScopeAcctTok); st != http.StatusForbidden {
		t.Fatalf("account-room scope mismatch: status=%d, want 403", st)
	}
	goodAcctTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID: accountID, Room: "mesh_01",
		Scopes: []string{"account_room"}, RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if st := dialStatus("/v1/account-room/"+accountID, goodAcctTok); st != http.StatusSwitchingProtocols {
		t.Fatalf("account-room matching room+scope: status=%d, want 101", st)
	}
}

func TestEntitlementInstantRevocationRejectsNewAndKicksLiveConnections(t *testing.T) {
	pub, priv := genEd25519(t)
	now := time.Date(2026, 12, 2, 12, 0, 0, 0, time.UTC)
	curNow := now
	var clockMu sync.Mutex
	getNow := func() time.Time {
		clockMu.Lock()
		defer clockMu.Unlock()
		return curNow
	}

	// 1. Unit-level revocation set + pruning + pluggable IsRevoked callback.
	var callbackRevoked bool
	v := &EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
		Now:          getNow,
		IsRevoked: func(e *Entitlement) bool {
			return callbackRevoked && e.JTI == "jti_cb_1"
		},
	}
	tok1, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:      "mesh_test",
		AccountID: "acct_rev_1", JTI: "jti_mem_1", RelayAllowed: true,
		ExpiresAt: now.Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	tokCB, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:      "mesh_test",
		AccountID: "acct_rev_1", JTI: "jti_cb_1", RelayAllowed: true,
		ExpiresAt: now.Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	if _, err := v.Verify(tok1); err != nil {
		t.Fatalf("tok1 before revoke: %v", err)
	}
	v.RevokeJTI("jti_mem_1", now.Add(10*time.Minute))
	if !v.IsJTIRevoked("jti_mem_1") {
		t.Fatal("IsJTIRevoked = false after RevokeJTI")
	}
	if _, err := v.Verify(tok1); !errors.Is(err, ErrEntitlementRevoked) {
		t.Fatalf("tok1 after RevokeJTI: got %v, want ErrEntitlementRevoked", err)
	}
	// Pluggable callback revocation.
	callbackRevoked = true
	if _, err := v.Verify(tokCB); !errors.Is(err, ErrEntitlementRevoked) {
		t.Fatalf("tokCB with IsRevoked callback: got %v, want ErrEntitlementRevoked", err)
	}
	callbackRevoked = false

	// Automatic pruning once now >= until.
	clockMu.Lock()
	curNow = now.Add(11 * time.Minute)
	clockMu.Unlock()
	if v.IsJTIRevoked("jti_mem_1") {
		t.Fatal("expired jti revocation was not pruned")
	}
	if _, err := v.Verify(tok1); err != nil {
		t.Fatalf("tok1 after revocation expiry: %v", err)
	}

	// Concurrent RevokeJTI + Verify under -race.
	var wg sync.WaitGroup
	for i := range 8 {
		wg.Add(2)
		go func(idx int) {
			defer wg.Done()
			for range 25 {
				v.RevokeJTI("jti_race_other", getNow().Add(time.Minute))
			}
		}(i)
		go func() {
			defer wg.Done()
			for range 25 {
				_, _ = v.Verify(tokCB)
			}
		}()
	}
	wg.Wait()

	// 2. End-to-end relayserver.Server instant revocation:
	//    kicks active uplink AND active account-room peer matching jti, leaves other jti alive,
	//    and returns HTTP 403 on subsequent upgrade attempts!
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
		ExpectedRoom: "mesh_test",
	}
	lv.s.RequireEntitlement = true

	idRevoked, idKeep := newID(t), newID(t)
	accountID := "acct_live_kick_01"
	const revokedJTI = "jti_kick_live_01"
	const keepJTI = "jti_keep_live_02"

	revokedNodeTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:      "mesh_test",
		AccountID: accountID, NodeID: idRevoked.NodeID(), JTI: revokedJTI,
		RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	keepNodeTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:      "mesh_test",
		AccountID: accountID, NodeID: idKeep.NodeID(), JTI: keepJTI,
		RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	revokedRoomTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:      "mesh_test",
		AccountID: accountID, JTI: revokedJTI,
		RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})
	keepRoomTok, _ := SignEntitlement(priv, "k1", Entitlement{
		Room:      "mesh_test",
		AccountID: accountID, JTI: keepJTI,
		RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example",
	})

	nRevoked := lv.uplinkWithAuth(t, idRevoked, "Authorization", "Bearer "+revokedNodeTok, "")
	nKeep := lv.uplinkWithAuth(t, idKeep, "Authorization", "Bearer "+keepNodeTok, "")

	dialAcctRoom := func(tok string) *websocket.Conn {
		t.Helper()
		u, _ := wire.WebSocketURL(lv.url, "/v1/account-room/"+accountID)
		origin, _ := wire.RelayOrigin(lv.url)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		ws, _, err := websocket.Dial(ctx, u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
		})
		if err != nil {
			t.Fatalf("dial account-room: %v", err)
		}
		t.Cleanup(func() { ws.CloseNow() })
		_, ch, err := ws.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		peerID := newID(t)
		tag := make([]byte, 32)
		tag[0] = 0x55
		sig := ed25519.Sign(peerID.SignPriv, AccountRoomChallengeMessage(origin, accountID, ch))
		ans := append(append([]byte(nil), peerID.SignPub...), sig...)
		ans = append(ans, tag...)
		if err := ws.Write(ctx, websocket.MessageBinary, ans); err != nil {
			t.Fatal(err)
		}
		// Ping/pong proves peer joined the room before revocation runs.
		if err := ws.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
			t.Fatal(err)
		}
		if _, pong, err := ws.Read(ctx); err != nil || string(pong) != "pong" {
			t.Fatalf("account-room ready pong: %q %v", pong, err)
		}
		return ws
	}

	roomRevoked := dialAcctRoom(revokedRoomTok)
	roomKeep := dialAcctRoom(keepRoomTok)

	// Revoke revokedJTI -> MUST kick nRevoked AND roomRevoked (2 connections) immediately!
	kicked, err := lv.s.RevokeJWTWithErr(RevocationEvent{JTI: revokedJTI, ExpiresAt: clk.Now().Add(time.Hour)})
	if err != nil {
		t.Fatal(err)
	}
	if kicked != 2 {
		t.Fatalf("RevokeEntitlement kicked %d connections, want 2", kicked)
	}

	select {
	case err := <-nRevoked.end:
		if got := websocket.CloseStatus(err); got != websocket.StatusCode(wire.CodeRelayAuth) {
			t.Fatalf("revoked uplink closed %d (%v), want %d", got, err, wire.CodeRelayAuth)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for revoked uplink to close")
	}

	rctx, rcancel := context.WithTimeout(context.Background(), 3*time.Second)
	_, _, roomErr := roomRevoked.Read(rctx)
	rcancel()
	if roomErr == nil || websocket.CloseStatus(roomErr) != websocket.StatusCode(wire.CodeRelayAuth) {
		t.Fatalf("revoked account-room closed %v (status %d), want %d", roomErr, websocket.CloseStatus(roomErr), wire.CodeRelayAuth)
	}

	// Unaffected connections with keepJTI stay alive and answer pings.
	if !lv.s.Online(idKeep.NodeID()) {
		t.Fatal("unrelated uplink with different jti was disconnected")
	}
	pctx, pcancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer pcancel()
	if err := roomKeep.Write(pctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatalf("keep account-room ping write: %v", err)
	}
	if _, pong, err := roomKeep.Read(pctx); err != nil || string(pong) != "pong" {
		t.Fatalf("keep account-room ping read: %q %v", pong, err)
	}
	_ = nKeep

	// Subsequent HTTP upgrade attempts with revokedJTI receive 403 Forbidden immediately.
	for _, tc := range []struct {
		path string
		tok  string
	}{
		{"/v1/node/" + idRevoked.NodeID(), revokedNodeTok},
		{"/v1/account-room/" + accountID, revokedRoomTok},
	} {
		u, _ := wire.WebSocketURL(lv.url, tc.path)
		ws, resp, err := websocket.Dial(context.Background(), u, &websocket.DialOptions{
			HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tc.tok}},
		})
		if err == nil {
			ws.CloseNow()
			t.Fatalf("revoked token accepted on %s", tc.path)
		}
		if resp == nil || resp.StatusCode != http.StatusForbidden {
			t.Fatalf("revoked token on %s: err=%v resp=%v, want 403", tc.path, err, resp)
		}
	}
}

func TestRevocationBetweenVerificationAndAccountRoomRegistration(t *testing.T) {
	lv, clk := meterLive(t, 1<<20)
	pub, priv := genEd25519(t)
	lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k": pub}}
	token, err := SignEntitlement(priv, "k", Entitlement{AccountID: "account", JTI: "race-jti", NodeID: "node", RelayAllowed: true, ExpiresAt: clk.Now().Add(time.Hour).Unix()})
	if err != nil {
		t.Fatal(err)
	}
	ent, err := lv.s.Entitlements.VerifyAt(token, clk.Now())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := lv.s.RevokeJWTWithErr(RevocationEvent{JTI: ent.JTI}); err != nil {
		t.Fatal(err)
	}
	_, _, ok, _ := lv.s.joinAccountRoom(acctRoomKey{accountID: ent.AccountID}, &acctPeer{ent: ent})
	if ok {
		t.Fatal("revoked entitlement registered after revocation")
	}
	if _, err := lv.s.Entitlements.VerifyAt(token, clk.Now()); !errors.Is(err, ErrEntitlementRevoked) {
		t.Fatalf("reverify: %v", err)
	}
}

// P1-3: EntitlementVerifier revocation maps must stay bounded at capacity without unbounded
// growth and without O(N) full-map scans under revokeMu.Lock().
func TestEntitlementVerifierRevocationMapsBounded(t *testing.T) {
	now := time.Date(2026, 12, 6, 12, 0, 0, 0, time.UTC)
	v := &EntitlementVerifier{
		Now: func() time.Time { return now },
	}
	const capLimit = DefaultMaxEntitlementRevocations
	const extra = 64
	for i := 0; i < capLimit+extra; i++ {
		jti := "jti_" + string(rune('a'+i%26)) + "_" + time.Duration(i).String()
		v.RevokeJTIAt(jti, now.Add(time.Duration(i+1)*time.Second), now)
	}
	v.revokeMu.RLock()
	gotLen := v.revokedJTIs.len()
	v.revokeMu.RUnlock()
	if gotLen != capLimit {
		t.Fatalf("revokedJTIs len = %d, want cap %d", gotLen, capLimit)
	}
	// Earliest-expiring entries (0..extra-1) were evicted; latest entries remain revoked.
	if v.IsJTIRevokedAt("jti_a_0s", now) {
		t.Fatal("earliest-expiring JTI should have been evicted at cap")
	}
	lastIdx := capLimit + extra - 1
	lastJTI := "jti_" + string(rune('a'+lastIdx%26)) + "_" + time.Duration(lastIdx).String()
	if !v.IsJTIRevokedAt(lastJTI, now) {
		t.Fatal("most recent JTI should remain revoked")
	}
}

// P1-3 (detailed): Verify deterministic expiry pruning, earliest-expiry eviction (finite before
// indefinite, FIFO tie-break), and in-place upsert without spurious eviction across all 3 tables.
func TestEntitlementVerifierRevocationDeterministicEvictionAllTables(t *testing.T) {
	now := time.Date(2026, 12, 6, 12, 0, 0, 0, time.UTC)
	v := &EntitlementVerifier{
		MaxRevocations: 3,
		Now:            func() time.Time { return now },
	}

	// 1. JTI table: insert indefinite, +10m, +5m -> cap 3.
	v.RevokeJTIAt("j_indef", time.Time{}, now)
	v.RevokeJTIAt("j_10m", now.Add(10*time.Minute), now)
	v.RevokeJTIAt("j_5m", now.Add(5*time.Minute), now)

	// Upserting an existing key at capacity must NOT evict any other entry.
	v.RevokeJTIAt("j_10m", now.Add(15*time.Minute), now)
	if !v.IsJTIRevokedAt("j_indef", now) || !v.IsJTIRevokedAt("j_10m", now) || !v.IsJTIRevokedAt("j_5m", now) {
		t.Fatal("upserting existing key at capacity evicted an entry")
	}

	// Inserting a 4th key evicts j_5m (earliest finite expiry), keeping j_indef and j_10m.
	v.RevokeJTIAt("j_20m", now.Add(20*time.Minute), now)
	if v.IsJTIRevokedAt("j_5m", now) {
		t.Fatal("j_5m (earliest expiry) was not evicted")
	}
	if !v.IsJTIRevokedAt("j_indef", now) || !v.IsJTIRevokedAt("j_10m", now) || !v.IsJTIRevokedAt("j_20m", now) {
		t.Fatal("unexpected eviction of longer-lived/indefinite JTI")
	}

	// Advancing past j_10m (15m) prunes it before evicting live entries when adding j_30m.
	later := now.Add(16 * time.Minute)
	v.RevokeJTIAt("j_30m", later.Add(30*time.Minute), later)
	if v.IsJTIRevokedAt("j_10m", later) {
		t.Fatal("expired j_10m still revoked")
	}
	if !v.IsJTIRevokedAt("j_indef", later) || !v.IsJTIRevokedAt("j_20m", later) || !v.IsJTIRevokedAt("j_30m", later) {
		t.Fatal("expired entry was not pruned before live eviction")
	}

	// 2. Account & Node tables respect MaxRevocations and earliest-expiry eviction identically.
	for i := 0; i < 6; i++ {
		acct := "acct_" + string(rune('a'+i))
		node := "node_" + string(rune('a'+i))
		exp := now.Add(time.Duration(i+1) * time.Minute)
		v.RevokeAccountBefore(acct, now, exp, now)
		v.RevokeNodeBefore(node, now, exp, now)
	}
	v.revokeMu.RLock()
	acctLen := v.revokedAccounts.len()
	nodeLen := v.revokedNodes.len()
	v.revokeMu.RUnlock()
	if acctLen != 3 || nodeLen != 3 {
		t.Fatalf("scoped revocation caps violated: accounts=%d nodes=%d, want 3/3", acctLen, nodeLen)
	}
	if v.isRevokedAt(&Entitlement{AccountID: "acct_a", IssuedAt: now.Unix()}, now) {
		t.Fatal("earliest-expiring account revocation acct_a should have been evicted")
	}
	if !v.isRevokedAt(&Entitlement{AccountID: "acct_f", IssuedAt: now.Unix()}, now) {
		t.Fatal("latest account revocation acct_f should remain active")
	}
	if v.isRevokedAt(&Entitlement{NodeID: "node_a", IssuedAt: now.Unix()}, now) {
		t.Fatal("earliest-expiring node revocation node_a should have been evicted")
	}
	if !v.isRevokedAt(&Entitlement{NodeID: "node_f", IssuedAt: now.Unix()}, now) {
		t.Fatal("latest node revocation node_f should remain active")
	}
}

// Regression test for handshake-window entitlement revocation: if an entitlement JTI is revoked
// after websocket.Accept completes (101 Switching Protocols sent) and before the handler locks
// s.mu to join s.socks, the server must still send WebSocket close 4403 (wire.CodeRelayAuth)
// rather than aborting with raw TCP EOF (ws.CloseNow).
func TestEntitlementRevokedBetweenAcceptAndJoinCloses4403(t *testing.T) {
	pub, priv := genEd25519(t)
	lv, clk := meterLive(t, 1<<20)
	lv.s.Entitlements = &EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
	}
	lv.s.RequireEntitlement = true

	id := newID(t)
	uplinkTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_race",
		NodeID:       id.NodeID(),
		JTI:          "jti_uplink_ok",
		Tier:         "pro",
		Scopes:       []string{"uplink", "client", "control"},
		RelayAllowed: true,
		IssuedAt:     clk.Now().Unix(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	_ = lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+uplinkTok, "")

	clientTok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_race",
		JTI:          "jti_handshake_race",
		Tier:         "pro",
		Scopes:       []string{"client", "control"},
		RelayAllowed: true,
		IssuedAt:     clk.Now().Unix(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	lv.s.Hooks.afterAccept = func(nodeID, role string) {
		if role == "client" && nodeID == id.NodeID() {
			lv.s.RevokeEntitlement("jti_handshake_race", time.Time{})
		}
	}

	wsURL, _ := wire.WebSocketURL(lv.url, "/v1/client/"+id.NodeID())
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	ws, _, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + clientTok}},
	})
	if err != nil {
		t.Fatalf("client dial failed: %v", err)
	}
	defer ws.CloseNow()

	if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeRelayAuth) {
		t.Fatalf("revoked client close status = %d (err=%v), want %d", websocket.CloseStatus(err), err, wire.CodeRelayAuth)
	}
}
