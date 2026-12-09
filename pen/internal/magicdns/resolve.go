package magicdns

import (
	"context"
	"crypto/rand"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"strings"
	"time"

	"golang.org/x/net/dns/dnsmessage"
)

// Family picks the address families a lookup asks for.
type Family int

const (
	// Any asks for A and AAAA records; both queries must succeed.
	Any Family = iota
	// V4 asks for A records only.
	V4
	// V6 asks for AAAA records only.
	V6
)

// FamilyOf maps a dial network ("tcp", "tcp4", "tcp6") to the family it may use.
func FamilyOf(network string) (Family, error) {
	switch network {
	case "tcp":
		return Any, nil
	case "tcp4":
		return V4, nil
	case "tcp6":
		return V6, nil
	}
	return 0, fmt.Errorf("magicdns: network %q is not tcp, tcp4 or tcp6", network)
}

const (
	// DefaultLookupTimeout bounds one lookup (all its queries, retries and a TCP fallback).
	DefaultLookupTimeout = 5 * time.Second
	// DefaultRetry is how often an unanswered UDP query is sent again.
	DefaultRetry = time.Second
	maxMessage   = 65535
)

// Resolver asks one DNS server, Tailscale's resolver unless Server says otherwise, for a MagicDNS name's addresses. It
// never reads the hosts file, applies no search list (every query is the absolute name) and has no fallback server.
type Resolver struct {
	// Server is the resolver asked; the zero value is Quad100. Only tests point it elsewhere.
	Server netip.AddrPort
	// Timeout bounds one lookup; zero is DefaultLookupTimeout.
	Timeout time.Duration
	// Retry is the UDP resend interval; zero is DefaultRetry.
	Retry time.Duration
}

