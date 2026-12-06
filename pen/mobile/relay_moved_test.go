package mobile

import (
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// useFallbackRelays makes list this build's allowlisted relays until the test ends.
func useFallbackRelays(t *testing.T, list ...string) {
	t.Helper()
	old := fallbackRelays
	fallbackRelays = func() []string { return list }
	t.Cleanup(func() { fallbackRelays = old })
}

// silentDirect is a direct candidate that takes the TCP connection and never answers the upgrade: a LAN or tailnet
// address seen from cellular, where nothing comes back.
func silentDirect(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); io.Copy(io.Discard, c) }()
		}
	}()
	return "ws://" + ln.Addr().String()
}

// The owner's iPhone, 2026-12-07: it paired while its host used relay A; the host later moved to relay B (both on this
// build's allowlist) and the phone's record still names only A. Off Wi-Fi its direct candidates (LAN, tailnet) lead
// nowhere and A answers 4404 because the node is not there, so the phone reached its host again only once Tailscale made
// a tailnet candidate routable. The phone now tries the build's other allowlisted relays as soon as every relay it saved
// failed without the node's own answer, and does not wait for the dead direct candidates first: the dial below has 10 s,
// less than the 15 s a race gives a silent direct candidate.
func TestAPhoneReachesAHostThatMovedToAnotherAllowlistedRelay(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	moved := relaytest.New() // B: the relay the host uses now
	defer moved.Close()
	paired := relaytest.New() // A: the relay in the phone's pairing record; the host left it
	defer paired.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, moved, phone)
	useFallbackRelays(t, paired.URL, moved.URL)

	node, err := NodeFromHints(mac.nodeID, mac.noisePub, silentDirect(t), paired.URL)
	if err != nil {
		t.Fatal(err)
	}
	s, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatalf("dial with only the relay the host left and a dead direct candidate: %v", err)
	}
	if s.Path() != moved.URL {
		t.Fatalf("Path() = %q, want the relay the host moved to %q", s.Path(), moved.URL)
	}
	roundTrip(t, s, "found-the-host")
	s.Close()
}

// fallbackFor names the other allowlisted relays only for a node whose saved relays include one on the allowlist.
func TestFallbackForNeedsASavedRelayOnTheAllowlist(t *testing.T) {
	allowed := []string{"https://a.example", "https://b.example", "https://c.example"}
	for _, c := range []struct {
		name          string
		direct, saved []string
		want          string
	}{
		{"moved host", nil, []string{"https://a.example/"}, "https://b.example https://c.example"},
		{"saved and direct skipped", []string{"https://c.example"}, []string{"https://a.example"}, "https://b.example"},
		{"relay-less machine", []string{"ws://192.168.1.2:47021"}, nil, ""},
		{"relays this build does not know", nil, []string{"https://other.example"}, ""},
	} {
		if got := strings.Join(fallbackFor(allowed, c.direct, c.saved), " "); got != c.want {
			t.Errorf("%s: fallbackFor = %q, want %q", c.name, got, c.want)
		}
	}
}

// A relay the phone saved that answers for the node keeps winning: the fallback relays are not dialed while it works.
func TestAPhoneDoesNotDialFallbackRelaysWhileItsOwnRelayAnswers(t *testing.T) {
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, rs, phone)
	var dialed atomic.Int64
	other := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		dialed.Add(1)
		http.NotFound(w, nil)
	}))
	defer other.Close()
	useFallbackRelays(t, rs.URL, other.URL)

	node, err := NewNode(mac.nodeID, mac.noisePub, rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	s, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	if s.Path() != rs.URL {
		t.Fatalf("Path() = %q, want the phone's own relay %q", s.Path(), rs.URL)
	}
	roundTrip(t, s, "own-relay")
	s.Close()
	if n := dialed.Load(); n != 0 {
		t.Fatalf("a fallback relay got %d requests although the phone's own relay answered", n)
	}
}
