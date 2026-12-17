// Command interopharness runs the reference Go Pen responder (pen/internal/phoneoracle Responder) on loopback for
// cross-language Rust-initiator <-> Go-responder interoperability tests
// (crates/goat2-mobile-transport/tests/pen_rust_to_go_interop.rs, crates/goat2-client-ffi/tests/pen_transport_ffi.rs).
// It prints "READY <addr> <nodeId> <noisePub> <signPub>" and serves until stdin closes.
package main

import (
	"encoding/base64"
	"flag"
	"fmt"
	"io"
	"os"

	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func main() {
	channelFlag := flag.String("channel", "release", "pen channel (release or dev)")
	pqFlag := flag.String("pq", "prefer", "PQ mode (prefer, require, off)")
	flag.Parse()

	if *channelFlag == "dev" {
		state.Channel = "dev"
	} else {
		state.Channel = ""
	}
	if err := session.ConfigurePQ(*pqFlag); err != nil {
		fmt.Fprintf(os.Stderr, "configure pq: %v\n", err)
		os.Exit(2)
	}

	id, err := phoneoracle.NewIdentity()
	if err != nil {
		fmt.Fprintf(os.Stderr, "generate identity: %v\n", err)
		os.Exit(2)
	}
	r := phoneoracle.NewResponder(id)
	r.ServeError = func(err error) { fmt.Fprintf(os.Stderr, "serve: %v\n", err) }
	addr, err := r.Start()
	if err != nil {
		fmt.Fprintf(os.Stderr, "listen: %v\n", err)
		os.Exit(2)
	}
	defer r.Close()

	noisePub := base64.RawURLEncoding.EncodeToString(id.NoisePub)
	signPub := base64.RawURLEncoding.EncodeToString(id.SignPub)
	fmt.Printf("READY %s %s %s %s\n", addr, id.NodeID(), noisePub, signPub)
	_ = os.Stdout.Sync()

	// Stay alive until stdin closes (parent exit cleanly stops us).
	_, _ = io.Copy(io.Discard, os.Stdin)
}
