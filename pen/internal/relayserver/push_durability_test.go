package relayserver

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"
)

// These tests inject flush and write failures into the push store's journal and dedupe file, then start a second
// service from a copy of the files exactly as they are on disk (Close would compact them first). They run on every
// OS; on Windows they also prove the store never truncates an append-only handle and never replaces a file it still
// holds open (#5557).

var errInjected = errors.New("injected I/O failure")

const durableAccount = "acct_durable"

var durableOwner = string(make([]byte, 32))

func newDurableStore(t *testing.T, path string, compactEvery int) *PushService {
	t.Helper()
	now := time.Now().UTC()
	p, err := NewPushService(PushConfig{
		StorePath:    path,
		CompactEvery: compactEvery,
		Now:          func() time.Time { return now },
		Providers:    map[string]PushProvider{PushPlatformIOS: testInternalPushProvider{}},
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p.Close() })
	return p
}

// restartFromDisk starts a second service on a copy of the store's files as they are on disk now.
func restartFromDisk(t *testing.T, path string) *PushService {
	t.Helper()
	dst := filepath.Join(t.TempDir(), filepath.Base(path))
	for _, suffix := range []string{"", ".journal", ".seen"} {
		b, err := os.ReadFile(path + suffix)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(dst+suffix, b, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	return newDurableStore(t, dst, 1000)
}

func durableRegister(p *PushService, device string) error {
	_, err := p.register(pushRegistration{
		account: durableAccount, device: device, platform: PushPlatformIOS, env: PushEnvProduction,
		token: "tok-" + device, owner: durableOwner, tsMs: p.now().UnixMilli(),
	})
	return err
}

func durableNotify(p *PushService, event string) (PushNotifyResult, error) {
	return p.notify(pushNotify{
		account: durableAccount, eventID: event, kind: PushKindNeedsYou, ttl: DefaultPushNeedsYouTTL, host: durableOwner,
	})
}

func hasDevice(p *PushService, device string) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.devices[pushKey{durableAccount, device}] != nil
}

func fileSize(t *testing.T, path string) int64 {
	t.Helper()
	fi, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	return fi.Size()
}

func journalState(p *PushService) (size int64, broken bool) {
	p.journalMu.Lock()
	defer p.journalMu.Unlock()
	return p.journalSize, p.journalBroken
}

func seenState(p *PushService) (size int64, broken bool) {
	p.seenIOMu.Lock()
	defer p.seenIOMu.Unlock()
	return p.seenSize, p.seenBroken
}

// withHooks sets the store's test hooks while it holds both file locks, the locks under which the store reads them.
func withHooks(p *PushService, set func()) {
	p.journalMu.Lock()
	p.seenIOMu.Lock()
	set()
	p.seenIOMu.Unlock()
	p.journalMu.Unlock()
}

// failSyncs makes the next n flushes of the file at path fail.
func failSyncs(p *PushService, path string, n int32) {
	var left atomic.Int32
	left.Store(n)
	withHooks(p, func() {
		p.syncHook = func(f *os.File) error {
			if f.Name() == path && left.Add(-1) >= 0 {
				return errInjected
			}
			return f.Sync()
		}
	})
}

// wantNotify checks a notify's answer: accepted or duplicate for the one registered device.
func wantNotify(t *testing.T, p *PushService, event string, accepted, duplicate int) {
	t.Helper()
	res, err := durableNotify(p, event)
	if err != nil || res.Accepted != accepted || res.Duplicate != duplicate {
		t.Fatalf("notify %s: %+v, %v; want accepted %d duplicate %d", event, res, err, accepted, duplicate)
	}
}

// A journal append whose flush fails is refused and cut back to the last good record; the store keeps working and
// the next change lands right after that record.
func TestPushJournalFlushFailureRollsBackToTheLastGoodRecord(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	good := fileSize(t, p.journalPath())
	failSyncs(p, p.journalPath(), 1)
	if err := durableRegister(p, "dev-2"); !errors.Is(err, errPushStore) {
		t.Fatalf("register whose flush failed: %v, want errPushStore", err)
	}
	if size, broken := journalState(p); size != good || broken || fileSize(t, p.journalPath()) != good {
		t.Fatalf("after the rollback: journalSize %d broken %v file %d; want %d, not broken", size, broken, fileSize(t, p.journalPath()), good)
	}
	if err := durableRegister(p, "dev-3"); err != nil {
		t.Fatalf("register after the rollback: %v", err)
	}
	if size, _ := journalState(p); size <= good || size != fileSize(t, p.journalPath()) {
		t.Fatalf("after the next append: journalSize %d file %d; want them equal and past %d", size, fileSize(t, p.journalPath()), good)
	}
	q := restartFromDisk(t, path)
	if !hasDevice(q, "dev-1") || hasDevice(q, "dev-2") || !hasDevice(q, "dev-3") {
		t.Fatalf("after a restart: dev-1 %v dev-2 %v dev-3 %v; want dev-1 and dev-3 only", hasDevice(q, "dev-1"), hasDevice(q, "dev-2"), hasDevice(q, "dev-3"))
	}
}

// When the rollback's flush fails too, the store refuses every later change until a restart, and the restart replays
// every acknowledged change. Whether the refused record is still on disk is not known after a failed rollback flush,
// so the test does not ask.
func TestPushJournalRollbackFailureRefusesChangesUntilRestart(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	failSyncs(p, p.journalPath(), 2)
	if err := durableRegister(p, "dev-2"); !errors.Is(err, errPushStore) {
		t.Fatalf("register whose flush failed: %v, want errPushStore", err)
	}
	if _, broken := journalState(p); !broken {
		t.Fatal("a journal whose rollback flush failed is not marked broken")
	}
	if err := durableRegister(p, "dev-3"); !errors.Is(err, errPushStore) {
		t.Fatalf("register on a broken journal: %v, want errPushStore", err)
	}
	q := restartFromDisk(t, path)
	if !hasDevice(q, "dev-1") || hasDevice(q, "dev-3") {
		t.Fatalf("after a restart: dev-1 %v dev-3 %v; want dev-1 only", hasDevice(q, "dev-1"), hasDevice(q, "dev-3"))
	}
}

// Compaction writes the snapshot, then empties the journal. When flushing the emptied journal fails, the store must
// not append at the old length (a zero-filled gap the next start refuses as corruption): it refuses changes until a
// restart, which starts from the snapshot.
func TestPushCompactionFlushFailureRefusesChangesUntilRestart(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1)
	var armed atomic.Bool
	withHooks(p, func() {
		p.writeAtomicHook = func(target string, b []byte) error {
			err := writeFileAtomic(target, b)
			if err == nil && target == path {
				armed.Store(true)
			}
			return err
		}
		p.syncHook = func(f *os.File) error {
			if f.Name() == path+".journal" && armed.CompareAndSwap(true, false) {
				return errInjected
			}
			return f.Sync()
		}
	})
	// The change itself is durable and applied before the compaction it triggers fails.
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	if size, broken := journalState(p); size != 0 || !broken || fileSize(t, p.journalPath()) != 0 {
		t.Fatalf("after the failed flush: journalSize %d broken %v file %d; want 0, broken, 0", size, broken, fileSize(t, p.journalPath()))
	}
	if err := durableRegister(p, "dev-2"); !errors.Is(err, errPushStore) {
		t.Fatalf("register after the failed compaction flush: %v, want errPushStore", err)
	}
	q := restartFromDisk(t, path)
	if !hasDevice(q, "dev-1") || hasDevice(q, "dev-2") {
		t.Fatalf("after a restart: dev-1 %v dev-2 %v; want dev-1 only", hasDevice(q, "dev-1"), hasDevice(q, "dev-2"))
	}
}

