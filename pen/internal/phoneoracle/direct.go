package phoneoracle

import (
	"fmt"
	"net/netip"
	"net/url"
	"slices"
	"strings"
)

// MaxDirectCandidates caps the direct candidates a phone keeps for one node.
const MaxDirectCandidates = 16

var (
	// Shared overlay / CGNAT IPv4 (RFC 6598) and overlay IPv6 ULA prefixes.
	overlayV4 = netip.MustParsePrefix("100.64.0.0/10")
	overlayV6 = netip.MustParsePrefix("fd7a:115c:a1e0::/48")
)

// Lines splits newline-separated values, trimming each and dropping empty lines.
func Lines(raw string) []string {
	var out []string
	for _, u := range strings.Split(raw, "\n") {
		if u = strings.TrimSpace(u); u != "" {
			out = append(out, u)
		}
	}
	return out
}

// DialableDirectIP reports whether a phone may dial ip as a direct candidate: private LAN (RFC 1918 and IPv6 ULA
// fc00::/7, including fd7a:115c:a1e0::/48) or shared CGNAT overlay (100.64.0.0/10); loopback only when allowLoopback
// (tests); never unspecified, link-local, multicast or public unicast.
func DialableDirectIP(ip netip.Addr, allowLoopback bool) bool {
	if ip.IsLoopback() {
		return allowLoopback
	}
	if ip.IsUnspecified() || ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() ||
		ip.IsInterfaceLocalMulticast() || ip.IsMulticast() {
		return false
	}
	return ip.IsPrivate() || OverlayIP(ip)
}

// OverlayIP reports an address in the shared CGNAT overlay (100.64.0.0/10) or the overlay IPv6 ULA
// (fd7a:115c:a1e0::/48).
func OverlayIP(ip netip.Addr) bool { return overlayV4.Contains(ip) || overlayV6.Contains(ip) }

// DirectCandidate parses one direct candidate ("host:port", "[ipv6]:port", "ws://host:port" or "wss://host:port")
// into the canonical form a phone stores and dials: scheme://ip:port with a mapped IPv4 unmapped and ws:// for a bare
// address.
func DirectCandidate(raw string, allowLoopback bool) (string, error) {
	scheme := "ws"
	hostPort := raw
	if strings.Contains(raw, "://") {
		u, err := url.Parse(raw)
		if err != nil {
			return "", fmt.Errorf("mobile: bad direct address %q: %v", raw, err)
		}
		switch strings.ToLower(u.Scheme) {
		case "ws", "wss":
			scheme = strings.ToLower(u.Scheme)
		default:
			return "", fmt.Errorf("mobile: unsupported direct address scheme %q", u.Scheme)
		}
		if u.User != nil || u.Path != "" || u.RawQuery != "" || u.Fragment != "" {
			return "", fmt.Errorf("mobile: direct address %q must be scheme://host:port only", raw)
		}
		hostPort = u.Host
	}
	ap, err := netip.ParseAddrPort(hostPort)
	if err != nil || ap.Port() == 0 {
		return "", fmt.Errorf("mobile: bad direct address %q", raw)
	}
	if ap.Addr().Zone() != "" {
		return "", fmt.Errorf("mobile: direct address %q must not include a zone", raw)
	}
	ip := ap.Addr().Unmap()
	if !DialableDirectIP(ip, allowLoopback) {
		return "", fmt.Errorf("mobile: direct address %q is not a dialable unicast endpoint", raw)
	}
	return scheme + "://" + netip.AddrPortFrom(ip, ap.Port()).String(), nil
}

// CanonicalDirectLines parses newline-separated direct candidates (a node's answer, from Go or from the Rust
// transport) into the form a phone stores: canonical dialable candidates without repeats, at most
// MaxDirectCandidates; undialable ones are dropped.
func CanonicalDirectLines(raw string, allowLoopback bool) []string {
	var out []string
	for _, line := range Lines(raw) {
		canon, err := DirectCandidate(line, allowLoopback)
		if err != nil || slices.Contains(out, canon) {
			continue
		}
		if out = append(out, canon); len(out) == MaxDirectCandidates {
			break
		}
	}
	return out
}

// SharedDirect is the form of one stored canonical candidate that a phone's cache hands the Rust transport: the bare
// ip:port of a ws:// candidate. ws:// is the only direct scheme the Rust transport dials, so wss:// ones are left out.
func SharedDirect(stored string) (string, bool) { return strings.CutPrefix(stored, "ws://") }
