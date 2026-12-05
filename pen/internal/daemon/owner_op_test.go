package daemon

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// sharedFounder starts a node that founded a Pen 2 (shared-epoch) mesh without an owner record, as
// goat2-host's supervised `goat2-pen up --service` does on first run.
func sharedFounder(t *testing.T, ctx context.Context, rs *relaytest.Server, name string) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, name)
	if _, err := mesh.FoundV(mesh.EpochShared, st, id, name, 1); err != nil {
		t.Fatal(err)
	}
	return start(t, ctx, rs, st, nil)
}

// The first-run screen reads the owner name through status and sets it through the owner op: the node
// signs an owner record, status carries it, and a second identical set signs nothing new.
func TestOwnerOpSignsTheOwnerRecordAndStatusCarriesIt(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := sharedFounder(t, ctx, rs, "a")

	var before Status
	if err := Call(a.st, Request{Op: "status"}, &before); err != nil {
		t.Fatal(err)
	}
	if before.Owner != nil {
		t.Fatalf("a mesh founded without --owner reports owner %+v", before.Owner)
	}

	var after Status
	if err := Call(a.st, Request{Op: "owner", OwnerName: "병준 Kim"}, &after); err != nil {
		t.Fatal(err)
	}
	if after.Owner == nil || after.Owner.OwnerName != "병준 Kim" {
		t.Fatalf("owner answer = %+v, want ownerName 병준 Kim", after.Owner)
	}
	records := a.ls(t).Records

	var again Status
	if err := Call(a.st, Request{Op: "owner", OwnerName: "병준 Kim"}, &again); err != nil {
		t.Fatal(err)
	}
	if got := a.ls(t).Records; got != records {
		t.Fatalf("setting the same owner name again signed a record: %d -> %d", records, got)
	}

	var status Status
	if err := Call(a.st, Request{Op: "status"}, &status); err != nil {
		t.Fatal(err)
	}
	if status.Owner == nil || status.Owner.OwnerName != "병준 Kim" || status.Owner.UpdatedAt <= 0 {
		t.Fatalf("status owner = %+v", status.Owner)
	}
	if v := a.d.view(); v.Owner == nil || v.Owner.OwnerName != "병준 Kim" || v.Owner.Lamport != 1 {
		t.Fatalf("view owner = %+v", v.Owner)
	}

	if err := Call(a.st, Request{Op: "owner", OwnerName: "Jun"}, &status); err != nil {
		t.Fatal(err)
	}
	if v := a.d.view(); v.Owner == nil || v.Owner.OwnerName != "Jun" || v.Owner.Lamport != 2 {
		t.Fatalf("renamed view owner = %+v, want Jun at lamport 2", v.Owner)
	}
}

// A rename keeps the account binding and avatar of the current owner record: only the name changes.
func TestOwnerOpKeepsTheAccountIDAndAvatar(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.FoundWithOwnerProfile(st, id, "a", mesh.OwnerProfile{OwnerName: "Old", AccountID: "acc_1", Avatar: "🐐"}, 1); err != nil {
		t.Fatal(err)
	}
	a := start(t, ctx, rs, st, nil)
	var s Status
	if err := Call(a.st, Request{Op: "owner", OwnerName: "New"}, &s); err != nil {
		t.Fatal(err)
	}
	v := a.d.view()
	if v.Owner == nil || v.Owner.OwnerName != "New" || v.Owner.AccountID != "acc_1" || v.Owner.Avatar != "🐐" {
		t.Fatalf("view owner after rename = %+v", v.Owner)
	}
}

func TestOwnerOpRefusesAnInvalidName(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := sharedFounder(t, ctx, rs, "a")
	for _, bad := range []string{"", "   ", "a\nb", strings.Repeat("x", 65)} {
		var s Status
		err := Call(a.st, Request{Op: "owner", OwnerName: bad}, &s)
		if err == nil || !strings.Contains(err.Error(), "owner name") {
			t.Fatalf("owner %q: err = %v, want an owner name refusal", bad, err)
		}
	}
	if v := a.d.view(); v.Owner != nil {
		t.Fatalf("a refused owner set left owner %+v", v.Owner)
	}
}

// The owner record reaches the other members.
func TestOwnerOpReachesAnotherMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := sharedFounder(t, ctx, rs, "a")
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	var s Status
	if err := Call(a.st, Request{Op: "owner", OwnerName: "Jun"}, &s); err != nil {
		t.Fatal(err)
	}
	eventually(t, 10*time.Second, "b sees the owner name", func() bool {
		var bs Status
		if err := Call(b.st, Request{Op: "status"}, &bs); err != nil {
			return false
		}
		return bs.Owner != nil && bs.Owner.OwnerName == "Jun"
	})
}
