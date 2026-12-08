package mobile

import (
	"context"
	"io"
	"net"
	"net/url"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// stalledRelay takes TCP connections at a relay URL and never answers: a saved relay that has not answered yet because
// it is reached over a long path (owner's home Wi-Fi, 2026-12-08: the ISP routes the workers.dev relay to Los Angeles,
// about 140 ms per round trip and 600 ms or more for a confirmed session, while the Oracle Seoul relay answers in 8 ms).
func stalledRelay(t *testing.T, like string) string {
	t.Helper()
	u, err := url.Parse(like)
	if err != nil {
		t.Fatal(err)
	}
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
			go func() { defer c.Close(); _, _ = io.Copy(io.Discard, c) }()
		}
	}()
	return u.Scheme + "://" + ln.Addr().String()
}

// A saved relay that has not answered must not hold the session while another relay on this build's allowlist answers
// at once: after the fallback head start the allowlisted relays join the race and the one that answers wins. Before,
// the fallbacks waited for the saved relay to fail (the 15 s race bound), longer than this 5 s dial.
func TestAPhoneRacesAllowlistedRelaysWhenItsSavedRelayHasNotAnswered(t *testing.T) {
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	fast := relaytest.New()
	defer fast.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, fast, phone)
	slow := stalledRelay(t, fast.URL)
	useFallbackRelays(t, slow, fast.URL)

	node, err := NewNode(mac.nodeID, mac.noisePub, slow)
	if err != nil {
		t.Fatal(err)
	}
	s, err := Dial(phone, node, "goat2", 5000)
	if err != nil {
		t.Fatalf("dial with a saved relay that has not answered: %v", err)
	}
	defer s.Close()
	if s.Path() != fast.URL {
		t.Fatalf("Path() = %q, want the allowlisted relay that answers at once %q", s.Path(), fast.URL)
	}
	roundTrip(t, s, "fast-relay")
}
