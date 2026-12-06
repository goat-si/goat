package relayserver

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"
)

type testInternalPushProvider struct{}

func (testInternalPushProvider) Send(context.Context, PushTarget, PushMessage) (PushOutcome, error) {
	return PushDelivered, nil
}

// P1-2 (1): After a transient compactSeenIOLocked reopen failure leaves seenFile == nil,
// subsequent notify calls must lazily reopen the seen file and recover instead of permanently
// returning errPushStore (HTTP 503), while preserving dedupe durability across restart.
func TestPushSeenReopenFailureRecoversLazily(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "push.json")
	now := time.Now().UTC()
	p, err := NewPushService(PushConfig{
		StorePath:    path,
		CompactEvery: 1,
		Now:          func() time.Time { return now },
		Providers: map[string]PushProvider{
			PushPlatformIOS: testInternalPushProvider{},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()

	owner := string(make([]byte, 32))
	if _, err := p.register(pushRegistration{
		account: "acct_recover", device: "dev-1", platform: PushPlatformIOS,
		env: PushEnvProduction, token: "aabbccdd", owner: owner, tsMs: now.UnixMilli(),
	}); err != nil {
		t.Fatal(err)
	}

	// Inject a transient reopen failure on the next two openSeenIOLocked calls:
	// 1st fails inside compactSeenIOLocked (leaving seenFile == nil),
	// 2nd fails on the immediately following notify (still returns errPushStore, does NOT brick),
	// 3rd succeeds and lazily reopens seenPath!
	var remainingFailures atomic.Int32
	remainingFailures.Store(2)
	p.seenIOMu.Lock()
	p.openSeenHook = func(seenPath string) (*os.File, error) {
		if remainingFailures.Add(-1) >= 0 {
			return nil, errors.New("simulated transient EMFILE")
		}
		return os.OpenFile(seenPath, os.O_WRONLY|os.O_CREATE|os.O_APPEND, 0o600)
	}
	if err := p.compactSeenIOLocked(); err == nil {
		p.seenIOMu.Unlock()
		t.Fatal("expected compactSeenIOLocked to fail on simulated transient open error")
	}
	if p.seenFile != nil {
		p.seenIOMu.Unlock()
		t.Fatal("expected seenFile == nil after transient reopen failure")
	}
	p.seenIOMu.Unlock()

	// While transient failure persists, notify fails closed with errPushStore.
	if _, err := p.notify(pushNotify{
		account: "acct_recover", eventID: "ev-during-outage", kind: PushKindNeedsYou,
		ttl: DefaultPushNeedsYouTTL, host: owner,
	}); !errors.Is(err, errPushStore) {
		t.Fatalf("notify during transient outage = %v, want errPushStore", err)
	}

	// Once transient failure clears, the very next notify lazily reopens seenFile and succeeds!
	res, err := p.notify(pushNotify{
		account: "acct_recover", eventID: "ev-recovered-1", kind: PushKindNeedsYou,
		ttl: DefaultPushNeedsYouTTL, host: owner,
	})
	if err != nil {
		t.Fatalf("notify after transient seenFile == nil failed permanently: %v", err)
	}
	if res.Accepted != 1 {
		t.Fatalf("notify accepted = %d, want 1", res.Accepted)
	}

	// Restarting from disk must still remember ev-recovered-1 as a duplicate.
	if err := p.Close(); err != nil {
		t.Fatal(err)
	}
	p2, err := NewPushService(PushConfig{
		StorePath: path,
		Now:       func() time.Time { return now },
		Providers: map[string]PushProvider{
			PushPlatformIOS: testInternalPushProvider{},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer p2.Close()
	res2, err := p2.notify(pushNotify{
		account: "acct_recover", eventID: "ev-recovered-1", kind: PushKindNeedsYou,
		ttl: DefaultPushNeedsYouTTL, host: owner,
	})
	if err != nil || res2.Duplicate != 1 || res2.Accepted != 0 {
		t.Fatalf("replayed recovered event after restart: res=%+v err=%v, want Duplicate=1", res2, err)
	}
}

// P1-2 (2): Pre-auth source rate limiting must not block on the global PushService.mu lock.
func TestPushAllowSourceDoesNotContendOnGlobalMutex(t *testing.T) {
	p, err := NewPushService(PushConfig{})
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()

	p.mu.Lock()
	done := make(chan bool, 1)
	go func() {
		done <- p.allowSource("198.51.100.1") && p.allowNotifySource("198.51.100.1")
	}()
	select {
	case ok := <-done:
		p.mu.Unlock()
		if !ok {
			t.Fatal("allowSource/allowNotifySource returned false on fresh source")
		}
	case <-time.After(200 * time.Millisecond):
		p.mu.Unlock()
		<-done
		t.Fatal("allowSource/allowNotifySource blocked on PushService.mu")
	}
}

// P1-2 (3): Full-store compaction disk I/O (json.Marshal + writeFileAtomic + fsync) runs outside
// PushService.mu so concurrent notify(), Stats(), and rate-limit checks do not stall behind it.
func TestPushStoreCompactionDoesNotBlockNotifyOrStats(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "push.json")
	now := time.Now().UTC()
	p, err := NewPushService(PushConfig{
		StorePath:    path,
		CompactEvery: 2,
		Now:          func() time.Time { return now },
		Providers: map[string]PushProvider{
			PushPlatformIOS: testInternalPushProvider{},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()

	owner := string(make([]byte, 32))
	if _, err := p.register(pushRegistration{
		account: "acct_compact", device: "dev-1", platform: PushPlatformIOS,
		env: PushEnvProduction, token: "aabbccdd", owner: owner, tsMs: now.UnixMilli(),
	}); err != nil {
		t.Fatal(err)
	}

	entered := make(chan struct{})
	release := make(chan struct{})
	var hooked atomic.Bool
	p.journalMu.Lock()
	p.writeAtomicHook = func(target string, b []byte) error {
		if target == path && hooked.CompareAndSwap(false, true) {
			close(entered)
			<-release
		}
		return writeFileAtomic(target, b)
	}
	p.journalMu.Unlock()

	regDone := make(chan error, 1)
	go func() {
		_, err := p.register(pushRegistration{
			account: "acct_compact", device: "dev-2", platform: PushPlatformIOS,
			env: PushEnvProduction, token: "eeff0011", owner: owner, tsMs: now.UnixMilli() + 1,
		})
		regDone <- err
	}()

	select {
	case <-entered:
	case <-time.After(2 * time.Second):
		t.Fatal("compaction did not reach writeAtomicHook")
	}

	// While compactStoreIOLocked is stalled mid-writeFileAtomic, Stats(), allowSource(),
	// allowNotifySource(), and notify() must all complete immediately without blocking!
	concurrentDone := make(chan error, 1)
	go func() {
		if st := p.Stats(); st.Registered != 2 {
			concurrentDone <- errors.New("unexpected registered count during compaction")
			return
		}
		if !p.allowSource("203.0.113.10") || !p.allowNotifySource("203.0.113.10") {
			concurrentDone <- errors.New("rate limiter refused fresh IP during compaction")
			return
		}
		res, err := p.notify(pushNotify{
			account: "acct_compact", eventID: "ev-during-compact", kind: PushKindNeedsYou,
			ttl: DefaultPushNeedsYouTTL, host: owner,
		})
		if err != nil {
			concurrentDone <- err
			return
		}
		if res.Accepted != 2 {
			concurrentDone <- errors.New("expected 2 accepted notifications during compaction")
			return
		}
		concurrentDone <- nil
	}()

	select {
	case err := <-concurrentDone:
		close(release)
		if err != nil {
			t.Fatalf("concurrent push operations failed while compaction paused: %v", err)
		}
	case <-time.After(2 * time.Second):
		close(release)
		<-regDone
		t.Fatal("concurrent notify/Stats/rate-limit stalled behind store compaction I/O")
	}

	if err := <-regDone; err != nil {
		t.Fatalf("register with compaction failed: %v", err)
	}
}
