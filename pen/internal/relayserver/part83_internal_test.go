package relayserver

import (
	"context"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
)

type closeWS struct {
	code websocket.StatusCode
}

func (c *closeWS) Write(context.Context, websocket.MessageType, []byte) error { return nil }
func (c *closeWS) Close(code websocket.StatusCode, _ string) error {
	c.code = code
	return nil
}
func (c *closeWS) CloseNow() error { return nil }

func TestLowOrderEphemeralCloses1008BeforeForward(t *testing.T) {
	s := New(DefaultLimits())
	rm := &room{srv: s, clients: map[uint32]*sock{}, pendingClients: map[uint32]*sock{}}
	ws := &closeWS{}
	c := &sock{role: roleClient, room: rm, out: newOutq(ws, time.Second, nil)}
	t.Cleanup(func() { c.out.wait() })
	k := ident.LowOrderX25519(0)
	msg := append([]byte{0x01}, k[:]...)
	msg = append(msg, 1, 2, 3, 4)
	rm.mu.Lock()
	rm.onClientData(c, msg)
	rm.mu.Unlock()
	c.out.wait()
	if ws.code != websocket.StatusPolicyViolation {
		t.Fatalf("close %d, want 1008", ws.code)
	}
}

func TestMemoryTightRejectsWith1013(t *testing.T) {
	prev := memoryTight
	memoryTight = func() bool { return true }
	t.Cleanup(func() { memoryTight = prev })
	s := New(DefaultLimits())
	srv := httptest.NewServer(s)
	t.Cleanup(srv.Close)
	id, _ := ident.Generate(nil)
	u := "ws" + srv.URL[len("http"):] + "/v1/client/" + id.NodeID()
	ws, _, err := websocket.Dial(context.Background(), u, &websocket.DialOptions{CompressionMode: websocket.CompressionDisabled})
	if err != nil {
		t.Fatal(err)
	}
	defer ws.CloseNow()
	_, _, err = ws.Read(context.Background())
	if websocket.CloseStatus(err) != websocket.StatusTryAgainLater {
		t.Fatalf("close %v, want 1013", err)
	}
}

func TestMemoryHeadroomMath(t *testing.T) {
	if memoryHeadroomTight("max", "10", "inactive_file 1\nactive_file 1\n") {
		t.Fatal("unlimited cgroup is not tight")
	}
	stat := "inactive_file 0\nactive_file 0\n"
	if !memoryHeadroomTight("1000", "950", stat) {
		t.Fatal("50 of 1000 free should be tight")
	}
	if memoryHeadroomTight("1000", "100", "inactive_file 0\nactive_file 0\n") {
		t.Fatal("900 of 1000 free is not tight")
	}
}
