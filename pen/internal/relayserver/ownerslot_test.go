package relayserver_test

import (
	"bytes"
	"encoding/json"
	"errors"
	"net/http"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestOwnerSlotRegistrySingleCanonicalSlotAndLeaseBounds(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	reg := relayserver.NewOwnerSlotRegistry(2)

	// Invalid claim rejected.
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{AccountID: "acct-1", LineageID: "lin-a", Generation: 0}, base); !errors.Is(err, relayserver.ErrInvalidOwnerClaim) {
		t.Fatalf("generation 0 err = %v, want ErrInvalidOwnerClaim", err)
	}

	// First claim succeeds.
	st, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID:   "acct-1",
		LineageID:   "lin-a",
		OwnerNodeID: "node-1",
		Generation:  1,
		ExpiresAt:   base.Add(10 * time.Minute),
	}, base)
	if err != nil {
		t.Fatal(err)
	}
	if st.LineageID != "lin-a" || st.Generation != 1 || st.OwnerNodeID != "node-1" {
		t.Fatalf("unexpected state: %+v", st)
	}

	// Idempotent same-lineage refresh (same or higher generation) succeeds.
	st, err = reg.Claim(relayserver.OwnerLineageClaim{
		AccountID:   "acct-1",
		LineageID:   "lin-a",
		OwnerNodeID: "node-2",
		Generation:  2,
		ExpiresAt:   base.Add(20 * time.Minute),
	}, base)
	if err != nil {
		t.Fatal(err)
	}
	if st.Generation != 2 || st.OwnerNodeID != "node-2" {
		t.Fatalf("unexpected refreshed state: %+v", st)
	}

	// Stale generation regression fails closed.
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID:  "acct-1",
		LineageID:  "lin-a",
		Generation: 1,
	}, base); !errors.Is(err, relayserver.ErrStaleOwnerGeneration) {
		t.Fatalf("stale generation err = %v, want ErrStaleOwnerGeneration", err)
	}

	// Competing second lineage for same account fails closed (prevents split-brain).
	cur, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID:  "acct-1",
		LineageID:  "lin-b",
		Generation: 99,
	}, base)
	if !errors.Is(err, relayserver.ErrOwnerSlotConflict) {
		t.Fatalf("competing lineage err = %v, want ErrOwnerSlotConflict", err)
	}
	if cur.LineageID != "lin-a" {
		t.Fatalf("conflict should return canonical slot lin-a, got %+v", cur)
	}

	// Release by wrong lineage fails closed; release by canonical succeeds.
	if err := reg.Release("acct-1", "lin-b", base); !errors.Is(err, relayserver.ErrOwnerSlotConflict) {
		t.Fatalf("wrong lineage release err = %v, want ErrOwnerSlotConflict", err)
	}

	// Capacity bound (maxSlots=2): add acct-2 with short lease, then verify acct-3 fails closed while both live.
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-2", LineageID: "lin-2", Generation: 1, ExpiresAt: base.Add(5 * time.Minute),
	}, base); err != nil {
		t.Fatal(err)
	}
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-3", LineageID: "lin-3", Generation: 1,
	}, base); !errors.Is(err, relayserver.ErrOwnerSlotsFull) {
		t.Fatalf("full registry err = %v, want ErrOwnerSlotsFull", err)
	}

	// Once acct-2 expires (+5m), claiming acct-3 prunes expired slot and succeeds.
	after5m := base.Add(5 * time.Minute)
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-3", LineageID: "lin-3", Generation: 1,
	}, after5m); err != nil {
		t.Fatalf("claim after expired slot prune failed: %v", err)
	}
	if reg.Len() != 2 {
		t.Fatalf("Len() = %d, want 2", reg.Len())
	}

	// Canonical release works.
	if err := reg.Release("acct-1", "lin-a", after5m); err != nil {
		t.Fatal(err)
	}
	if _, ok := reg.Get("acct-1", after5m); ok {
		t.Fatal("acct-1 slot should be gone after release")
	}
}

