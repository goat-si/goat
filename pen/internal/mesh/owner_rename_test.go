package mesh

import (
	"sync"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// The owner control op renames through RenameOwner: the current record is read and the new one appended under one
// store lock, so concurrent renames to one name sign exactly one record and a rename never re-signs account or avatar
// fields older than the record it supersedes (review P1 on goat2_p10_owner_host@1d8a0fbcacc).
func TestRenameOwnerReadsAndSignsInOneLockedStep(t *testing.T) {
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	f := detID(1)
	s, err := FoundWithOwnerProfile(st, f, "founder", OwnerProfile{OwnerName: "Old", AccountID: "acc_1", Avatar: "🐐"}, 500)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.SetOwnerProfile(f, OwnerProfile{OwnerName: "Old", AccountID: "acc_2", Avatar: "🦙"}, 600); err != nil {
		t.Fatal(err)
	}
	before := s.Len()
	var wg sync.WaitGroup
	signed := make(chan *Record, 20)
	for range 20 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			r, err := s.RenameOwner(f, "New", 700)
			if err != nil {
				t.Error(err)
				return
			}
			if r != nil {
				signed <- r
			}
		}()
	}
	wg.Wait()
	close(signed)
	if n := len(signed); n != 1 {
		t.Fatalf("20 concurrent renames to one name signed %d records, want 1", n)
	}
	o := s.View().Owner
	if o == nil || o.OwnerName != "New" || o.AccountID != "acc_2" || o.Avatar != "🦙" || o.Lamport != 3 {
		t.Fatalf("owner after rename = %+v, want New with acc_2, 🦙 at lamport 3", o)
	}
	if s.Len() != before {
		t.Fatalf("owner singleton grew the store: %d -> %d records", before, s.Len())
	}
	if r, err := s.RenameOwner(f, "New", 800); r != nil || err != nil {
		t.Fatalf("same name again = %v, %v; want nothing signed", r, err)
	}
	if _, err := s.RenameOwner(f, " ", 900); err == nil {
		t.Fatal("RenameOwner accepted a blank name")
	}
}
