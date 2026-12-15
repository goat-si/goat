package penbridge

// The direct-address cache shared with the phone's Rust Pen transport (pen/mobile direct_addrs_share.go). The native
// GoatPenDirectHints bridge calls these from Rust's blocking worker threads, never from the UI or JS thread; Go stays
// the only owner of the hints and of the file, and Rust holds none.

// RustDirectDialToken is the node's generation as a Rust dial starts; it never waits for the cache file. It is ""
// (the dial uses and reports no hints) until the app names the cache file: the memory-only cache the bridge starts with
// is replaced then, and nothing a Rust dial took from it could be checked against the file-backed one.
func RustDirectDialToken(nodeID string) string {
	direct.Lock()
	fileBacked, cache := direct.path != "", direct.cache
	direct.Unlock()
	if !fileBacked {
		return ""
	}
	return cache.DialToken(nodeID)
}

// RustDirectHints is the node's cached hints for a Rust dial as JSON {"direct":[bare ip:port],"relays":[...]}.
func RustDirectHints(token, nodeID, noisePub string) string {
	return directCache().SharedHints(token, nodeID, noisePub)
}

// RustObserveDirectDial reports how a Rust dial with phone key phone ended (winner "direct", "relay" or ""; raced
// newline-separated; refused for the node's own 4401 other than "unregistered") and returns a refresh reservation or "".
func RustObserveDirectDial(token, nodeID, noisePub, phone, winner, raced string, refused bool) string {
	return directCache().ObserveShared(token, nodeID, noisePub, phone, winner, raced, refused)
}

// RustCompleteDirectAsk ends a reservation, storing the node's authenticated answer (learned through phone) when it
// was answered and the reservation and token are still current.
func RustCompleteDirectAsk(reservation, token, nodeID, noisePub, phone string, answered bool, direct, relays string) {
	directCache().CompleteShared(reservation, token, nodeID, noisePub, phone, answered, direct, relays)
}

// ForgetDirectAddrsStoredBefore is the sign-out forget: it drops what the node told this phone up to atMs (Unix ms)
// and fences every dial begun before, so a forget that runs late leaves what a new pairing learned afterwards.
func ForgetDirectAddrsStoredBefore(nodeID string, atMs int64) {
	directCache().ForgetStoredBefore(nodeID, atMs)
}
