// Package host holds the conformance vectors of the Rust Pen host port (the goat2-pen-* crates) and the Go tests that
// write them. Go is the oracle: each test builds its cases with Go's own packages and, with -update-host-vectors,
// writes them as JSON beside this file; without the flag it checks that the files on disk are what Go produces now.
//
//	cd pen && go test ./conformance-vectors/host -update-host-vectors
//
// The flag is declared once, in flags_test.go: a second flag.Bool with the same name in this package panics at test
// start. The parent package's -update-conformance flag belongs to pen/conformance-vectors and is a separate binary.
//
// Files per Phase 1 lane (docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md, "Lanes P1-A to P1-E"):
// proto_test.go, proto-*.json and cmd/initiator (P1-A); state_test.go, mesh_test.go, testdata/ and mesh-*.json
// (P1-B); net_test.go and net-*.json (P1-D); discovery_test.go and discovery-*.json (P1-E). Every package-level name a
// lane adds starts with its area (proto, state, mesh, net, discovery), so helpers of two lanes never collide.
//
// Test-only: nothing outside this directory imports it, and Go production code under pen/ stays unchanged (D4).
package host
