package mobile

// MagicDNS names as direct candidates (Part 8 TS-4). A person may give a paired machine a route by its tailnet name
// (`studio.tail1234.ts.net:47021`). Names never reach pathrace or the system resolver: this cache resolves them through
// Tailscale's resolver only (package magicdns: 100.100.100.100, every answer a tailnet address, a rebinding refuses the
// whole answer) and hands the checked IP literals to the dial as ordinary direct candidates, so a dial is still one race
// with one winner. A dial never waits for a lookup unless its node has nothing else to dial.

import (
	"context"
	"net"
	"net/netip"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/magicdns"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
)

const (
	// maxNodeNames is how many MagicDNS names one node keeps (the phone's form allows two).
	maxNodeNames = 2
	// magicNameTTL is how long a resolved name's literals are used before they are asked for again.
	magicNameTTL = 5 * time.Minute
	// magicNameLookupTimeout bounds one lookup (both families).
	magicNameLookupTimeout = 2 * time.Second
	// maxMagicNames bounds the cache however many names the phone has seen.
	maxMagicNames = 64
)

type magicEntry struct {
	addrs []netip.Addr
	at    time.Time
}

type magicNameCache struct {
	mu       sync.Mutex
	entries  map[string]magicEntry
	inflight map[string]chan struct{}
	// generation changes on clear, so a lookup started before it fills nothing.
	generation uint64
	lookup     func(ctx context.Context, name string, family magicdns.Family) ([]netip.Addr, error)
	now        func() time.Time
}

var magicNames = &magicNameCache{
	lookup: (&magicdns.Resolver{Timeout: magicNameLookupTimeout}).Lookup,
	now:    time.Now,
}

func (c *magicNameCache) clear() {
	c.mu.Lock()
	c.entries = nil
	// A lookup started before the clear may answer for the old path: later dials start their own.
	c.inflight = nil
	c.generation++
	c.mu.Unlock()
}

// fresh reports whether name has unexpired literals (tests).
func (c *magicNameCache) fresh(name string) bool {
	_, ok := c.cached(name)
	return ok
}

func (c *magicNameCache) cached(name string) ([]netip.Addr, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	e, ok := c.entries[name]
	if !ok || c.now().Sub(e.at) >= magicNameTTL {
		return nil, false
	}
	return e.addrs, true
}

// refresh starts one lookup of name (none when one runs) and returns a channel closed when it ends.
func (c *magicNameCache) refresh(name string) <-chan struct{} {
	c.mu.Lock()
	defer c.mu.Unlock()
	if done, ok := c.inflight[name]; ok {
		return done
	}
	if c.inflight == nil {
		c.inflight = map[string]chan struct{}{}
	}
	done := make(chan struct{})
	c.inflight[name] = done
	generation := c.generation
	lookup := c.lookup
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), magicNameLookupTimeout)
		addrs, err := (&magicdns.Dialer{Lookup: lookup}).Resolve(ctx, name, magicdns.Any)
		cancel()
		c.mu.Lock()
		if err == nil && generation == c.generation {
			if c.entries == nil {
				c.entries = map[string]magicEntry{}
			}
			if _, ok := c.entries[name]; !ok && len(c.entries) >= maxMagicNames {
				for k := range c.entries {
					delete(c.entries, k)
					break
				}
			}
			c.entries[name] = magicEntry{addrs: addrs, at: c.now()}
		}
		if c.inflight[name] == done {
			delete(c.inflight, name)
		}
		c.mu.Unlock()
		close(done)
	}()
	return done
}

// candidates is the direct dial URLs of names: cached literals at once; a missing or stale name is looked up in the
// background, and waited for (until ctx ends) only when wait is set.
func (c *magicNameCache) candidates(ctx context.Context, names []string, wait bool) []string {
	var out []string
	for _, hostPort := range names {
		name, port, err := magicdns.SplitHostPort(hostPort)
		if err != nil {
			continue
		}
		addrs, ok := c.cached(name)
		if !ok {
			done := c.refresh(name)
			if !wait {
				continue
			}
			select {
			case <-done:
			case <-ctx.Done():
				continue
			}
			if addrs, ok = c.cached(name); !ok {
				continue
			}
		}
		for _, a := range addrs {
			out = append(out, "ws://"+netip.AddrPortFrom(a, port).String())
		}
	}
	return out
}

// parseNameCandidate is the canonical `<name>.<tailnet>.ts.net:<port>` of a hint, or false.
func parseNameCandidate(raw string) (string, bool) {
	name, port, err := magicdns.SplitHostPort(strings.TrimSpace(raw))
	if err != nil {
		return "", false
	}
	return magicdns.JoinHostPort(name, port), true
}

// dialCandidates is the node's direct candidates for one dial: its IP literals, then the checked literals of its
// MagicDNS names, without repeats and within maxDirectCandidates. It waits for a name lookup only when the node has
// no literal and no relay.
func dialCandidates(ctx context.Context, n *Node) []string {
	direct, relayURLs := n.paths()
	n.mu.RLock()
	names := append([]string(nil), n.names...)
	n.mu.RUnlock()
	if len(names) == 0 {
		return direct
	}
	seen := map[string]bool{}
	for _, u := range direct {
		seen[u] = true
	}
	for _, u := range magicNames.candidates(ctx, names, len(direct) == 0 && len(relayURLs) == 0) {
		if !seen[u] && len(direct) < maxDirectCandidates {
			seen[u] = true
			direct = append(direct, u)
		}
	}
	return direct
}

// ForgetRelayWinners forgets which nodes a relay won the last race to and every resolved MagicDNS name: call it after a
// network path change (a VPN or Tailscale coming up), so the next dial to every node gives its direct candidates their
// head start again and resolves names on the new path.
func ForgetRelayWinners() {
	pathrace.ForgetRelayWinners()
	magicNames.clear()
}

// ForgetNodeRelayWinner forgets that a relay won nodeID's last race (a person asked to try the direct path again).
func ForgetNodeRelayWinner(nodeID string) { pathrace.ForgetNodeRelayWinner(nodeID) }

func isTailnetAddr(ip netip.Addr) bool {
	ip = ip.Unmap()
	return phoneoracle.OverlayIP(ip)
}

// LocalTailnet reports whether an interface of this device holds a Tailscale address (100.64.0.0/10 or
// fd7a:115c:a1e0::/48). False is a hint, not proof: a VPN may hide its addresses from the app.
func LocalTailnet() bool {
	addrs, err := net.InterfaceAddrs()
	if err != nil {
		return false
	}
	for _, a := range addrs {
		prefix, err := netip.ParsePrefix(a.String())
		if err == nil && isTailnetAddr(prefix.Addr()) {
			return true
		}
	}
	return false
}
