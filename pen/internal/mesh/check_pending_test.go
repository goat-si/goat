package mesh

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// serveCheckPending asks one member, as j, what became of j's request.
func serveCheckPending(t *testing.T, member *ident.Identity, s *Store, j *ident.Identity, status func(string) (PendingStatus, bool)) (st PendingStatus, asserted bool, err error) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	srv, cli := pipe()
	served := make(chan struct{})
	go func() {
		defer close(served)
		ServeAccount(ctx, srv, j.NoisePub, AccountAdmission{ID: member, Store: s, Now: time.Now,
			Asserted: func() { asserted = true }, PendingStatus: status})
	}()
	st, err = CheckPending(ctx, cli)
	<-served
	return st, asserted, err
}

func TestCheckPendingIsAnsweredForTheSessionsKeyByCurrentMembersOnly(t *testing.T) {
	f, y, j := detID(1), detID(2), detID(3)
	b, found := newMesh(t, f)
	ay := b.admit(f, y, found)
	s := NewStore(nil, b.meshID)
	if _, err := s.Merge([]*Record{found, ay}); err != nil {
		t.Fatal(err)
	}
	want := PendingStatus{Status: PendingDenied, DeniedUntilMs: 42}
	status := func(noise string) (PendingStatus, bool) { return want, noise == ident.B64.EncodeToString(j.NoisePub) }
	if st, asserted, err := serveCheckPending(t, y, s, j, status); err != nil || st != want || asserted {
		t.Fatalf("a member answers %+v (asserted %v), %v", st, asserted, err)
	}
	var refused *RefusedError
	if _, _, err := serveCheckPending(t, y, s, f, status); !errors.As(err, &refused) || refused.NotMember {
		t.Fatalf("another key hears %v", err)
	}
	// A member from before the question refuses it with the words the joiner knows it by.
	if _, _, err := serveCheckPending(t, y, s, j, nil); !errors.As(err, &refused) || refused.Reason != "expected an assertion" {
		t.Fatalf("an older member answers %v", err)
	}
	if _, err := s.Merge([]*Record{b.sign(f, TypeRevoke, []*Record{ay}, Fields{Subjects: []string{pub(y)}})}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := serveCheckPending(t, y, s, j, status); !errors.As(err, &refused) || !refused.NotMember {
		t.Fatalf("a revoked machine answers %v", err)
	}
}
