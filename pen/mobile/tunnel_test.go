package mobile

import (
	"context"
	"crypto/rand"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// A phone's sessions after the first ride one multiplexed tunnel on a relay that offers it (contract "Multiplexed
// tunnel (v2)"): Noise handshakes, streams and their ends work as on client sockets of their own.
func TestDialsShareOneRelayTunnelWhereTheRelayOffersIt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.Relay.EnableV2Tunnel = true
	var sockets, tunnels atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasPrefix(r.URL.Path, "/v1/client/"):
			sockets.Add(1)
		case strings.HasPrefix(r.URL.Path, "/v2/tunnel/"):
			tunnels.Add(1)
		}
		rs.Relay.ServeHTTP(w, r)
	}))
	rs.URL = srv.URL
	defer func() {
		rs.Close()
		srv.CloseClientConnections()
		srv.Close()
	}()
	secret := make([]byte, 32)
	rand.Read(secret)
	nid, _ := fakeNode(t, ctx, rs, secret)
	node, err := NewNode(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	phone, _ := NewIdentity()
	p, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	roundTrip(t, p, "paired")
	p.Close()
	deadline := time.Now().Add(10 * time.Second)
	for !phoneTunnels.Supported(rs.URL) {
		if time.Now().After(deadline) {
			t.Fatal("the relay's tunnel was never found")
		}
		time.Sleep(5 * time.Millisecond)
	}
	before := sockets.Load()

	var wg sync.WaitGroup
	errs := make(chan error, 4)
	for i := range 4 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			s, err := Dial(phone, node, "goat2", 10000)
			if err != nil {
				errs <- err
				return
			}
			defer s.Close()
			if s.Path() != rs.URL {
				errs <- fmt.Errorf("path %q, want the relay", s.Path())
				return
			}
			roundTrip(t, s, fmt.Sprintf("over the tunnel %d", i))
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
	if got := sockets.Load() - before; got != 0 {
		t.Fatalf("4 dials opened %d client sockets, want 0 (all on the tunnel)", got)
	}
	if got := tunnels.Load(); got != 1 {
		t.Fatalf("tunnels dialed %d, want 1", got)
	}

	// After a network change the old tunnel takes no new session; the next dial opens a new one.
	RetireTunnels()
	s, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	roundTrip(t, s, "after retire")
	s.Close()
	if got := tunnels.Load(); got != 2 {
		t.Fatalf("tunnels dialed %d after RetireTunnels, want 2", got)
	}
}
