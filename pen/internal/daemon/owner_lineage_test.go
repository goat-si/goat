package daemon

import (
	"context"
	"errors"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestOwnerLineageGuardSingleSlotAndSplitBrainRejection(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	g := NewOwnerLineageGuard(func() time.Time { return base })

	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{AccountSub: "sub-1", LineageID: "lin-a", Generation: 0}); !errors.Is(err, ErrInvalidOwnerLineage) {
		t.Fatalf("gen 0 err = %v, want ErrInvalidOwnerLineage", err)
	}
	if err := g.VerifyOwnerLineage("sub-1", "lin-a"); !errors.Is(err, ErrOwnerLineageNotFound) {
		t.Fatalf("verify unclaimed err = %v, want ErrOwnerLineageNotFound", err)
	}

	// Claim canonical slot.
	st, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub:  "sub-1",
		LineageID:   "lin-a",
		MeshID:      "mesh-a",
		OwnerNodeID: "node-1",
		Generation:  1,
		Lamport:     1,
	})
	if err != nil {
		t.Fatal(err)
	}
	if st.LineageID != "lin-a" || st.MeshID != "mesh-a" || st.Generation != 1 {
		t.Fatalf("unexpected state: %+v", st)
	}
	if err := g.VerifyOwnerLineage("sub-1", "lin-a"); err != nil {
		t.Fatalf("verify canonical failed: %v", err)
	}
	if err := g.VerifyOwnerLineage("sub-1", "lin-b"); !errors.Is(err, ErrSplitBrainOwnerLineage) {
		t.Fatalf("verify competing err = %v, want ErrSplitBrainOwnerLineage", err)
	}

	// Idempotent update on same lineage with advancing generation succeeds.
	st, err = g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub:  "sub-1",
		LineageID:   "lin-a",
		MeshID:      "mesh-a",
		OwnerNodeID: "node-2",
		Generation:  2,
		Lamport:     2,
	})
	if err != nil {
		t.Fatal(err)
	}
	if st.Generation != 2 || st.OwnerNodeID != "node-2" {
		t.Fatalf("updated state = %+v", st)
	}

	// Stale generation regression fails closed.
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "sub-1",
		LineageID:  "lin-a",
		Generation: 1,
	}); !errors.Is(err, ErrStaleOwnerLineageGeneration) {
		t.Fatalf("stale generation err = %v, want ErrStaleOwnerLineageGeneration", err)
	}

	// Competing second lineage fails closed with ErrSplitBrainOwnerLineage.
	cur, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "sub-1",
		LineageID:  "lin-b",
		MeshID:     "mesh-b",
		Generation: 10,
	})
	if !errors.Is(err, ErrSplitBrainOwnerLineage) {
		t.Fatalf("split-brain claim err = %v, want ErrSplitBrainOwnerLineage", err)
	}
	if cur.LineageID != "lin-a" {
		t.Fatalf("conflict should report canonical lin-a, got %+v", cur)
	}

	// Competing second meshID even with same lineageID fails closed.
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "sub-1",
		LineageID:  "lin-a",
		MeshID:     "mesh-other",
		Generation: 3,
	}); !errors.Is(err, ErrSplitBrainOwnerLineage) {
		t.Fatalf("competing meshID err = %v, want ErrSplitBrainOwnerLineage", err)
	}
}

func TestOwnerLineageGuardConcurrentClaimRaceAdmitsStrictlyOne(t *testing.T) {
	g := NewOwnerLineageGuard(time.Now)
	const racers = 32
	start := make(chan struct{})
	var wg sync.WaitGroup
	var winners atomic.Int32
	var conflicts atomic.Int32
	var winningLineage sync.Map

	for i := range racers {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			lin := "lin-" + string(rune('a'+(id%26))) + "-" + string(rune('0'+(id/26)))
			<-start
			st, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
				AccountSub:  "sub-race",
				LineageID:   lin,
				MeshID:      lin,
				OwnerNodeID: "node-" + lin,
				Generation:  1,
			})
			if err == nil {
				winners.Add(1)
				winningLineage.Store(st.LineageID, true)
			} else if errors.Is(err, ErrSplitBrainOwnerLineage) {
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
	cur, ok := g.Current("sub-race")
	if !ok {
		t.Fatal("expected canonical lineage for sub-race")
	}
	if _, ok := winningLineage.Load(cur.LineageID); !ok {
		t.Fatalf("current canonical lineage %q did not match winner", cur.LineageID)
	}
}

