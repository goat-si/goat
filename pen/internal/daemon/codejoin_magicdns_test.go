package daemon

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/magicdns"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

const testMagicName = "studio.tail1234.ts.net"

// magicDNSHook answers testMagicName with answer and sends every pinned dial to the loopback address to, recording the
// address each dial was asked for.
type magicDNSHook struct {
	answer  string
	to      string
	lookups atomic.Int32
	mu      sync.Mutex
	dialed  []string
}

func (h *magicDNSHook) dialer() *magicdns.Dialer {
	return &magicdns.Dialer{
		Lookup: func(_ context.Context, name string, _ magicdns.Family) ([]netip.Addr, error) {
			h.lookups.Add(1)
			if name != testMagicName {
				return nil, magicdns.ErrNotFound
			}
			return []netip.Addr{netip.MustParseAddr(h.answer)}, nil
		},
		Dial: func(ctx context.Context, network, address string) (net.Conn, error) {
			h.mu.Lock()
			h.dialed = append(h.dialed, address)
			h.mu.Unlock()
			if h.to == "" {
				return nil, errors.New("connect: connection refused")
			}
			var d net.Dialer
			return d.DialContext(ctx, "tcp", h.to)
		},
	}
}

func TestValidateCodeJoinAddressTakesMagicDNSNames(t *testing.T) {
	for in, want := range map[string]string{
		"studio.tail1234.ts.net:47021":  "studio.tail1234.ts.net:47021",
		"Studio.Tail1234.TS.net.:47021": "studio.tail1234.ts.net:47021",
		"win.box.tail1234.ts.net:47021": "win.box.tail1234.ts.net:47021",
	} {
		got, err := validateCodeJoinAddress(in, false)
		if err != nil || got != want {
			t.Errorf("validateCodeJoinAddress(%q) = %q, %v; want %q", in, got, err, want)
		}
	}
	for _, bad := range []string{
		"studio.tail1234.ts.net", "studio.tail1234.ts.net:0", "tail1234.ts.net:47021", "localhost:47021",
		"example.com:47021", "studio.tail1234.ts.net.evil.com:47021", "user@studio.tail1234.ts.net:47021",
	} {
		if got, err := validateCodeJoinAddress(bad, true); err == nil {
			t.Errorf("validateCodeJoinAddress(%q) = %q, want error", bad, got)
		}
	}
}

// A join.code to a MagicDNS name resolves it once and reaches the member's direct listener on the pinned tailnet IP,
// for both the /v1/node read and the client socket.
func TestCodeJoinDialsAMagicDNSNamePinned(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := relayJoinPair(t, ctx, rs, func(o *Options) { o.DirectListen = "127.0.0.1:0" })
	_, port, _ := net.SplitHostPort(a.d.DirectAddr())
	hook := &magicDNSHook{answer: "100.101.1.2", to: a.d.DirectAddr()}
	b.d.magicDNS = hook.dialer()
	join, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer join.Close()
	join.SetDeadline(time.Now().Add(15 * time.Second))
	if err = join.Send(Request{Op: "join.code", Address: "Studio.Tail1234.ts.net:" + port, Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var code codeLine
	if err = join.Next(&code); err != nil {
		t.Fatal(err)
	}
	if code.Path != "direct" || len(code.Code) != 6 {
		t.Fatalf("code line %+v", code)
	}
	if hook.lookups.Load() != 1 {
		t.Fatalf("looked the name up %d times, want once", hook.lookups.Load())
	}
	hook.mu.Lock()
	defer hook.mu.Unlock()
	if len(hook.dialed) != 2 {
		t.Fatalf("dialed %v, want the /v1/node read and the client socket", hook.dialed)
	}
	for _, d := range hook.dialed {
		if d != "100.101.1.2:"+port {
			t.Fatalf("dialed %q, want the pinned tailnet IP", d)
		}
	}
}

// A MagicDNS answer outside the tailnet ends the join: nothing is dialed and the rendezvous is not tried.
func TestCodeJoinRefusesAMagicDNSRebinding(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := relayJoinPair(t, ctx, rs, nil)
	openRendezvous(t, rs, a, testRendezvous)
	for _, answer := range []string{"127.0.0.1", "192.168.1.20", "8.8.8.8", "::1"} {
		hook := &magicDNSHook{answer: answer}
		b.d.magicDNS = hook.dialer()
		var line codeLine
		err := Call(b.st, Request{Op: "join.code", Address: testMagicName + ":47021", Rendezvous: testRendezvous, Name: "joiner"}, &line)
		if err == nil || !strings.Contains(err.Error(), "tailnet") {
			t.Fatalf("%s: got %+v, %v; want a tailnet refusal", answer, line, err)
		}
		if strings.Contains(err.Error(), "relay") {
			t.Fatalf("%s: fell back to the rendezvous: %v", answer, err)
		}
		if len(hook.dialed) != 0 {
			t.Fatalf("%s: dialed %v", answer, hook.dialed)
		}
	}
}

// A MagicDNS name that answers but whose listener does not still falls back to the rendezvous.
func TestCodeJoinMagicDNSUnreachableUsesTheRendezvous(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := relayJoinPair(t, ctx, rs, nil)
	openRendezvous(t, rs, a, testRendezvous)
	hook := &magicDNSHook{answer: "100.101.1.2"}
	b.d.magicDNS = hook.dialer()
	join, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer join.Close()
	join.SetDeadline(time.Now().Add(30 * time.Second))
	if err = join.Send(Request{Op: "join.code", Address: testMagicName + ":47021", Rendezvous: testRendezvous, Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var code codeLine
	if err = join.Next(&code); err != nil {
		t.Fatal(err)
	}
	if code.Path != "relay" {
		t.Fatalf("path %q, want relay", code.Path)
	}
}