func TestOwnerSlotConcurrentClaimRaceAdmitsStrictlyOneLineage(t *testing.T) {
	rs := defaults(t)
	const racers = 32
	start := make(chan struct{})
	var wg sync.WaitGroup
	var winners atomic.Int32
	var conflicts atomic.Int32
	var winnerLineage sync.Map

	for i := range racers {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			lin := "lineage-" + string(rune('A'+(id%26))) + "-" + string(rune('0'+(id/26)))
			<-start
			st, err := rs.Relay.ClaimOwnerSlot(relayserver.OwnerLineageClaim{
				AccountID:   "acct-race",
				LineageID:   lin,
				OwnerNodeID: "node-" + lin,
				Generation:  1,
			})
			if err == nil {
				winners.Add(1)
				winnerLineage.Store(st.LineageID, true)
			} else if errors.Is(err, relayserver.ErrOwnerSlotConflict) {
				conflicts.Add(1)
			} else {
				t.Errorf("unexpected error: %v", err)
			}
		}(i)
	}
	close(start)
	wg.Wait()

	if got := winners.Load(); got != 1 {
		t.Fatalf("winners = %d, want strictly 1", got)
	}
	if got := conflicts.Load(); got != racers-1 {
		t.Fatalf("conflicts = %d, want %d", got, racers-1)
	}
	st, ok := rs.Relay.OwnerSlot("acct-race")
	if !ok {
		t.Fatal("expected canonical slot for acct-race")
	}
	if _, ok := winnerLineage.Load(st.LineageID); !ok {
		t.Fatalf("stored canonical lineage %q did not match winner", st.LineageID)
	}
}