// Lookup returns name's addresses for family, A answers before AAAA answers. It fails when name is not a MagicDNS
// name, when any query fails, when any A or AAAA record in an answer is outside Tailscale's ranges (ErrNotTailnet), and
// when there is no address at all (ErrNotFound).
func (r *Resolver) Lookup(ctx context.Context, name string, family Family) ([]netip.Addr, error) {
	canon, ok := ValidName(name)
	if !ok {
		return nil, ErrInvalidName
	}
	timeout := r.Timeout
	if timeout <= 0 {
		timeout = DefaultLookupTimeout
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	var types []dnsmessage.Type
	switch family {
	case Any:
		types = []dnsmessage.Type{dnsmessage.TypeA, dnsmessage.TypeAAAA}
	case V4:
		types = []dnsmessage.Type{dnsmessage.TypeA}
	case V6:
		types = []dnsmessage.Type{dnsmessage.TypeAAAA}
	default:
		return nil, fmt.Errorf("magicdns: unknown family %d", family)
	}
	type result struct {
		addrs []netip.Addr
		err   error
	}
	results := make([]chan result, len(types))
	for i, t := range types {
		results[i] = make(chan result, 1)
		go func(ch chan<- result, t dnsmessage.Type) {
			a, err := r.query(ctx, canon, t)
			ch <- result{a, err}
		}(results[i], t)
	}
	// Both queries run to their end (each bounded by ctx), so an outside address in one answer is reported as
	// ErrNotTailnet even when the other query failed: a caller must never take a rebinding for a network error.
	var out []netip.Addr
	var firstErr, rebinding error
	for _, ch := range results {
		res := <-ch
		switch {
		case errors.Is(res.err, ErrNotTailnet):
			if rebinding == nil {
				rebinding = res.err
			}
		case res.err != nil && firstErr == nil:
			firstErr = res.err
		}
		out = append(out, res.addrs...)
	}
	if rebinding != nil {
		return nil, rebinding
	}
	if firstErr != nil {
		return nil, firstErr
	}
	if len(out) == 0 {
		return nil, ErrNotFound
	}
	return out, nil
}

func (r *Resolver) server() netip.AddrPort {
	if r.Server.IsValid() {
		return r.Server
	}
	return Quad100
}

// query asks for one record type over UDP, and over TCP when the UDP answer is truncated.
func (r *Resolver) query(ctx context.Context, name string, t dnsmessage.Type) ([]netip.Addr, error) {
	q, id, err := buildQuery(name, t)
	if err != nil {
		return nil, err
	}
	raw, err := r.exchangeUDP(ctx, q, id, name, t)
	if errors.Is(err, errTruncated) {
		raw, err = r.exchangeTCP(ctx, q)
	}
	if err != nil {
		return nil, err
	}
	return parseAnswer(raw, id, name, t)
}

var errTruncated = errors.New("magicdns: truncated answer")

func buildQuery(name string, t dnsmessage.Type) ([]byte, uint16, error) {
	var idb [2]byte
	if _, err := rand.Read(idb[:]); err != nil {
		return nil, 0, err
	}
	id := binary.BigEndian.Uint16(idb[:])
	qn, err := dnsmessage.NewName(name + ".")
	if err != nil {
		return nil, 0, ErrInvalidName
	}
	msg := dnsmessage.Message{
		Header:    dnsmessage.Header{ID: id, RecursionDesired: true},
		Questions: []dnsmessage.Question{{Name: qn, Type: t, Class: dnsmessage.ClassINET}},
	}
	b, err := msg.Pack()
	return b, id, err
}

func (r *Resolver) exchangeUDP(ctx context.Context, q []byte, id uint16, name string, t dnsmessage.Type) ([]byte, error) {
	var d net.Dialer
	c, err := d.DialContext(ctx, "udp", r.server().String())
	if err != nil {
		return nil, fmt.Errorf("magicdns: tailnet resolver unreachable: %w", err)
	}
	defer c.Close()
	retry := r.Retry
	if retry <= 0 {
		retry = DefaultRetry
	}
	// ctx's end cuts a blocked read. The callback runs only once ctx.Err() is set, and the loop checks ctx.Err()
	// after each deadline it sets, so a later deadline never undoes the cut.
	stop := context.AfterFunc(ctx, func() { c.SetDeadline(time.Unix(1, 0)) })
	defer stop()
	buf := make([]byte, maxMessage)
	for {
		if _, err := c.Write(q); err != nil {
			return nil, ctxErr(ctx, err)
		}
		resend := time.Now().Add(retry)
		if dl, ok := ctx.Deadline(); ok && dl.Before(resend) {
			resend = dl
		}
		c.SetReadDeadline(resend)
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		for {
			n, err := c.Read(buf)
			if err != nil {
				if ctx.Err() != nil {
					return nil, ctxErr(ctx, err)
				}
				var ne net.Error
				if errors.As(err, &ne) && ne.Timeout() {
					break // send again
				}
				// An ICMP refusal (nothing listens on 53) or another socket error: no fallback.
				return nil, fmt.Errorf("magicdns: tailnet resolver: %w", err)
			}
			if !answers(buf[:n], id, name, t) {
				continue // a stray datagram: keep waiting for ours
			}
			var h dnsmessage.Parser
			hdr, err := h.Start(buf[:n])
			if err != nil {
				continue
			}
			if hdr.Truncated {
				return nil, errTruncated
			}
			return append([]byte(nil), buf[:n]...), nil
		}
	}
}

func (r *Resolver) exchangeTCP(ctx context.Context, q []byte) ([]byte, error) {
	var d net.Dialer
	c, err := d.DialContext(ctx, "tcp", r.server().String())
	if err != nil {
		return nil, fmt.Errorf("magicdns: tailnet resolver unreachable over TCP: %w", err)
	}
	defer c.Close()
	if dl, ok := ctx.Deadline(); ok {
		c.SetDeadline(dl)
	}
	// Registered after the deadline above, so the cut on ctx's end is never overwritten.
	stop := context.AfterFunc(ctx, func() { c.SetDeadline(time.Unix(1, 0)) })
	defer stop()
	framed := make([]byte, 2+len(q))
	binary.BigEndian.PutUint16(framed, uint16(len(q)))
	copy(framed[2:], q)
	if _, err := c.Write(framed); err != nil {
		return nil, ctxErr(ctx, err)
	}
	var lb [2]byte
	if _, err := io.ReadFull(c, lb[:]); err != nil {
		return nil, ctxErr(ctx, err)
	}
	raw := make([]byte, binary.BigEndian.Uint16(lb[:]))
	if _, err := io.ReadFull(c, raw); err != nil {
		return nil, ctxErr(ctx, err)
	}
	return raw, nil
}

func ctxErr(ctx context.Context, err error) error {
	if ctx.Err() != nil {
		return ctx.Err()
	}
	return err
}

// answers reports whether raw is a response to our query: our id, the response bit, and exactly our question.
func answers(raw []byte, id uint16, name string, t dnsmessage.Type) bool {
	var p dnsmessage.Parser
	h, err := p.Start(raw)
	if err != nil || h.ID != id || !h.Response {
		return false
	}
	qs, err := p.AllQuestions()
	if err != nil || len(qs) != 1 {
		return false
	}
	return qs[0].Type == t && qs[0].Class == dnsmessage.ClassINET && strings.EqualFold(qs[0].Name.String(), name+".")
}

// parseAnswer reads the addresses of a response: NXDOMAIN is ErrNotFound, any other error code fails, and every A or
// AAAA record in the answer section must be a tailnet address. Records of other types (a CNAME) are skipped.
func parseAnswer(raw []byte, id uint16, name string, t dnsmessage.Type) ([]netip.Addr, error) {
	if !answers(raw, id, name, t) {
		return nil, errors.New("magicdns: the answer does not match the question")
	}
	var p dnsmessage.Parser
	h, err := p.Start(raw)
	if err != nil {
		return nil, err
	}
	if h.Truncated {
		// Only a UDP answer may be truncated (it is asked again over TCP); a truncated TCP answer is incomplete.
		return nil, errors.New("magicdns: truncated answer over TCP")
	}
	switch h.RCode {
	case dnsmessage.RCodeSuccess:
	case dnsmessage.RCodeNameError:
		return nil, ErrNotFound
	default:
		return nil, fmt.Errorf("magicdns: tailnet resolver answered %v", h.RCode)
	}
	if err := p.SkipAllQuestions(); err != nil {
		return nil, err
	}
	var out []netip.Addr
	for {
		rh, err := p.AnswerHeader()
		if errors.Is(err, dnsmessage.ErrSectionDone) {
			break
		}
		if err != nil {
			return nil, err
		}
		var ip netip.Addr
		switch rh.Type {
		case dnsmessage.TypeA:
			a, err := p.AResource()
			if err != nil {
				return nil, err
			}
			ip = netip.AddrFrom4(a.A)
		case dnsmessage.TypeAAAA:
			a, err := p.AAAAResource()
			if err != nil {
				return nil, err
			}
			ip = netip.AddrFrom16(a.AAAA)
		default:
			if err := p.SkipAnswer(); err != nil {
				return nil, err
			}
			continue
		}
		if !Tailnet(ip) {
			return nil, fmt.Errorf("%w: %s", ErrNotTailnet, ip)
		}
		if rh.Type == t && strings.EqualFold(rh.Name.String(), name+".") {
			out = append(out, ip.Unmap())
		}
	}
	return out, nil
}