func TestDaemonTransferOwnerLineageEvictsSupersededSessions(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	n := founder(t, ctx, rs, "owner-a", nil)

	if _, err := n.d.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub:  "acct-1",
		LineageID:   "lin-1",
		MeshID:      "mesh-1",
		OwnerNodeID: n.d.NodeID(),
		Generation:  1,
	}); err != nil {
		t.Fatal(err)
	}

	kickedLin1 := make(chan uint16, 1)
	var kickedOther atomic.Int32

	h1, err := n.d.TrackTokenSession(TokenSession{
		ID:             "tok-lin1",
		AccountID:      "acct-1",
		OwnerLineageID: "lin-1",
		Close: func(code uint16, _ string) {
			kickedLin1 <- code
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer n.d.UntrackTokenSession(h1)

	// Unrelated account session must not be affected.
	hOther, err := n.d.TrackTokenSession(TokenSession{
		ID:             "tok-other",
		AccountID:      "acct-2",
		OwnerLineageID: "lin-other",
		Close: func(uint16, string) {
			kickedOther.Add(1)
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer n.d.UntrackTokenSession(hOther)

	// Competing session for acct-1 under lin-2 is rejected before transfer.
	if _, err := n.d.TrackTokenSession(TokenSession{
		ID:             "tok-split",
		AccountID:      "acct-1",
		OwnerLineageID: "lin-2",
	}); !errors.Is(err, ErrSplitBrainOwnerLineage) {
		t.Fatalf("competing lineage session err = %v, want ErrSplitBrainOwnerLineage", err)
	}

	// Transfer with stale generation fails closed and leaves lin-1 session alive.
	if _, _, err := n.d.TransferOwnerLineage("acct-1", "lin-1", CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "lin-2", Generation: 1,
	}); !errors.Is(err, ErrStaleOwnerLineageGeneration) {
		t.Fatalf("stale transfer err = %v, want ErrStaleOwnerLineageGeneration", err)
	}
	select {
	case code := <-kickedLin1:
		t.Fatalf("lin-1 session kicked prematurely with %d", code)
	default:
	}

	// Authorized atomic transfer lin-1 -> lin-2 (gen 2) kicks lin-1 session with CodeReplaced (4409).
	st, kicked, err := n.d.TransferOwnerLineage("acct-1", "lin-1", CanonicalOwnerLineage{
		AccountSub:  "acct-1",
		LineageID:   "lin-2",
		MeshID:      "mesh-2",
		OwnerNodeID: "node-new",
		Generation:  2,
	})
	if err != nil {
		t.Fatal(err)
	}
	if st.LineageID != "lin-2" || st.Generation != 2 || kicked != 1 {
		t.Fatalf("transfer = %+v kicked=%d, want lin-2 gen=2 kicked=1", st, kicked)
	}
	select {
	case code := <-kickedLin1:
		if code != wire.CodeReplaced {
			t.Fatalf("kicked code = %d, want %d", code, wire.CodeReplaced)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("superseded lin-1 session was not kicked")
	}
	if kickedOther.Load() != 0 {
		t.Fatal("unrelated account session was wrongly kicked")
	}

	// Superseded lin-1 is now rejected, while new canonical lin-2 is admitted.
	if _, err := n.d.TrackTokenSession(TokenSession{AccountID: "acct-1", OwnerLineageID: "lin-1"}); !errors.Is(err, ErrSplitBrainOwnerLineage) {
		t.Fatalf("superseded lin-1 session err = %v, want ErrSplitBrainOwnerLineage", err)
	}
	h2, err := n.d.TrackTokenSession(TokenSession{AccountID: "acct-1", OwnerLineageID: "lin-2"})
	if err != nil {
		t.Fatalf("new canonical lin-2 session rejected: %v", err)
	}
	n.d.UntrackTokenSession(h2)
}

func TestOwnerLineageReconcilesWithMeshViewAccountAndOwner(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	// Create a v2 (EpochShared) mesh with an initial owner record and an account binding.
	st1 := shortDir(t)
	id1 := identity(t, st1, rs.URL, "mac-owner")
	ms1, err := mesh.FoundWithOwner(st1, id1, "mac-owner", "Primary Owner", 1000)
	if err != nil {
		t.Fatal(err)
	}
	key := mesh.LoginKey{Kid: login.Kid(id1.NoisePub), Pub: ident.B64.EncodeToString(id1.NoisePub)}
	acct := &mesh.Account{LoginURL: "https://login.example", LoginKey: key, Sub: "acct-sub-42"}
	if _, err := ms1.Append(id1, mesh.TypeAccount, 1001, mesh.Fields{Bind: acct}); err != nil {
		t.Fatal(err)
	}

	n := start(t, ctx, rs, st1, nil)

	// Daemon startup should have reconciled the initial view into the 1-slot owner guard.
	cur, ok := n.d.OwnerLineageGuard().Current("acct-sub-42")
	if !ok {
		t.Fatal("expected canonical owner lineage slot to be reconciled from initial mesh.View")
	}
	if cur.MeshID != ms1.MeshID || cur.LineageID != ms1.MeshID || cur.OwnerNodeID != id1.NodeID() || cur.Lamport != 1 {
		t.Fatalf("reconciled slot = %+v, want mesh=%s owner=%s lamport=1", cur, ms1.MeshID, id1.NodeID())
	}

	// Updating owner metadata advances Lamport cleanly while keeping Generation separate (P3-3).
	if _, err := n.d.mesh().SetOwner(id1, "Updated Owner", 1002); err != nil {
		t.Fatal(err)
	}
	updated, bound, err := n.d.ReconcileOwnerLineage(n.d.view())
	if err != nil || !bound {
		t.Fatalf("reconcile updated view: bound=%v err=%v", bound, err)
	}
	if updated.Lamport != 2 || updated.Generation != 1 {
		t.Fatalf("updated slot = %+v, want lamport=2 generation=1", updated)
	}

	// A second competing mesh bound to the SAME Account.Sub must fail closed with ErrSplitBrainOwnerLineage!
	st2 := shortDir(t)
	id2 := identity(t, st2, rs.URL, "rogue-owner")
	ms2, err := mesh.FoundWithOwner(st2, id2, "rogue-owner", "Competing Owner", 2000)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := ms2.Append(id2, mesh.TypeAccount, 2001, mesh.Fields{Bind: acct}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := n.d.ReconcileOwnerLineage(ms2.View()); !errors.Is(err, ErrSplitBrainOwnerLineage) {
		t.Fatalf("reconciling competing mesh view err = %v, want ErrSplitBrainOwnerLineage", err)
	}
}

func TestOwnerLineageMonotonicGenerationAcrossReleaseAndForceRelease(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	g := NewOwnerLineageGuard(func() time.Time { return base })

	// Claim L1 @ gen 1 -> transfer to L2 @ gen 2.
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L1", Generation: 1,
	}); err != nil {
		t.Fatal(err)
	}
	if _, err := g.TransferOwnerLineage("acct-1", "L1", CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L2", Generation: 2,
	}); err != nil {
		t.Fatal(err)
	}

	// Release L2: tombstone retains maxGen = 2.
	if err := g.ReleaseOwnerLineage("acct-1", "L2"); err != nil {
		t.Fatal(err)
	}
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L1", Generation: 1,
	}); !errors.Is(err, ErrStaleOwnerLineageGeneration) {
		t.Fatalf("post-release gen 1 err = %v, want ErrStaleOwnerLineageGeneration", err)
	}
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L1", Generation: 2,
	}); !errors.Is(err, ErrStaleOwnerLineageGeneration) {
		t.Fatalf("post-release gen 2 err = %v, want ErrStaleOwnerLineageGeneration", err)
	}
	// Claim L1 @ gen 3 succeeds.
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L1", Generation: 3,
	}); err != nil {
		t.Fatalf("post-release gen 3 failed: %v", err)
	}

	// ForceRelease: tombstone retains maxGen = 3.
	if !g.ForceReleaseOwnerLineage("acct-1") {
		t.Fatal("ForceReleaseOwnerLineage returned false, want true")
	}
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L2", Generation: 3,
	}); !errors.Is(err, ErrStaleOwnerLineageGeneration) {
		t.Fatalf("post-ForceRelease gen 3 err = %v, want ErrStaleOwnerLineageGeneration", err)
	}
	if _, err := g.ClaimOwnerLineage(CanonicalOwnerLineage{
		AccountSub: "acct-1", LineageID: "L2", Generation: 4,
	}); err != nil {
		t.Fatalf("post-ForceRelease gen 4 failed: %v", err)
	}
}
