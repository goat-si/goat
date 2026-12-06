// Package directaddrs is the addrs stream (contract "Direct listener", "Direct addresses", v1.5): after an
// authenticated kind 0x01 handshake from a key the node's goat2 registration lists, the node answers with its direct
// candidates in one record and closes. Both ends use this package so the record means the same on both sides.
package directaddrs

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"net/netip"
)

// Stream is the handshake payload's stream value that asks for the node's direct candidates.
const Stream = "addrs"

// MaxAddrs is the most candidates one answer carries.
const MaxAddrs = 16

// MaxRecord bounds the answer's plaintext (16 bracketed IPv6 candidates with ports fit in about 800 bytes).
const MaxRecord = 1024

// answer is the record's JSON line. A receiver ignores unknown members.
type answer struct {
	V      int      `json:"v"`
	Addrs  []string `json:"addrs"`
	Relays []string `json:"relays,omitempty"`
}

// incoming is answer as read: addrs must be present and an array (a missing or null list is malformed, not empty).
type incoming struct {
	V     int       `json:"v"`
	Addrs *[]string `json:"addrs"`
}

// ValidAddr reports a candidate in canonical form: an IP literal without zone (IPv6 in brackets, no IPv4-mapped IPv6)
// and a port 1 to 65535, written exactly as netip renders it (the form of the addrs record, contract "addrs record").
func ValidAddr(s string) bool {
	ap, err := netip.ParseAddrPort(s)
	if err != nil || ap.Port() == 0 || ap.Addr().Zone() != "" || ap.Addr().Is4In6() {
		return false
	}
	return ap.String() == s
}

// Encode renders the answer record: one JSON line with every address canonical, at most MaxAddrs of them.
func Encode(addrs []string) ([]byte, error) {
	return EncodeWithRelays(addrs, nil)
}

// EncodeWithRelays drops trailing relays until the entire line fits older receivers' bound.
func EncodeWithRelays(addrs, relays []string) ([]byte, error) {
	if len(addrs) > MaxAddrs {
		return nil, fmt.Errorf("directaddrs: %d addresses, at most %d", len(addrs), MaxAddrs)
	}
	for _, a := range addrs {
		if !ValidAddr(a) {
			return nil, fmt.Errorf("directaddrs: address %q is not canonical ip:port", a)
		}
	}
	if addrs == nil {
		addrs = []string{}
	}
	b, err := json.Marshal(answer{V: 1, Addrs: addrs, Relays: relays})
	if err != nil {
		return nil, err
	}
	for len(b)+1 > MaxRecord && len(relays) > 0 {
		relays = relays[:len(relays)-1]
		b, err = json.Marshal(answer{V: 1, Addrs: addrs, Relays: relays})
		if err != nil {
			return nil, err
		}
	}
	b = append(b, '\n')
	if len(b) > MaxRecord {
		return nil, errors.New("directaddrs: answer over the record bound")
	}
	return b, nil
}

// DecodeWithRelays accepts old answers and ignores malformed optional relay members.
func DecodeWithRelays(rec []byte) ([]string, []string, error) {
	addrs, err := Decode(rec)
	if err != nil {
		return nil, nil, err
	}
	var a struct {
		Relays json.RawMessage `json:"relays"`
	}
	_ = json.Unmarshal(rec, &a)
	var relays []string
	if json.Unmarshal(a.Relays, &relays) != nil {
		relays = nil
	}
	return addrs, relays, nil
}

// Decode reads an answer record. It refuses a record over MaxRecord, anything but one JSON line ending in LF, v other
// than 1, more than MaxAddrs addresses, a duplicate, or an address that is not canonical: the whole answer is then
// unusable, never partly taken.
func Decode(rec []byte) ([]string, error) {
	if len(rec) > MaxRecord {
		return nil, errors.New("directaddrs: answer over the record bound")
	}
	if len(rec) == 0 || rec[len(rec)-1] != '\n' || bytes.IndexByte(rec[:len(rec)-1], '\n') >= 0 {
		return nil, errors.New("directaddrs: answer is not one line")
	}
	var a incoming
	if err := json.Unmarshal(rec, &a); err != nil {
		return nil, fmt.Errorf("directaddrs: answer: %v", err)
	}
	if a.V != 1 {
		return nil, fmt.Errorf("directaddrs: answer version %d", a.V)
	}
	if a.Addrs == nil {
		return nil, errors.New("directaddrs: answer has no addrs list")
	}
	addrs := *a.Addrs
	if len(addrs) > MaxAddrs {
		return nil, fmt.Errorf("directaddrs: %d addresses, at most %d", len(addrs), MaxAddrs)
	}
	seen := map[string]bool{}
	for _, s := range addrs {
		if !ValidAddr(s) || seen[s] {
			return nil, fmt.Errorf("directaddrs: bad address %q", s)
		}
		seen[s] = true
	}
	return addrs, nil
}
