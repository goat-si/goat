package mobile

import (
	"context"
	"crypto/rand"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// refusingNode answers on a test relay as a node that refuses every session with refusal, and reports each message 1
// payload it read.
func refusingNode(t *testing.T, ctx context.Context, rs *relaytest.Server, refusal error) (*Node, chan session.Payload) {
	t.Helper()
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	up := relay.NewUplink(rs.URL, id)
	go up.Run(ctx)
	if err := rs.WaitOnline(ctx, id.NodeID()); err != nil {
		t.Fatal(err)
	}
	seen := make(chan session.Payload, 8)
	go func() {
		for {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			go session.Respond(ctx, conn, id, id.NodeID(), func(_ byte, _ []byte, p session.Payload) ([]byte, error) {
				seen <- p
				return nil, refusal
			})
		}
	}()
	n, err := NewNode(id.NodeID(), ident.B64.EncodeToString(id.NoisePub), rs.URL+"\n")
	if err != nil {
		t.Fatal(err)
	}
	return n, seen
}

// GOAT 1 #3472/#3473 (P1-01.5): Dial asks the node to explain a refusal (contract v1.8). The node's "unlisted" answer is
// ErrNotListed, definite (the machine's GOAT no longer lists this phone), and still ErrNotAdmitted with close code
// 4401 and the old text first, so every caller that knows only the 4401 reads it as before. A plain 4401 (GOAT not
// registered, or a node older than v1.8) stays ErrNotAdmitted alone.
func TestDialTellsTheNodesUnlistedAnswerFromAPlain4401(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}

	unlisted, seen := refusingNode(t, ctx, rs, &session.Refusal{Reason: session.RefusedUnlisted})
	_, err = Dial(phone, unlisted, "goat2", 10000)
	if p := <-seen; p.Refusal != 1 {
		t.Fatalf("Dial's message 1 payload %+v does not ask for an explained refusal", p)
	}
	if !errors.Is(err, ErrNotListed) || !errors.Is(err, ErrNotAdmitted) || RelayCloseCode(err) != CloseCodeNotAdmitted {
		t.Fatalf("unlisted: %v (code %d), want ErrNotListed and ErrNotAdmitted with 4401", err, RelayCloseCode(err))
	}
	if !strings.HasPrefix(err.Error(), "the node refused this phone (4401)") {
		t.Fatalf("unlisted text %q, want the 4401 text first", err)
	}

	plain, _ := refusingNode(t, ctx, rs, &relay.CloseError{Code: wire.CodeNotAdmitted})
	_, err = Dial(phone, plain, "goat2", 10000)
	if errors.Is(err, ErrNotListed) || errors.Is(err, ErrNotRegistered) || !errors.Is(err, ErrNotAdmitted) || RelayCloseCode(err) != CloseCodeNotAdmitted {
		t.Fatalf("plain 4401: %v, want ErrNotAdmitted alone", err)
	}
}

// Backlog P2 "Pen: answer no GOAT registration with a code other than 4401": the node's "unregistered" answer (contract
// v1.15: GOAT there quit, crashed, is updating or restarting) is ErrNotRegistered, passing, never ErrNotListed, and still
// ErrNotAdmitted with 4401 and the old text first, so a caller that knows only the 4401 reads it as before.
func TestDialTellsTheNodesUnregisteredAnswerFromUnlisted(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, _ := refusingNode(t, ctx, rs, &session.Refusal{Reason: session.RefusedUnregistered})
	_, err = Dial(phone, node, "goat2", 10000)
	if !errors.Is(err, ErrNotRegistered) || errors.Is(err, ErrNotListed) || !errors.Is(err, ErrNotAdmitted) || RelayCloseCode(err) != CloseCodeNotAdmitted {
		t.Fatalf("unregistered: %v (code %d), want ErrNotRegistered and ErrNotAdmitted with 4401, not ErrNotListed", err, RelayCloseCode(err))
	}
	if !strings.HasPrefix(err.Error(), "the node refused this phone (4401)") {
		t.Fatalf("unregistered text %q, want the 4401 text first", err)
	}
}
