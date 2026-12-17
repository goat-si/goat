package phoneoracle

import (
	"context"
	"errors"
	"net"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Node is a node as the reference phone dials it.
type Node struct {
	ID       string
	NoisePub []byte
	// Direct holds canonical direct candidates (DirectCandidate); Relays the relay URLs, in race order.
	Direct []string
	Relays []string
}

// ServicePayload is the session payload a phone dials a node's service with as a listed client. It asks the node to
// explain a refusal (contract v1.8).
func ServicePayload(service string) session.Payload {
	return session.Payload{V: 1, Stream: "service", Name: service, Refusal: 1}
}

// PairPayload is the join payload of a service-pair handshake with the invite whose secret a phone scanned
// (contract "Service invites").
func PairPayload(inviteSecret []byte, service string) session.Payload {
	return session.Payload{V: 1, Stream: "service-pair", Invite: session.ServiceInviteID(inviteSecret), Name: service}
}

// OpenSecure races node's direct candidates and relays for one confirmed session of kind, as the phone does
// (pathrace.OpenPathsFallback over session.InitiateHandshake), and returns it with the path that won ("direct" or the
// relay URL).
func OpenSecure(ctx context.Context, id *ident.Identity, node Node, kind byte, psk []byte, p session.Payload) (*session.Secure, string, error) {
	if id == nil {
		return nil, "", errors.New("mobile: identity is required")
	}
	if pathrace.ControlStream(p) {
		ctx = relay.WithControl(ctx)
	}
	start := func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, kind, node.ID, node.NoisePub, id, psk, p)
	}
	sec, used, _, err := pathrace.OpenPathsFallback(ctx, node.Direct, node.Relays, nil, node.ID, start)
	return sec, used, err
}

// Dial opens a session to service on node as a client the node lists.
func Dial(ctx context.Context, id *ident.Identity, node Node, service string) (*session.Secure, string, error) {
	return OpenSecure(ctx, id, node, session.KindSession, nil, ServicePayload(service))
}

// Pairing is a service-pair session with the 6-digit code and SAS both sides show.
type Pairing struct {
	Secure *session.Secure
	Path   string
	Code   string
	SAS    []byte
}

// Pair runs a service-pair handshake with node for service with the invite's 32-byte secret.
func Pair(ctx context.Context, id *ident.Identity, node Node, service string, inviteSecret []byte) (*Pairing, error) {
	if len(inviteSecret) != 32 {
		return nil, errors.New("mobile: an invite secret is 32 bytes")
	}
	psk, err := session.ServicePSK(inviteSecret, node.ID, node.NoisePub, service)
	if err != nil {
		return nil, err
	}
	sec, path, err := OpenSecure(ctx, id, node, session.KindJoin, psk, PairPayload(inviteSecret, service))
	if err != nil {
		return nil, err
	}
	sas := session.PairSAS(sec.HandshakeHash)
	return &Pairing{Secure: sec, Path: path, Code: session.PairCode(sas), SAS: sas}, nil
}

// StreamConn carries sec's Pen stream (DATA/FIN/CREDIT records, contract "Streams") as a byte stream: what the
// phone writes to the returned conn reaches the node's program, what the program sends is read from it. Closing the
// conn, or the node ending the stream, ends the session.
func StreamConn(ctx context.Context, sec *session.Secure) net.Conn {
	inner, outer := net.Pipe()
	go func() {
		_ = stream.Splice(ctx, sec, inner, inner, inner.Close)
		_ = inner.Close()
		_ = sec.Close(wire.CodeNormal)
	}()
	return outer
}