// A dedupe write whose flush fails refuses the notify and cuts the file back to the last good record; the next notify
// is remembered, and after a restart exactly the acknowledged events are duplicates.
func TestPushSeenFlushFailureRollsBackToTheLastGoodRecord(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	wantNotify(t, p, "ev-1", 1, 0)
	good := fileSize(t, p.seenPath())
	failSyncs(p, p.seenPath(), 1)
	if _, err := durableNotify(p, "ev-2"); !errors.Is(err, errPushStore) {
		t.Fatalf("notify whose flush failed: %v, want errPushStore", err)
	}
	if size, broken := seenState(p); size != good || broken || fileSize(t, p.seenPath()) != good {
		t.Fatalf("after the rollback: seenSize %d broken %v file %d; want %d, not broken", size, broken, fileSize(t, p.seenPath()), good)
	}
	wantNotify(t, p, "ev-3", 1, 0)
	if fileSize(t, p.seenPath()) != good+pushSeenRecord {
		t.Fatalf("after the next notify the file holds %d bytes, want %d", fileSize(t, p.seenPath()), good+pushSeenRecord)
	}
	q := restartFromDisk(t, path)
	wantNotify(t, q, "ev-1", 0, 1)
	wantNotify(t, q, "ev-3", 0, 1)
	wantNotify(t, q, "ev-2", 1, 0)
}

