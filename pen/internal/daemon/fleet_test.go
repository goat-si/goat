package daemon

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// The relay test mode end to end: a real daemon started from the home a fleet wrote is a member of the fleet's mesh,
// and its start-up sync reaches every fake member, which then shows online.
func TestADaemonStartedFromAFleetsHomeSeesEveryFakeMemberOnline(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	defer cancel()
	const n = 40
	rs := relaytest.NewUnstarted()
	rs.Relay.MaxPerIP = 2*n + 64 // the fleet's uplinks and the daemon's sessions all come from 127.0.0.1
	rs.Start()
	defer rs.Close()
	st := shortDir(t)
	fctx, stop := context.WithCancel(ctx)
	f, err := relaytest.StartFleet(fctx, rs.URL, n, relaytest.FleetOptions{Home: st.Dir, Name: "box"})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { stop(); f.Close() }()
	if err := f.WaitReady(ctx, rs); err != nil {
		t.Fatal(err)
	}
	node := start(t, ctx, rs, st, nil)
	for {
		ls := node.ls(t)
		online := 0
		for _, m := range ls.Members {
			if m.Online && !m.Self {
				online++
			}
		}
		if len(ls.Members) != n+1 || ls.MeshID != f.MeshID {
			t.Fatalf("the daemon lists %d members of %s, want %d of %s", len(ls.Members), ls.MeshID, n+1, f.MeshID)
		}
		if online == n {
			return
		}
		select {
		case <-ctx.Done():
			t.Fatalf("%d of %d fake members online", online, n)
		case <-time.After(100 * time.Millisecond):
		}
	}
}
