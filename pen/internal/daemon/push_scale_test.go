package daemon

import (
	"context"
	"fmt"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestPushWithinCapsPeakConcurrency(t *testing.T) {
	const total = 32
	members := make([]mesh.Member, 0, total+1)
	members = append(members, mesh.Member{NodeID: "self", Name: "self"})
	for i := range total {
		members = append(members, mesh.Member{
			NodeID: fmt.Sprintf("node-%02d", total-i),
			Name:   fmt.Sprintf("m-%02d", total-i),
		})
	}

	for _, tc := range []struct {
		name       string
		configured int
		wantCap    int64
	}{
		{"explicit cap 4", 4, 4},
		{"default cap", 0, DefaultPushConcurrency},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var active, peak, calls atomic.Int64
			d := &Daemon{
				nodeID: "self",
				opt:    Options{PushConcurrency: tc.configured},
				pushFunc: func(ctx context.Context, m mesh.Member, limit time.Duration) string {
					cur := active.Add(1)
					for {
						old := peak.Load()
						if cur <= old || peak.CompareAndSwap(old, cur) {
							break
						}
					}
					calls.Add(1)
					time.Sleep(5 * time.Millisecond)
					active.Add(-1)
					return "taken"
				},
			}
			got := d.pushWithin(context.Background(), members, time.Second)
			if len(got) != total {
				t.Fatalf("got %d results, want %d", len(got), total)
			}
			if calls.Load() != total {
				t.Fatalf("got %d push calls, want %d", calls.Load(), total)
			}
			if p := peak.Load(); p > tc.wantCap {
				t.Fatalf("peak concurrency = %d, want <= %d", p, tc.wantCap)
			}
			for i, r := range got {
				if r.Result != "taken" {
					t.Fatalf("result %d (%s) = %q, want taken", i, r.Name, r.Result)
				}
				if i > 0 && got[i-1].Name > r.Name {
					t.Fatalf("results not sorted by name: %q before %q", got[i-1].Name, r.Name)
				}
			}
		})
	}
}

func TestPushWithinSkipsDialWhenContextAlreadyCancelled(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()

	var calls atomic.Int64
	d := &Daemon{
		nodeID: "self",
		opt:    Options{PushConcurrency: 4},
		pushFunc: func(ctx context.Context, m mesh.Member, limit time.Duration) string {
			calls.Add(1)
			return "taken"
		},
	}
	members := make([]mesh.Member, 12)
	for i := range members {
		members[i] = mesh.Member{NodeID: fmt.Sprintf("n-%02d", i), Name: fmt.Sprintf("m-%02d", i)}
	}
	got := d.pushWithin(ctx, members, time.Second)
	if calls.Load() != 0 {
		t.Fatalf("pushFunc called %d times on cancelled ctx, want 0", calls.Load())
	}
	if len(got) != len(members) {
		t.Fatalf("got %d results, want %d", len(got), len(members))
	}
	for _, r := range got {
		if !strings.HasPrefix(r.Result, "error: ") {
			t.Fatalf("member %s got %q, want error prefix", r.Name, r.Result)
		}
	}
}

func TestDefaultSyncEveryIsDisabledAndExplicitSyncEveryRunsWithJitter(t *testing.T) {
	st := shortDir(t)
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	cfg := state.Config{Name: "node"}
	cfg.SetRelays([]string{"http://127.0.0.1:1"})
	if err := st.SaveConfig(cfg); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "node", 1); err != nil {
		t.Fatal(err)
	}
	d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none"})
	if err != nil {
		t.Fatal(err)
	}
	if d.opt.SyncEvery != 0 {
		t.Fatalf("default SyncEvery = %v, want 0 (disabled)", d.opt.SyncEvery)
	}

	// Verify jitterDuration stays within +/- 25% and varies across samples.
	const period = 100 * time.Millisecond
	minWant := 75 * time.Millisecond
	maxWant := 125 * time.Millisecond
	seen := map[time.Duration]bool{}
	for range 200 {
		got := jitterDuration(period)
		if got < minWant || got > maxWant {
			t.Fatalf("jitterDuration(%v) = %v, outside [%v, %v]", period, got, minWant, maxWant)
		}
		seen[got] = true
	}
	if len(seen) < 2 {
		t.Fatalf("jitterDuration produced only %d distinct values in 200 draws", len(seen))
	}
	if got := jitterDuration(time.Nanosecond); got != time.Nanosecond {
		t.Fatalf("jitterDuration(1ns) = %v, want 1ns", got)
	}

	// Verify everyJittered fires periodically and exits promptly on ctx cancel.
	ctx, cancel := context.WithCancel(context.Background())
	ticks := make(chan struct{}, 8)
	done := make(chan struct{})
	go func() {
		defer close(done)
		d.everyJittered(ctx, 10*time.Millisecond, func() {
			select {
			case ticks <- struct{}{}:
			default:
			}
		})
	}()
	for i := range 2 {
		select {
		case <-ticks:
		case <-time.After(2 * time.Second):
			cancel()
			t.Fatalf("everyJittered did not fire tick %d within 2s", i+1)
		}
	}
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("everyJittered did not stop after ctx cancel")
	}
}

func TestSelectPeriodicTargetsUsesFullPushForSmallMeshAndGossipFanoutForLargeMesh(t *testing.T) {
	// Small mesh (<= DefaultGossipThreshold): deterministic full peer list excluding self.
	small := make([]mesh.Member, 0, DefaultGossipThreshold+1)
	small = append(small, mesh.Member{NodeID: "self", Name: "self"})
	for i := range DefaultGossipThreshold {
		small = append(small, mesh.Member{NodeID: fmt.Sprintf("n-%03d", i), Name: fmt.Sprintf("m-%03d", i)})
	}
	gotSmall := selectPeriodicTargets("self", small)
	if len(gotSmall) != DefaultGossipThreshold {
		t.Fatalf("small mesh periodic targets = %d, want %d", len(gotSmall), DefaultGossipThreshold)
	}
	for _, m := range gotSmall {
		if m.NodeID == "self" {
			t.Fatal("small mesh periodic targets included self")
		}
	}

	// Large mesh (> DefaultGossipThreshold): bounded gossip fan-out of DefaultGossipFanout distinct peers.
	const total = 100
	large := make([]mesh.Member, 0, total+1)
	large = append(large, mesh.Member{NodeID: "self", Name: "self"})
	for i := range total {
		large = append(large, mesh.Member{NodeID: fmt.Sprintf("n-%03d", i), Name: fmt.Sprintf("m-%03d", i)})
	}
	seenAcrossTicks := map[string]bool{}
	for range 20 {
		got := selectPeriodicTargets("self", large)
		if len(got) != DefaultGossipFanout {
			t.Fatalf("large mesh periodic targets = %d, want %d", len(got), DefaultGossipFanout)
		}
		perTick := map[string]bool{}
		for _, m := range got {
			if m.NodeID == "self" {
				t.Fatal("large mesh periodic targets included self")
			}
			if perTick[m.NodeID] {
				t.Fatalf("duplicate peer %s in single gossip sample", m.NodeID)
			}
			perTick[m.NodeID] = true
			seenAcrossTicks[m.NodeID] = true
		}
	}
	if len(seenAcrossTicks) <= DefaultGossipFanout {
		t.Fatalf("gossip sample did not vary across 20 ticks (only saw %d distinct peers)", len(seenAcrossTicks))
	}
}