// Compacting the dedupe file replaces it while the store holds it open (on Windows that needs the handle closed
// first). The rewritten file is reopened, the counters match it, and the next record lands after it.
func TestPushSeenCompactionReplacesTheOpenDedupeFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	wantNotify(t, p, "ev-1", 1, 0)
	wantNotify(t, p, "ev-2", 1, 0)
	p.seenIOMu.Lock()
	err := p.compactSeenIOLocked()
	open, size, records := p.seenFile != nil, p.seenSize, p.seenRecords
	p.seenIOMu.Unlock()
	if err != nil || !open || records != 2 || size != 2*pushSeenRecord || fileSize(t, p.seenPath()) != size {
		t.Fatalf("compaction with the file open: %v, open %v, %d records, seenSize %d, file %d; want 2 records, 48 bytes",
			err, open, records, size, fileSize(t, p.seenPath()))
	}
	wantNotify(t, p, "ev-3", 1, 0)
	if fileSize(t, p.seenPath()) != 3*pushSeenRecord {
		t.Fatalf("after the next notify the file holds %d bytes, want %d", fileSize(t, p.seenPath()), 3*pushSeenRecord)
	}
	q := restartFromDisk(t, path)
	for _, ev := range []string{"ev-1", "ev-2", "ev-3"} {
		wantNotify(t, q, ev, 0, 1)
	}
}

// A dedupe compaction whose write fails before the replace leaves the old file intact; the next notify reopens it, and
// a restart still remembers every acknowledged event.
func TestPushSeenCompactionWriteFailureKeepsTheOldFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	p := newDurableStore(t, path, 1000)
	if err := durableRegister(p, "dev-1"); err != nil {
		t.Fatal(err)
	}
	wantNotify(t, p, "ev-1", 1, 0)
	before, err := os.ReadFile(p.seenPath())
	if err != nil {
		t.Fatal(err)
	}
	withHooks(p, func() {
		p.writeAtomicHook = func(target string, b []byte) error {
			if target == p.seenPath() {
				return errInjected
			}
			return writeFileAtomic(target, b)
		}
	})
	p.seenIOMu.Lock()
	err = p.compactSeenIOLocked()
	p.seenIOMu.Unlock()
	if !errors.Is(err, errInjected) {
		t.Fatalf("compaction whose write failed: %v, want the injected failure", err)
	}
	if after, err := os.ReadFile(p.seenPath()); err != nil || !bytes.Equal(after, before) {
		t.Fatalf("the dedupe file changed after a failed compaction (%v)", err)
	}
	wantNotify(t, p, "ev-2", 1, 0)
	q := restartFromDisk(t, path)
	wantNotify(t, q, "ev-1", 0, 1)
	wantNotify(t, q, "ev-2", 0, 1)
}
