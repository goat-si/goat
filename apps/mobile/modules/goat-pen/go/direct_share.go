package penbridge

// The direct-address cache shared with the phone's Rust Pen transport (pen/mobile direct_addrs_share.go). The native
// GoatPenDirectHints bridge calls these from Rust's blocking worker threads, never from the UI or JS thread; Go stays
// the only owner of the hints and of the file, and Rust holds none.

// RustDirectDialToken is the node's generation as a Rust dial starts; it never waits for the cache file.
func RustDirectDialToken(nodeID string) string { return directCache().DialToken(nodeID) }

// RustDirectHints is the node's cached hints for a Rust dial as JSON {"direct":[bare ip:port],"relays":[...]}.
func RustDirectHints(token, nodeID, noisePub string) string {
	return directCache().SharedHints(token, nodeID, noisePub)
}

// RustObserveDirectDial reports how a Rust dial ended (winner "direct", "relay" or ""; raced newline-separated;
// refused for the node's own 4401 other than "unregistered") and returns a refresh reservation or "".
func RustObserveDirectDial(token, nodeID, noisePub, winner, raced string, refused bool) string {
	return directCache().ObserveShared(token, nodeID, noisePub, winner, raced, refused)
}

// RustCompleteDirectAsk ends a reservation, storing the node's authenticated answer when it was answered and the
// reservation and token are still current.
func RustCompleteDirectAsk(reservation, token, nodeID, noisePub string, answered bool, direct, relays string) {
	directCache().CompleteShared(reservation, token, nodeID, noisePub, answered, direct, relays)
}
