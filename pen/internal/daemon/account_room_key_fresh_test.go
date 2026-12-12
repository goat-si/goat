package daemon

import (
	"context"
	"errors"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// stopNode stops n and waits until its Run returned (its listeners and uplinks are gone), leaving the result for the
// cleanup that waits on it too.
func stopNode(t *testing.T, n *node) {
	t.Helper()
	n.d.Stop()
	err := <-n.done
	n.done <- err
}

// twoDesktopRoomKeyMesh signs desktops A and B into one account so they share one mesh. nowA is A's clock.
func twoDesktopRoomKeyMesh(t *testing.T, ctx context.Context, nowA func() time.Time) (a, b *node) {
	t.Helper()
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{AccountID: "acct_roomkey_tick_01", Sub: "google-sub-roomkey-tick", Email: "owner@trygoat.ai", Provider: login.ProviderGoogle}
	f.AutoApprove = &acct
	stA := shortDir(t)
	idA := identity(t, stA, rs.URL, "desktop-a")
	if _, err := mesh.Found(stA, idA, "desktop-a", 1); err != nil {
		t.Fatal(err)
	}
	a = startWith(t, ctx, rs, stA, func(o *Options) { o.Now = nowA })
	b = founder(t, ctx, rs, "desktop-b", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop A login: %v", err)
	}
	unlockMesh(t, a)
	if _, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop B login: %v", err)
	}
	waitUntil(t, 10*time.Second, "desktop B joins desktop A's mesh", func() bool {
		return len(a.d.view().Members) == 2 && len(b.d.view().Members) == 2 && a.d.view().MeshID == b.d.view().MeshID
	})
	return a, b
}

// #5578: Windows can return the same time.Now() for steps separated by real work. A room-key exchange from before a
// request, stamped on the same clock tick the request starts on, must not count as this request's exchange: with B
// gone, A has exchanged nothing during the request and must fail closed.
func TestAccountRoomKeyPreRequestSyncOnTheSameClockTickIsNotFresh(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	var frozen atomic.Pointer[time.Time]
	nowA := func() time.Time {
		if at := frozen.Load(); at != nil {
			return *at
		}
		return time.Now()
	}
	a, b := twoDesktopRoomKeyMesh(t, ctx, nowA)
	phone := testPhonePub(t)
	paired := time.Now().Add(-time.Hour).UTC().Format(time.RFC3339Nano)
	if _, err := a.d.AccountRoomKeyForPhone(ctx, phone, paired); err != nil {
		t.Fatalf("A mints the key: %v", err)
	}

	// From here A's clock reads one instant, as consecutive samples on a coarse Windows clock can.
	tick := time.Now()
	frozen.Store(&tick)
	// A exchanges with B (outbound), and B exchanges with A (inbound): both on A's tick.
	if _, err := a.d.AccountRoomKeyForPhone(ctx, phone, paired); err != nil {
		t.Fatalf("A with B up: %v", err)
	}
	if _, err := b.d.AccountRoomKeyForPhone(ctx, testPhonePub(t), paired); err != nil {
		t.Fatalf("B with A up: %v", err)
	}

	stopNode(t, b)
	if _, err := a.d.AccountRoomKeyForPhone(ctx, phone, paired); !errors.Is(err, ErrRevocationSyncRequired) {
		t.Fatalf("A handed the key out on exchanges from before the request (same clock tick): %v", err)
	}
}
