package pathrace

import (
	"context"
	"crypto/rand"
	"errors"
	"net"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

// startRefusingDirectResponder serves node on a direct listener and refuses every handshake with refusal.
func startRefusingDirectResponder(t *testing.T, ctx context.Context, node *ident.Identity, refusal error) string {
	t.Helper()
	accept := make(chan relay.Conn, 16)
	ds := &relay.DirectServer{NodeID: node.NodeID(), Accept: accept, Ctx: ctx}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() {
		srv.Close()
		ln.Close()
	})
	go func() {
		for {
			select {
			case <-ctx.Done():
				return
			case conn := <-accept:
				go session.Respond(ctx, conn, node, node.NodeID(), func(byte, []byte, session.Payload) ([]byte, error) {
					return nil, refusal
				})
			}
		}
	}()
	return "ws://" + ln.Addr().String()
}

// A plain close on a direct path is unauthenticated, so it is never the race's answer. The node's explained refusal
// (contract v1.8) is message 2 itself, which only the node's key can write: it ends the race on any path, so a phone
// that reaches its machine only directly still learns that it is no longer listed.
func TestAnExplainedRefusalOnADirectPathEndsTheRace(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	node, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	client, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	directURL := startRefusingDirectResponder(t, ctx, node, &session.Refusal{Reason: session.RefusedUnlisted})
	_, _, err = OpenPaths(ctx, []string{directURL}, nil, node.NodeID(), func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
			session.Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1})
	})
	var refused *session.RefusedError
	if !errors.As(err, &refused) || refused.Reason != session.RefusedUnlisted {
		t.Fatalf("race = %v, want the node's explained refusal", err)
	}
	// A plain refusal on the same direct path stays that candidate's failure alone.
	plainURL := startRefusingDirectResponder(t, ctx, node, errors.New("not registered"))
	_, _, err = OpenPaths(ctx, []string{plainURL}, nil, node.NodeID(), func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
			session.Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1})
	})
	if !errors.Is(err, ErrDirectFailed) {
		t.Fatalf("race = %v, want %v", err, ErrDirectFailed)
	}
}
