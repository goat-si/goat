package daemon

import (
	"bytes"
	"context"
	"crypto/rand"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// queryRecorder is a relay stand-in that records the query of each client dial and refuses the upgrade.
type queryRecorder struct {
	mu      sync.Mutex
	queries []string
}

func (q *queryRecorder) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if strings.HasPrefix(r.URL.Path, "/v1/client/") {
		q.mu.Lock()
		q.queries = append(q.queries, r.URL.RawQuery)
		q.mu.Unlock()
	}
	http.Error(w, "no", http.StatusNotFound)
}

func (q *queryRecorder) take() []string {
	q.mu.Lock()
	defer q.mu.Unlock()
	out := q.queries
	q.queries = nil
	return out
}

// Contract "Relay metering": the node declares control for mesh sync, joins, account sessions and the
// GOAT 2 control services, and nothing for tcp or any other service, which a metering relay meters.
func TestTheNodeDeclaresControlOnlyForControlStreams(t *testing.T) {
	rec := &queryRecorder{}
	srv := httptest.NewServer(rec)
	t.Cleanup(srv.Close)
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	peer, _ := ident.Generate(rand.Reader)
	control := wire.ChannelParam + "=" + wire.ChannelControl
	cases := []struct {
		payload session.Payload
		want    string
	}{
		{session.Payload{V: 1, Stream: "mesh"}, control},
		{session.Payload{V: 1, Stream: "service", Name: "goat2"}, control},
		{session.Payload{V: 1, Stream: "service", Name: "goat2-raft"}, control},
		{session.Payload{V: 1, Stream: "service", Name: "goat2.raft"}, ""},
		{session.Payload{V: 1, Stream: "service", Name: "goat2.data"}, ""},
		{session.Payload{V: 1, Stream: "tcp", Port: 22}, ""},
	}
	ctx := context.Background()
	for _, c := range cases {
		openMemberVia(ctx, []string{srv.URL}, id, peer.NodeID(), make([]byte, 32), c.payload)
		if got := rec.take(); len(got) != 1 || got[0] != c.want {
			t.Fatalf("%+v dialed with queries %q, want one %q", c.payload, got, c.want)
		}
	}
	OpenAny(ctx, []string{srv.URL}, peer.NodeID(), func(relay.Conn) (*session.Secure, error) {
		t.Fatal("the stand-in relay never connects")
		return nil, nil
	})
	if got := rec.take(); len(got) == 0 || got[0] != control {
		t.Fatalf("a join or account dial declared %q, want %q", got, control)
	}
	for _, p := range []session.Payload{{Stream: "join"}, {Stream: "account"}, {Stream: "service-pair"}} {
		if !ControlStream(p) {
			t.Fatalf("%s is not control", p.Stream)
		}
	}
}

// R-B done criterion, end to end with two real nodes: past the relay's cap only the metered
// session (tcp) closes 4430 and no new one opens, while mesh sync between the same nodes goes on.
func TestPastTheRelayCapOnlyMeteredSessionsCloseAndMeshSyncKeepsWorking(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.Relay.Meter = relayserver.Meter{Cap: 1 << 20}
	rs.Start()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	port := echoServer(t)
	sec, err := OpenTCP(ctx, []string{rs.URL}, b.id, memberNamed(t, b, "a"), port)
	if err != nil {
		t.Fatal(err)
	}
	src := make([]byte, 3<<20)
	var got bytes.Buffer
	if err := stream.Splice(ctx, sec, bytes.NewReader(src), &got, nil); relay.CodeOf(err) != wire.CodeOverCap {
		t.Fatalf("a tcp session past the cap ended with %v, want %d", err, wire.CodeOverCap)
	}
	if _, err := OpenTCP(ctx, []string{rs.URL}, b.id, memberNamed(t, b, "a"), port); relay.CodeOf(err) != wire.CodeOverCap {
		t.Fatalf("a new tcp session past the cap: %v, want %d", err, wire.CodeOverCap)
	}
	var res struct{ Results []PushResult }
	if err := Call(b.st, Request{Op: "push"}, &res); err != nil {
		t.Fatal(err)
	}
	if len(res.Results) != 1 || res.Results[0].Result != "taken" {
		t.Fatalf("mesh sync past the cap: %+v, want a taken", res.Results)
	}
	u, ok := rs.Relay.Usage(a.id.NodeID())
	if !ok || u.Used < 1<<20 || u.ControlFree == 0 || u.ControlOver != 0 {
		t.Fatalf("a's account %+v (%v): want the cap used by tcp and control within its allowance", u, ok)
	}
}
