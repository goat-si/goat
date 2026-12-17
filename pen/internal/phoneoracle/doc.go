// Package phoneoracle is the Go reference phone for Pen 2's cross-language tests. It holds the phone side of the
// wire formats and exchanges the Rust phone transport must match: the phone identity derived from a Noise key
// (identity.go), the direct-hint handoff rules (direct.go), the account phone admission exchange (admit.go), and the
// offline trust v3 and sleep ingress envelopes (offline.go, sleep.go; offline_host.go is the host's side of the offline
// envelope, for tests). It also holds a reference dialer that opens and pairs sessions with the shared pen/internal
// primitives (dial.go), and the reference responder the Rust interop tests talk to (responder.go;
// pen/internal/interoptest is its command).
//
// The gomobile bindings in pen/mobile delegate these pieces here, so one Go copy exists while both live. This
// package never imports pen/mobile (pen/mobile imports it, so the reverse is an import cycle), and the
// conformance vectors, the daemon's phone tests and the interop responder depend on it instead of the bindings, so
// all of them keep compiling and running once pen/mobile and apps/mobile/modules/goat-pen/go are deleted. Error
// texts keep the "mobile:" prefix the bindings have always returned to the app.
package phoneoracle

import "runtime"

// zero clears b in memory and keeps the store from being optimized away.
func zero(b []byte) {
	if len(b) == 0 {
		return
	}
	clear(b)
	runtime.KeepAlive(b)
}
