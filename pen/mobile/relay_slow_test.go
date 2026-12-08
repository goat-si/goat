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

// slowRelay fronts target with a TCP proxy that holds every chunk coming back from the relay for delay: the same relay
// reached over a long path (owner's home Wi-Fi, 2026-12-08: KT routes the workers.dev relay to Los Angeles, about 140 ms
// per round trip, while the Oracle Seoul relay answers in 8 ms).
func slowRelay(t *testing.T, target string, delay time.Duration) string {
	t.Helper()
	u, err := url.Parse(target)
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
			go func() {
				defer c.Close()
				up, err := net.Dial("tcp", u.Host)
				if err != nil {
					return
				}
				defer up.Close()
				go func() { _, _ = io.Copy(up, c) }()
				buf := make([]byte, 32*1024)
				for {
					n, err := up.Read(buf)
					if n > 0 {
						time.Sleep(delay)
						if _, werr := c.Write(buf[:n]); werr != nil {
							return
						}
					}
					if err != nil {
						return
					}
				}
			}()
		}
	}()
	return u.Scheme + "://" + ln.Addr().String()
}

// A saved relay that answers only over a long path must not hold the session when another relay on this build's
// allowlist answers at once: after the fallback head start the allowlisted relays join the race and the fast one wins.
func TestAPhoneRacesAllowlistedRelaysWhenItsSavedRelayIsSlow(t *testing.T) {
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
	slow := slowRelay(t, fast.URL, time.Second)
	useFallbackRelays(t, slow, fast.URL)

	node, err := NewNode(mac.nodeID, mac.noisePub, slow)
	if err != nil {
		t.Fatal(err)
	}
	s, err := Dial(phone, node, "goat2", 20000)
	if err != nil {
		t.Fatalf("dial with a slow saved relay: %v", err)
	}
	defer s.Close()
	if s.Path() != fast.URL {
		t.Fatalf("Path() = %q, want the allowlisted relay that answers at once %q", s.Path(), fast.URL)
	}
	roundTrip(t, s, "fast-relay")
}
