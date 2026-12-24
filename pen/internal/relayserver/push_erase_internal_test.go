package relayserver

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// Erasing a deleted account's push registrations: failed writes, crashes and registers in flight.

func durableStoreText(t *testing.T, path string) string {
	t.Helper()
	var all strings.Builder
	for _, suffix := range []string{"", ".journal"} {
		b, err := os.ReadFile(path + suffix)
		if err != nil {
			t.Fatal(err)
		}
		all.Write(b)
	}
	return all.String()
}

// failSnapshots makes every snapshot write fail while the returned flag is set.
func failSnapshots(p *PushService, path string) *atomic.Bool {
	failing := &atomic.Bool{}
	failing.Store(true)
	withHooks(p, func() {
		p.writeAtomicHook = func(at string, b []byte) error {
			if at == path && failing.Load() {
				return errInjected
			}
			return writeFileAtomic(at, b)
		}
	})
	return failing
}

// An unregistered device's token stays in the store's files until they are rewritten, so the erase rewrites them even
// though memory holds nothing for the account.
func TestPushEraseRemovesTokensOfEarlierUnregisters(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	if err := p.unregister(durableAccount, "dev-1", durableOwner, p.now().UnixMilli()+1); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(durableStoreText(t, path), "tok-dev-1") {
		t.Fatal("the test needs the unregistered token on disk")
	}
	if err := p.eraseAccount(durableAccount); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(durableStoreText(t, path), "tok-dev-1") {
		t.Fatal("the unregistered token is still on disk")
	}
}

// While the files cannot be rewritten every erase reports it, memory is already empty, and the background sweep removes
// the token once writes work again.
func TestPushEraseRetriesUntilTheStoreIsRewritten(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p, err := NewPushService(PushConfig{StorePath: path, SaveEvery: time.Millisecond,
		Providers: map[string]PushProvider{PushPlatformIOS: testInternalPushProvider{}}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p.Close() })
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	failing := failSnapshots(p, path)
	for i := 0; i < 2; i++ { // the repeated event must not claim success
		if err := p.eraseAccount(durableAccount); !errors.Is(err, ErrPushErase) {
			t.Fatalf("erase %d with a failing store: %v, want ErrPushErase", i, err)
		}
	}
	if hasDevice(p, "dev-1") {
		t.Fatal("the registration is still in memory")
	}
	if q := restartFromDisk(t, path); hasDevice(q, "dev-1") {
		t.Fatal("a restart before the retry brought the registration back")
	}
	failing.Store(false)
	deadline := time.Now().Add(10 * time.Second)
	for p.eraseUnsaved.Load() {
		if time.Now().After(deadline) {
			t.Fatal("the background sweep did not retry the erase")
		}
		<-time.After(time.Millisecond)
	}
	if strings.Contains(durableStoreText(t, path), "tok-dev-1") {
		t.Fatal("the token is still on disk after the retry")
	}
}

// A journal that refuses appends does not stop the erase: the rewrite alone removes the registration.
func TestPushEraseWorksWithABrokenJournal(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	failSyncs(p, p.journalPath(), 2)
	if err := durableRegister(p, "dev-2"); !errors.Is(err, errPushStore) {
		t.Fatalf("register: %v, want errPushStore", err)
	}
	if err := p.eraseAccount(durableAccount); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(durableStoreText(t, path), "tok-dev-") {
		t.Fatal("a token is still on disk")
	}
}

// A crash after the snapshot is replaced and before the journal is emptied replays the whole journal: the erase's own
// entries keep the registration gone.
func TestPushEraseSurvivesACrashBeforeTheJournalIsEmptied(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	for _, d := range []string{"dev-1", "dev-2"} {
		if err := durableRegister(p, d); err != nil {
			t.Fatal(err)
		}
	}
	var journal []byte
	withHooks(p, func() {
		p.writeAtomicHook = func(at string, b []byte) error {
			if at == path {
				var err error
				if journal, err = os.ReadFile(p.journalPath()); err != nil {
					return err
				}
			}
			return writeFileAtomic(at, b)
		}
	})
	if err := p.eraseAccount(durableAccount); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(p.journalPath(), journal, 0o600); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(journal), "tok-dev-1") {
		t.Fatal("the test needs the registers in the replayed journal")
	}
	if q := restartFromDisk(t, path); hasDevice(q, "dev-1") || hasDevice(q, "dev-2") {
		t.Fatal("the replayed journal brought a registration back")
	}
}

