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
		"empty account":       {ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"traversal account":   {AccountID: "acct..bad", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"conflicting sub":     {AccountID: "acct_a", Sub: "acct_b", ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"cap out of range":    {AccountID: "acct_ok", CapBytes: maxCount + 1, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"negative rate":       {AccountID: "acct_ok", ControlRate: -5, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
		"negative burst":      {AccountID: "acct_ok", ControlBurst: -1, ExpiresAt: now.Add(time.Hour).Unix(), Issuer: v.Issuer},
	} {
		bt, err := SignEntitlement(priv, "k1", bad)
		if err != nil {
			t.Fatalf("%s sign: %v", name, err)
		}
		if _, err := v.Verify(bt); !errors.Is(err, ErrEntitlementMalformed) {
			t.Fatalf("%s: got %v, want ErrEntitlementMalformed", name, err)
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

	ent := Entitlement{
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
	tok, err := SignEntitlement(priv, "k1", ent)
	if err != nil {
		t.Fatal(err)
	}

	idA, idB := newID(t), newID(t)
	// Node A authenticates via Authorization: Bearer; Node B via X-Pen-Entitlement.
	nodeA := lv.uplinkWithAuth(t, idA, "Authorization", "Bearer "+tok, "")
	nodeB := lv.uplinkWithAuth(t, idB, "X-Pen-Entitlement", tok, "")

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
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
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

	// Zero rooms created by any refused uplink.
	if rooms := lv.s.Rooms(); rooms != 0 {
		t.Fatalf("refused uplinks created %d rooms, want 0", rooms)
	}

	// 5. Valid relay-allowed entitlement via query param succeeds.
	goodTok, _ := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    "acct_pro_01",
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		ExpiresAt:    clk.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	n := lv.uplinkWithAuth(t, id, "", "", goodTok)
	if !lv.s.Online(n.id.NodeID()) {
		t.Fatal("authorized uplink did not come online")
	}
}

func TestAccountRoomEndpointFanoutReplayAndAuth(t *testing.T) {
	lv := newLive(t, DefaultLimits())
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

	dialRoom := func(id *ident.Identity, tag []byte) (*websocket.Conn, error) {
		u, err := wire.WebSocketURL(lv.url, "/v1/account-room/"+accountID)
		if err != nil {
			return nil, err
		}
		origin, _ := wire.RelayOrigin(lv.url)
		ctx, cancel := context.WithTimeout(context.Background(), failsafe)
		defer cancel()
		ws, _, err := websocket.Dial(ctx, u, nil)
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

	tag := makeRoomTag(roomKey)
	p1, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	defer p1.CloseNow()
	p2, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	defer p2.CloseNow()

	// Ping/pong keepalive proves peer 1 is authenticated.
	ctx, cancel := context.WithTimeout(context.Background(), failsafe)
	defer cancel()
	if err := p1.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if _, pong, err := p1.Read(ctx); err != nil || string(pong) != "pong" {
		t.Fatalf("ping reply = %q err=%v, want pong", pong, err)
	}
	// Ensure p2 is also joined before broadcast.
	if err := p2.Write(ctx, websocket.MessageText, []byte("ping")); err != nil {
		t.Fatal(err)
	}
	if _, pong, err := p2.Read(ctx); err != nil || string(pong) != "pong" {
		t.Fatalf("p2 ping reply = %q err=%v, want pong", pong, err)
	}

	// Wrong roomTag is rejected with 4403.
	wrongTag := makeRoomTag(make([]byte, 32))
	pBad, err := dialRoom(newID(t), wrongTag)
	if err != nil {
		t.Fatal(err)
	}
	defer pBad.CloseNow()
	if code := readClose(t, pBad); code != int(wire.CodeRelayAuth) {
		t.Fatalf("wrong roomTag closed %d, want %d", code, wire.CodeRelayAuth)
	}

	// Broadcast opaque encrypted frame from p1 -> p2 receives it.
	payload := []byte("opaque-encrypted-presence-payload-v1")
	if err := p1.Write(ctx, websocket.MessageBinary, payload); err != nil {
		t.Fatal(err)
	}
	_, got, err := p2.Read(ctx)
	if err != nil || !bytes.Equal(got, payload) {
		t.Fatalf("p2 received %q err=%v, want %q", got, err, payload)
	}

	// Late joiner p3 immediately receives the cached frame on connect.
	p3, err := dialRoom(newID(t), tag)
	if err != nil {
		t.Fatal(err)
	}
	defer p3.CloseNow()
	_, replay, err := p3.Read(ctx)
	if err != nil || !bytes.Equal(replay, payload) {
		t.Fatalf("p3 replay %q err=%v, want %q", replay, err, payload)
	}
}
