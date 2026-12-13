package relay

import (
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

func TestNotLiveMemberParksUplinkAndLeavesOtherConnAlone(t *testing.T) {
	var hits atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		w.WriteHeader(http.StatusForbidden)
		_, _ = io.WriteString(w, "not-live-member")
	}))
	t.Cleanup(srv.Close)
	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	u := NewUplink(srv.URL, id)
	u.MinBackoff = time.Millisecond
	u.MaxBackoff = 4 * time.Millisecond
	var parked atomic.Int32
	u.OnNotLiveMember = func() { parked.Add(1) }
	left, right := net.Pipe()
	t.Cleanup(func() { left.Close(); right.Close() })
	got := make(chan []byte, 1)
	go func() {
		b := make([]byte, 4)
		n, _ := io.ReadFull(right, b)
		got <- b[:n]
	}()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		_ = u.Run(ctx)
		close(done)
	}()
	deadline := time.Now().Add(2 * time.Second)
	for parked.Load() == 0 && time.Now().Before(deadline) {
		time.Sleep(5 * time.Millisecond)
	}
	if parked.Load() == 0 {
		t.Fatal("uplink did not park on not-live-member")
	}
	if _, err := left.Write([]byte("ping")); err != nil {
		t.Fatal(err)
	}
	select {
	case b := <-got:
		if string(b) != "ping" {
			t.Fatalf("p2p bytes %q", b)
		}
	default:
		t.Fatal("p2p read lost the bytes while the uplink was parked")
	}
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("run did not stop")
	}
	if hits.Load() < 1 {
		t.Fatal("relay was not dialed")
	}
}