func TestPushEraseDropsPendingCoalescedAlert(t *testing.T) {
	p := newDurableStore(t, filepath.Join(t.TempDir(), "push.json"), 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	p.mu.Lock()
	d := p.devices[pushKey{durableAccount, "dev-1"}]
	p.mu.Unlock()
	for _, event := range []string{"ev-1", "ev-2"} {
		if _, err := p.notify(pushNotify{account: durableAccount, eventID: event, kind: PushKindBotReply,
			ttl: DefaultPushBotReplyTTL, host: durableOwner}); err != nil {
			t.Fatal(err)
		}
	}
	p.mu.Lock()
	waiting := d.pending != nil && d.timer != nil
	p.mu.Unlock()
	if !waiting {
		t.Fatal("the test needs an alert waiting for its coalescing window")
	}
	if err := p.eraseAccount(durableAccount); err != nil {
		t.Fatal(err)
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if d.pending != nil || d.timer != nil {
		t.Fatal("the erased registration still has a waiting alert")
	}
}

// A register whose entitlement was checked before the erase is refused, for a new device and for one it would refresh.
func TestPushRegisterCheckedBeforeAnEraseIsRefused(t *testing.T) {
	p := newDurableStore(t, filepath.Join(t.TempDir(), "push.json"), 1000)
	checked := p.erasures.Load()
	if err := p.eraseAccount(durableAccount); err != nil { // nothing registered yet
		t.Fatal(err)
	}
	r := pushRegistration{account: durableAccount, device: "dev-1", platform: PushPlatformIOS, env: PushEnvProduction,
		token: "tok-dev-1", owner: durableOwner, tsMs: p.now().UnixMilli(), erasures: checked}
	if _, err := p.register(r); !errors.Is(err, errPushErased) {
		t.Fatalf("register checked before the erase: %v, want errPushErased", err)
	}
	r.erasures = p.erasures.Load()
	if _, err := p.register(r); err != nil {
		t.Fatalf("register checked after the erase: %v", err)
	}
}

// Registers racing the erase the way the handler runs them: check the revocation, register, and check again when told to.
func TestPushRegistersRacingAnEraseLeaveNothing(t *testing.T) {
	for round := 0; round < 50; round++ {
		p, err := NewPushService(PushConfig{})
		if err != nil {
			t.Fatal(err)
		}
		var revoked atomic.Bool
		var wg sync.WaitGroup
		start := make(chan struct{})
		for i := 0; i < 8; i++ {
			device := "dev-" + string(rune('a'+i))
			wg.Add(1)
			go func() {
				defer wg.Done()
				<-start
				for {
					erasures := p.erasures.Load()
					if revoked.Load() {
						return
					}
					_, err := p.register(pushRegistration{account: durableAccount, device: device, platform: PushPlatformIOS,
						env: PushEnvProduction, token: "tok", owner: durableOwner, tsMs: 1, erasures: erasures})
					if !errors.Is(err, errPushErased) {
						return
					}
				}
			}()
		}
		close(start)
		revoked.Store(true)
		if err := p.eraseAccount(durableAccount); err != nil {
			t.Fatal(err)
		}
		wg.Wait()
		if n := p.Stats().Registered; n != 0 {
			t.Fatalf("round %d: %d registrations survived the erase", round, n)
		}
		p.Close()
	}
}

// A snapshot a crash left half-way holds tokens; start-up removes it and leaves other files alone.
func TestPushStartupRemovesLeftoverSnapshots(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "push.json")
	stale, other := filepath.Join(dir, ".push.json.tmp-123"), filepath.Join(dir, ".other.json.tmp-123")
	for _, f := range []string{stale, other} {
		if err := os.WriteFile(f, []byte("tok"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	newDurableStore(t, path, 1000)
	if _, err := os.Stat(stale); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("leftover snapshot: %v, want it removed", err)
	}
	if _, err := os.Stat(other); err != nil {
		t.Fatalf("another store's file: %v", err)
	}
}