func TestOwnerSlotConnectionEnforcementTransferKickAndHTTP(t *testing.T) {
	secret := []byte("owner-slot-test-hmac-secret-key!")
	clk := newTestClock(time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC))

	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.Now = clk.Now
	rs.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(secret)
	rs.Relay.RevocationAdminToken = "owner-admin-secret"
	rs.Start()
	t.Cleanup(rs.Close)

	now := clk.Now()

	// Claim canonical slot for acct-1 -> lin-1 via HTTP POST /owner-slot/claim.
	claimBody, _ := json.Marshal(relayserver.OwnerLineageClaim{
		AccountID:   "acct-1",
		LineageID:   "lin-1",
		OwnerNodeID: "node-1",
		Generation:  1,
	})
	req, _ := http.NewRequest(http.MethodPost, rs.URL+"/owner-slot/claim", bytes.NewReader(claimBody))
	req.Header.Set("Authorization", "Bearer owner-admin-secret")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("POST /owner-slot/claim = %d, want 200", resp.StatusCode)
	}

	// Competing lineage claim via HTTP returns 409 Conflict.
	badClaim, _ := json.Marshal(relayserver.OwnerLineageClaim{
		AccountID:  "acct-1",
		LineageID:  "lin-competing",
		Generation: 2,
	})
	req, _ = http.NewRequest(http.MethodPost, rs.URL+"/owner-slot/claim", bytes.NewReader(badClaim))
	req.Header.Set("Authorization", "Bearer owner-admin-secret")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusConflict {
		t.Fatalf("competing /owner-slot/claim = %d, want 409", resp.StatusCode)
	}

	// GET /owner-slot returns canonical slot.
	req, _ = http.NewRequest(http.MethodGet, rs.URL+"/owner-slot?accountId=acct-1", nil)
	req.Header.Set("Authorization", "Bearer owner-admin-secret")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	var getReply struct {
		OK   bool                       `json:"ok"`
		Slot relayserver.OwnerSlotState `json:"slot"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&getReply); err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !getReply.OK || getReply.Slot.LineageID != "lin-1" {
		t.Fatalf("GET /owner-slot = %d %+v", resp.StatusCode, getReply)
	}

	// Connect an active uplink + client under canonical (acct-1, lin-1), plus an unrelated (acct-2, lin-other) client.
	nodeIDObj, _ := ident.Generate(nil)
	nodeID := nodeIDObj.NodeID()
	upTok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-up", Subject: "acct-1", AccountID: "acct-1", OwnerLineageID: "lin-1",
		IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	up := nodeWithJWT(t, rs, nodeIDObj, upTok)

	cLin1Tok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-c1", Subject: "acct-1", AccountID: "acct-1", OwnerLineageID: "lin-1",
		IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	cLin1 := clientWithJWT(t, rs, nodeID, cLin1Tok)
	sid1 := up.expect(t, wire.FrameOpen, 0).SID
	up.frameOut(wire.FrameData, sid1, []byte("ok-lin1"))
	if got := string(<-cLin1.msgs); got != "ok-lin1" {
		t.Fatalf("got %q", got)
	}

	// Competing lineage connection on acct-1 is rejected at handshake with HTTP 409 Conflict!
	cConflictTok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-bad", Subject: "acct-1", AccountID: "acct-1", OwnerLineageID: "lin-2",
		IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	uClient, _ := wire.WebSocketURL(rs.URL, "/v1/client/"+nodeID)
	if _, res, err := dialWithHeader(t, uClient, authHeader(cConflictTok)); err == nil || res == nil || res.StatusCode != http.StatusConflict {
		t.Fatalf("competing lineage dial: err=%v res=%v, want 409", err, res)
	}

	// Transfer with stale generation fails closed (ErrStaleOwnerGeneration).
	if _, _, err := rs.Relay.TransferOwnerSlot("acct-1", "lin-1", relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "lin-2", Generation: 1,
	}); !errors.Is(err, relayserver.ErrStaleOwnerGeneration) {
		t.Fatalf("transfer stale gen err = %v, want ErrStaleOwnerGeneration", err)
	}

	// Transfer with wrong fromLineageID fails closed (ErrOwnerSlotConflict).
	if _, _, err := rs.Relay.TransferOwnerSlot("acct-1", "lin-wrong", relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "lin-2", Generation: 2,
	}); !errors.Is(err, relayserver.ErrOwnerSlotConflict) {
		t.Fatalf("transfer wrong from err = %v, want ErrOwnerSlotConflict", err)
	}

	// Atomic transfer from lin-1 -> lin-2 (gen 2) via HTTP POST /owner-slot/transfer kicks active lin-1 sockets (4409).
	transferReq := map[string]any{
		"accountId":     "acct-1",
		"fromLineageId": "lin-1",
		"next": relayserver.OwnerLineageClaim{
			AccountID:   "acct-1",
			LineageID:   "lin-2",
			OwnerNodeID: "node-2",
			Generation:  2,
		},
	}
	tb, _ := json.Marshal(transferReq)
	req, _ = http.NewRequest(http.MethodPost, rs.URL+"/owner-slot/transfer", bytes.NewReader(tb))
	req.Header.Set("Authorization", "Bearer owner-admin-secret")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	var trReply struct {
		OK     bool                       `json:"ok"`
		Kicked int                        `json:"kicked"`
		Slot   relayserver.OwnerSlotState `json:"slot"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&trReply); err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !trReply.OK || trReply.Slot.LineageID != "lin-2" || trReply.Kicked != 2 {
		t.Fatalf("transfer reply = %d %+v, want 200 ok=true lin-2 kicked=2", resp.StatusCode, trReply)
	}
	waitCloseCode(t, cLin1.closed, int(relayserver.CodeOwnerConflict))
	waitCloseCode(t, up.closed, int(relayserver.CodeOwnerConflict))
	// The 4409 close reaches the clients before the relay's handlers release the lin-1 sockets; until they do, a
	// lin-2 handshake still sees a competing lineage on acct-1 and gets 409 (full CI run 47355687446). Wait, bounded.
	for deadline := time.Now().Add(10 * time.Second); rs.Relay.OwnerLineageSocks("acct-1", "lin-1") != 0; {
		if time.Now().After(deadline) {
			t.Fatalf("relay still holds %d lin-1 sockets 10s after the transfer kicked them", rs.Relay.OwnerLineageSocks("acct-1", "lin-1"))
		}
		time.Sleep(5 * time.Millisecond)
	}

	// Old lineage lin-1 is now rejected with 409, while new lineage lin-2 connects cleanly!
	if _, res, err := dialWithHeader(t, uClient, authHeader(cLin1Tok)); err == nil || res == nil || res.StatusCode != http.StatusConflict {
		t.Fatalf("superseded lin-1 dial: err=%v res=%v, want 409", err, res)
	}
	up2Tok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-up-2", Subject: "acct-1", AccountID: "acct-1", OwnerLineageID: "lin-2",
		IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	up2 := nodeWithJWT(t, rs, nodeIDObj, up2Tok)
	cLin2 := clientWithJWT(t, rs, nodeID, cConflictTok)
	sid2 := up2.expect(t, wire.FrameOpen, 0).SID
	up2.frameOut(wire.FrameData, sid2, []byte("now-canonical"))
	if got := string(<-cLin2.msgs); got != "now-canonical" {
		t.Fatalf("got %q", got)
	}
}

