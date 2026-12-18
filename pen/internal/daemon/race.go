package daemon

import (
	"context"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

// The race lives in internal/pathrace (shared with internal/phoneoracle); these keep the daemon's names.

// OpenSession reaches nodeID for a kind 0x01 session by racing the handshake on every relay (pathrace.Open).
func OpenSession(ctx context.Context, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, error) {
	return pathrace.Open(ctx, relays, nodeID, start)
}

func openSessionVia(ctx context.Context, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, error) {
	return pathrace.OpenVia(ctx, relays, nodeID, start)
}

func openPathsVia(ctx context.Context, direct, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, error) {
	return pathrace.OpenPaths(ctx, direct, relays, nodeID, start)
}

// DirectHeadStart is the relays' wait for the direct candidates.
func DirectHeadStart() time.Duration { return pathrace.DirectHeadStart() }

func setDirectHeadStart(d time.Duration) func() { return pathrace.SetDirectHeadStart(d) }

type directPathError = pathrace.DirectPathError

var errDirectFailed = pathrace.ErrDirectFailed

func nodeRefused(err error) bool { return pathrace.NodeRefused(err) }

// openMember opens a kind 0x01 session with payload to the member nodeID whose Noise key is noise.
func openMember(ctx context.Context, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, error) {
	sec, _, err := openMemberVia(ctx, relays, id, nodeID, noise, payload)
	return sec, err
}

// openMemberVia is openMember that also names the relay the session runs on.
func openMemberVia(ctx context.Context, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, string, error) {
	if ControlStream(payload) {
		ctx = relay.WithControl(ctx)
	}
	return openSessionVia(ctx, relays, nodeID, func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, nodeID, noise, id, nil, payload)
	})
}

// ControlServices and ControlStream are pathrace's (the phone client declares control the same way).
var ControlServices = pathrace.ControlServices

// ControlStream reports whether a session with payload is control (pathrace.ControlStream).
func ControlStream(p session.Payload) bool { return pathrace.ControlStream(p) }

// openMemberPathsVia is openMemberVia with direct candidates raced ahead of the relays (openPathsVia).
func openMemberPathsVia(ctx context.Context, direct, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, string, error) {
	sec, used, _, err := openMemberPathsWinner(ctx, direct, relays, id, nodeID, noise, payload)
	return sec, used, err
}

// openMemberPathsWinner is openMemberPathsVia that also returns the URL that won (pathrace.OpenPathsWinner).
func openMemberPathsWinner(ctx context.Context, direct, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, string, string, error) {
	return openMemberPathsFallback(ctx, direct, relays, nil, id, nodeID, noise, payload)
}

// openMemberPathsFallback is openMemberPathsWinner with fallback relays that join once every relay failed without the
// member's answer (pathrace.OpenPathsFallback; relay recovery, relayrecovery.go).
func openMemberPathsFallback(ctx context.Context, direct, relays, fallback []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, string, string, error) {
	if ControlStream(payload) {
		ctx = relay.WithControl(ctx)
	}
	return pathrace.OpenPathsFallback(ctx, direct, relays, fallback, nodeID, func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, nodeID, noise, id, nil, payload)
	})
}
