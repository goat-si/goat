package magicdns

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"time"
)

// DefaultConnectTimeout bounds one connect attempt to one resolved address.
const DefaultConnectTimeout = 5 * time.Second

// Dialer resolves MagicDNS names at the tailnet's resolver and connects to the checked tailnet address.
type Dialer struct {
	// Lookup replaces (&Resolver{}).Lookup (tests). Its answers are checked again before any dial.
	Lookup func(ctx context.Context, name string, family Family) ([]netip.Addr, error)
	// Dial replaces net.Dialer.DialContext (tests). It is only ever given an IP literal and port.
	Dial func(ctx context.Context, network, address string) (net.Conn, error)
	// ConnectTimeout bounds one connect attempt; zero is DefaultConnectTimeout.
	ConnectTimeout time.Duration
}

// Resolve returns name's tailnet addresses for family. Every address is checked against Tailscale's ranges here too,
// whatever Lookup answered.
func (d *Dialer) Resolve(ctx context.Context, name string, family Family) ([]netip.Addr, error) {
	canon, ok := ValidName(name)
	if !ok {
		return nil, ErrInvalidName
	}
	lookup := d.Lookup
	if lookup == nil {
		lookup = (&Resolver{}).Lookup
	}
	addrs, err := lookup(ctx, canon, family)
	if err != nil {
		return nil, err
	}
	if err := checkAddrs(addrs, family); err != nil {
		return nil, err
	}
	return addrs, nil
}

func checkAddrs(addrs []netip.Addr, family Family) error {
	if len(addrs) == 0 {
		return ErrNotFound
	}
	for _, a := range addrs {
		if !Tailnet(a) {
			return fmt.Errorf("%w: %s", ErrNotTailnet, a)
		}
		v4 := a.Unmap().Is4()
		if family == V4 && !v4 || family == V6 && v4 {
			return fmt.Errorf("magicdns: %s is not of the family asked for", a)
		}
	}
	return nil
}

// DialContext resolves address's MagicDNS name and connects to the first of its tailnet addresses that answers. It has
// the signature of net.Dialer.DialContext; address must be "<name>:<port>".
func (d *Dialer) DialContext(ctx context.Context, network, address string) (net.Conn, error) {
	family, err := FamilyOf(network)
	if err != nil {
		return nil, err
	}
	name, port, err := SplitHostPort(address)
	if err != nil {
		return nil, err
	}
	addrs, err := d.Resolve(ctx, name, family)
	if err != nil {
		return nil, err
	}
	return d.dialAddrs(ctx, family, addrs, port)
}

// Pinned returns a dial function for one resolution: it connects only to addrs (checked again) at port, and only when
// asked for exactly name:port, so a second request through it (an HTTP upgrade after a discovery read) reaches the same
// checked addresses and never resolves the name again. Any other address is refused.
func (d *Dialer) Pinned(name string, port uint16, addrs []netip.Addr) func(ctx context.Context, network, address string) (net.Conn, error) {
	canon, _ := ValidName(name)
	want := JoinHostPort(canon, port)
	pinned := append([]netip.Addr(nil), addrs...)
	return func(ctx context.Context, network, address string) (net.Conn, error) {
		family, err := FamilyOf(network)
		if err != nil {
			return nil, err
		}
		n, p, err := SplitHostPort(address)
		if err != nil || canon == "" || JoinHostPort(n, p) != want {
			return nil, fmt.Errorf("magicdns: %q is not the pinned address %q", address, want)
		}
		var use []netip.Addr
		for _, a := range pinned {
			v4 := a.Unmap().Is4()
			if family == Any || family == V4 && v4 || family == V6 && !v4 {
				use = append(use, a)
			}
		}
		if err := checkAddrs(use, family); err != nil {
			return nil, err
		}
		return d.dialAddrs(ctx, family, use, port)
	}
}

// dialAddrs connects to addrs in order, each attempt bounded by the connect timeout; a cancelled ctx ends it with
// ctx's error.
func (d *Dialer) dialAddrs(ctx context.Context, family Family, addrs []netip.Addr, port uint16) (net.Conn, error) {
	dial := d.Dial
	if dial == nil {
		var nd net.Dialer
		dial = nd.DialContext
	}
	timeout := d.ConnectTimeout
	if timeout <= 0 {
		timeout = DefaultConnectTimeout
	}
	network := "tcp"
	switch family {
	case V4:
		network = "tcp4"
	case V6:
		network = "tcp6"
	}
	var errs []error
	for _, a := range addrs {
		if !Tailnet(a) {
			return nil, fmt.Errorf("%w: %s", ErrNotTailnet, a)
		}
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		actx, cancel := context.WithTimeout(ctx, timeout)
		c, err := dial(actx, network, netip.AddrPortFrom(a.Unmap(), port).String())
		cancel()
		if err == nil {
			if ctx.Err() != nil {
				c.Close()
				return nil, ctx.Err()
			}
			return c, nil
		}
		errs = append(errs, err)
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	return nil, errors.Join(errs...)
}

// DialTLSContext dials address's MagicDNS name pinned (DialContext) and runs a TLS handshake whose SNI and certificate
// name are the MagicDNS name, never the IP. cfg may be nil; a cfg naming another ServerName is refused. The connection
// is closed when the handshake fails or ctx ends first.
func (d *Dialer) DialTLSContext(ctx context.Context, network, address string, cfg *tls.Config) (*tls.Conn, error) {
	name, _, err := SplitHostPort(address)
	if err != nil {
		return nil, err
	}
	var c *tls.Config
	if cfg != nil {
		c = cfg.Clone()
	} else {
		c = &tls.Config{}
	}
	if c.ServerName != "" {
		if sn, ok := ValidName(c.ServerName); !ok || sn != name {
			return nil, fmt.Errorf("magicdns: TLS server name %q differs from %q", c.ServerName, name)
		}
	}
	c.ServerName = name
	if c.MinVersion == 0 {
		c.MinVersion = tls.VersionTLS12
	}
	raw, err := d.DialContext(ctx, network, address)
	if err != nil {
		return nil, err
	}
	tc := tls.Client(raw, c)
	if err := tc.HandshakeContext(ctx); err != nil {
		raw.Close()
		return nil, err
	}
	return tc, nil
}