func TestUnclaimedAccountStillRejectsCompetingConcurrentLineageConnection(t *testing.T) {
	secret := []byte("unclaimed-account-secret-key-32b")
	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(secret)
	rs.Start()
	t.Cleanup(rs.Close)

	now := time.Now().UTC()
	idA, _ := ident.Generate(nil)
	idB, _ := ident.Generate(nil)

	tokA, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-a", AccountID: "acct-unclaimed", OwnerLineageID: "lin-alpha",
		IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	tokB, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-b", AccountID: "acct-unclaimed", OwnerLineageID: "lin-beta",
		IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})

	_ = nodeWithJWT(t, rs, idA, tokA)

	// Second competing lineage for same account must be rejected with HTTP 409 even without explicit ClaimOwnerSlot.
	uB, _ := wire.WebSocketURL(rs.URL, "/v1/node/"+idB.NodeID())
	if _, res, err := dialWithHeader(t, uB, authHeader(tokB)); err == nil || res == nil || res.StatusCode != http.StatusConflict {
		t.Fatalf("competing unclaimed lineage dial: err=%v res=%v, want 409", err, res)
	}
}

func TestOwnerSlotMonotonicGenerationAcrossReleaseForceReleaseAndExpiry(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	reg := relayserver.NewOwnerSlotRegistry(4)

	// Claim L1 @ gen 1, transfer to L2 @ gen 2.
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L1", Generation: 1,
	}, base); err != nil {
		t.Fatal(err)
	}
	if _, err := reg.Transfer("acct-1", "L1", relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L2", Generation: 2,
	}, base); err != nil {
		t.Fatal(err)
	}

	// Release L2: tombstone records maxGen = 2.
	if err := reg.Release("acct-1", "L2", base); err != nil {
		t.Fatal(err)
	}
	// Reclaiming at gen 1 or gen 2 MUST fail closed with ErrStaleOwnerGeneration.
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L1", Generation: 1,
	}, base); !errors.Is(err, relayserver.ErrStaleOwnerGeneration) {
		t.Fatalf("post-release gen 1 err = %v, want ErrStaleOwnerGeneration", err)
	}
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L1", Generation: 2,
	}, base); !errors.Is(err, relayserver.ErrStaleOwnerGeneration) {
		t.Fatalf("post-release gen 2 err = %v, want ErrStaleOwnerGeneration", err)
	}
	// Reclaiming at gen 3 succeeds!
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L1", Generation: 3,
	}, base); err != nil {
		t.Fatalf("post-release gen 3 failed: %v", err)
	}

	// ForceRelease: tombstone records maxGen = 3.
	if !reg.ForceRelease("acct-1") {
		t.Fatal("ForceRelease returned false, want true")
	}
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L2", Generation: 3,
	}, base); !errors.Is(err, relayserver.ErrStaleOwnerGeneration) {
		t.Fatalf("post-ForceRelease gen 3 err = %v, want ErrStaleOwnerGeneration", err)
	}
	// Claim L2 @ gen 4 with 5m lease.
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L2", Generation: 4, ExpiresAt: base.Add(5 * time.Minute),
	}, base); err != nil {
		t.Fatalf("post-ForceRelease gen 4 failed: %v", err)
	}

	// Advance past lease expiry (+5m): tombstone records maxGen = 4.
	after5m := base.Add(5 * time.Minute)
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L1", Generation: 4,
	}, after5m); !errors.Is(err, relayserver.ErrStaleOwnerGeneration) {
		t.Fatalf("post-expiry gen 4 err = %v, want ErrStaleOwnerGeneration", err)
	}
	if _, err := reg.Claim(relayserver.OwnerLineageClaim{
		AccountID: "acct-1", LineageID: "L1", Generation: 5,
	}, after5m); err != nil {
		t.Fatalf("post-expiry gen 5 failed: %v", err)
	}
}
