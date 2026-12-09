// Package magicdns resolves Tailscale MagicDNS names and dials the tailnet address they name, pinned.
//
// A MagicDNS name (`<node>.<tailnet>.ts.net`) is looked up only at Tailscale's own resolver (100.100.100.100, "quad
// 100"), never through the system resolver, the hosts file or a search list, so the lookup never leaves the tailnet's
// rules. Every address in the answer must be in Tailscale's ranges (100.64.0.0/10, fd7a:115c:a1e0::/48); one address
// outside them fails the whole lookup, which refuses DNS rebinding to loopback, LAN or public addresses. The dial then
// goes to the checked IP literal, and a TLS dial keeps the MagicDNS name as its SNI and certificate name.
//
// The ranges say an address is a tailnet address, not which node owns it: the session layer above (Noise, the code
// join's SAS code, TLS) still authenticates the peer.
package magicdns

import (
	"errors"
	"net"
	"net/netip"
	"strconv"
	"strings"
)

var (
	// TailnetV4 is Tailscale's IPv4 range (CGNAT shared address space).
	TailnetV4 = netip.MustParsePrefix("100.64.0.0/10")
	// TailnetV6 is Tailscale's IPv6 ULA range.
	TailnetV6 = netip.MustParsePrefix("fd7a:115c:a1e0::/48")
	// Quad100 is Tailscale's MagicDNS resolver.
	Quad100 = netip.AddrPortFrom(netip.MustParseAddr("100.100.100.100"), 53)
)

// Suffix is the domain every MagicDNS name ends in.
const Suffix = ".ts.net"

var (
	// ErrInvalidName is a name that is not `<node>.<tailnet>.ts.net` (or an address that is not such a name and a port).
	ErrInvalidName = errors.New("not a MagicDNS name (<node>.<tailnet>.ts.net)")
	// ErrNotTailnet is an answer with an address outside Tailscale's ranges: the whole lookup is refused.
	ErrNotTailnet = errors.New("MagicDNS answer outside the tailnet's address ranges")
	// ErrNotFound is a name with no tailnet address.
	ErrNotFound = errors.New("MagicDNS name has no tailnet address")
)

// Tailnet reports whether ip is in Tailscale's ranges. A zoned address is never one.
func Tailnet(ip netip.Addr) bool {
	if !ip.IsValid() || ip.Zone() != "" {
		return false
	}
	ip = ip.Unmap()
	return TailnetV4.Contains(ip) || TailnetV6.Contains(ip)
}

// ValidName returns raw's canonical form (lowercase, no trailing dot) when it is a MagicDNS name: at least a node label
// and a tailnet label before "ts.net", each label 1 to 63 letters, digits or hyphens (no hyphen at either end), 253
// bytes at most.
func ValidName(raw string) (string, bool) {
	name := strings.ToLower(strings.TrimSuffix(raw, "."))
	if len(name) > 253 || !strings.HasSuffix(name, Suffix) {
		return "", false
	}
	labels := strings.Split(name, ".")
	if len(labels) < 4 {
		return "", false
	}
	for _, l := range labels {
		if !validLabel(l) {
			return "", false
		}
	}
	return name, true
}

func validLabel(l string) bool {
	if len(l) == 0 || len(l) > 63 || l[0] == '-' || l[len(l)-1] == '-' {
		return false
	}
	for i := 0; i < len(l); i++ {
		c := l[i]
		if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

// SplitHostPort splits "<name>:<port>" into the canonical MagicDNS name and a port from 1 to 65535 written without
// leading zeros.
func SplitHostPort(address string) (string, uint16, error) {
	host, p, err := net.SplitHostPort(address)
	if err != nil {
		return "", 0, ErrInvalidName
	}
	name, ok := ValidName(host)
	if !ok {
		return "", 0, ErrInvalidName
	}
	port, err := strconv.ParseUint(p, 10, 16)
	if err != nil || port == 0 || strconv.FormatUint(port, 10) != p {
		return "", 0, ErrInvalidName
	}
	return name, uint16(port), nil
}

// JoinHostPort is "<name>:<port>".
func JoinHostPort(name string, port uint16) string {
	return net.JoinHostPort(name, strconv.Itoa(int(port)))
}
