package penbridge

import "github.com/goat-si/goat/apps/pen/mobile"

// DirectAddrStore is the gomobile view of mobile.SharedDirectAddrs plus
// cleanup. Keep its signatures flat for the Swift and Kotlin adapters.
type DirectAddrStore interface {
	DialToken(nodeID string) string
	SharedHints(token, nodeID, noisePub string) string
	ObserveShared(token, nodeID, noisePub, phone, winner, raced string, refused bool) string
	CompleteShared(reservation, token, nodeID, noisePub, phone string, answered bool, direct, relays string)
	Forget(nodeID string)
	ForgetStoredBefore(nodeID string, atMs int64)
	Clear()
}

// DirectAddrOwner resolves the process launch decision on first use.
type DirectAddrOwner interface {
	RustStore() DirectAddrStore
	CacheFilePath() string
}

// SetDirectAddrOwner installs the native adapter without resolving ownership
// or opening a file. Recreating a module cannot switch a running writer.
func SetDirectAddrOwner(o DirectAddrOwner) {
	direct.Lock()
	defer direct.Unlock()
	if !direct.resolved && o != nil {
		direct.owner = o
	}
}

func resolveLocked() {
	if direct.owner == nil || direct.resolved {
		return
	}
	direct.delegate = direct.owner.RustStore()
	if direct.delegate == nil {
		loadDirectAddrCacheLocked(direct.owner.CacheFilePath())
	}
	direct.resolved = true
}

// Resolve once for the whole dial, including its report. A delegate that
// happens to be a Go cache must still use the shared protocol.
func dialStores() (DirectAddrStore, *mobile.DirectAddrCache) {
	direct.Lock()
	defer direct.Unlock()
	resolveLocked()
	if direct.delegate != nil {
		return direct.delegate, nil
	}
	return direct.cache, direct.cache
}

func hintStore() DirectAddrStore { store, _ := dialStores(); return store }

// ForgetDirectAddrsStoredBefore drops answers from dials begun before
// sign-out, leaving a newer pairing's answers intact.
func ForgetDirectAddrsStoredBefore(nodeID string, atMs int64) {
	hintStore().ForgetStoredBefore(nodeID, atMs)
}
