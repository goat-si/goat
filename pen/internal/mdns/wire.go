// Package mdns implements a minimal, stdlib-only mDNS DNS-SD layer (RFC 6762 /
// RFC 6763 subset) for discovering and advertising Pen 2 nodes over LAN using
// the `_pen._tcp.local.` service type.
package mdns

import (
	"encoding/binary"
	"errors"
	"fmt"
	"net/netip"
	"sort"
	"strings"
)

const (
	// ServiceType is the canonical DNS-SD service name for Pen 2 LAN peers.
	ServiceType = "_pen._tcp.local."
	// MulticastIPv4 is the standard IPv4 mDNS multicast group.
	MulticastIPv4 = "224.0.0.251"
	// Port is the standard mDNS UDP port.
	Port = 5353
	// MulticastAddrV4 is the standard IPv4 mDNS multicast endpoint.
	MulticastAddrV4 = "224.0.0.251:5353"
	// DefaultTTL is the default mDNS record TTL in seconds.
	DefaultTTL uint32 = 120

	// RFC 6762 / DoS protection limits.
	MaxQuestionsPerPacket = 8
	MaxTXTRecords         = 32
	MaxTXTBytes           = 2048

	// DNS record types used for DNS-SD.
	TypeA    uint16 = 1
	TypePTR  uint16 = 12
	TypeTXT  uint16 = 16
	TypeAAAA uint16 = 28
	TypeSRV  uint16 = 33

	// DNS classes.
	ClassIN         uint16 = 1
	ClassCacheFlush uint16 = 0x8001

	// DNS header flags.
	FlagResponse uint16 = 0x8000
	FlagAuth     uint16 = 0x0400

	dnsHeaderSize   = 12
	maxLabelLen     = 63
	maxNameLen      = 255
	maxPointerJumps = 16
	maxRecords      = 128
)

var (
	ErrPacketTooShort     = errors.New("mdns: packet too short")
	ErrInvalidName        = errors.New("mdns: invalid DNS name")
	ErrLabelTooLong       = errors.New("mdns: DNS label exceeds 63 bytes")
	ErrNameTooLong        = errors.New("mdns: DNS name exceeds 255 bytes")
	ErrCompressionLoop    = errors.New("mdns: DNS compression pointer loop")
	ErrCompressionBounds  = errors.New("mdns: DNS compression pointer out of bounds")
	ErrMalformedRecord    = errors.New("mdns: malformed resource record")
	ErrRecordCountTooHigh = errors.New("mdns: too many DNS records in packet")
)

// Header is a 12-byte DNS message header.
type Header struct {
	ID      uint16
	Flags   uint16
	QDCount uint16
	ANCount uint16
	NSCount uint16
	ARCount uint16
}

// Question is a DNS question entry.
type Question struct {
	Name  string
	Type  uint16
	Class uint16
}

// ResourceRecord is a DNS resource record (answer, authority, or additional).
type ResourceRecord struct {
	Name  string
	Type  uint16
	Class uint16
	TTL   uint32
	RData []byte

	// Decoded convenience fields populated during DecodeMessage.
	Target string
	SRV    *SRVData
	TXT    []string
	Addr   netip.Addr
}

// SRVData holds decoded SRV record fields.
type SRVData struct {
	Priority uint16
	Weight   uint16
	Port     uint16
	Target   string
}

// Message is a decoded mDNS packet.
type Message struct {
	Header      Header
	Questions   []Question
	Answers     []ResourceRecord
	Authorities []ResourceRecord
	Additionals []ResourceRecord
}

// IsResponse reports whether the DNS QR bit is set.
func (m *Message) IsResponse() bool {
	return m.Header.Flags&FlagResponse != 0
}

// NormalizeName lowercases a DNS name and ensures a trailing dot.
func NormalizeName(name string) string {
	trimmed := strings.TrimSpace(name)
	if trimmed == "" || trimmed == "." {
		return "."
	}
	trimmed = strings.ToLower(trimmed)
	if !strings.HasSuffix(trimmed, ".") {
		trimmed += "."
	}
	return trimmed
}

// FullInstanceName constructs `<instance>.<service>` in canonical form.
func FullInstanceName(instance, service string) string {
	svc := NormalizeName(service)
	inst := strings.TrimSpace(instance)
	if inst == "" {
		return svc
	}
	lower := strings.ToLower(inst)
	if strings.HasSuffix(lower, "."+svc) || strings.HasSuffix(lower+".", "."+svc) {
		return NormalizeName(inst)
	}
	return strings.TrimSuffix(inst, ".") + "." + svc
}

// EncodeName encodes a domain name into wire-format DNS labels without compression.
func EncodeName(name string) ([]byte, error) {
	if name == "" || name == "." {
		return []byte{0}, nil
	}
	trimmed := strings.TrimSuffix(name, ".")
	if trimmed == "" {
		return []byte{0}, nil
	}
	labels := strings.Split(trimmed, ".")
	out := make([]byte, 0, len(trimmed)+2)
	for _, label := range labels {
		if len(label) == 0 {
			return nil, fmt.Errorf("%w: empty label in %q", ErrInvalidName, name)
		}
		if len(label) > maxLabelLen {
			return nil, fmt.Errorf("%w: %q", ErrLabelTooLong, label)
		}
		out = append(out, byte(len(label)))
		out = append(out, label...)
	}
	out = append(out, 0)
	if len(out) > maxNameLen {
		return nil, fmt.Errorf("%w: %q", ErrNameTooLong, name)
	}
	return out, nil
}

// DecodeName decodes a wire-format DNS name starting at offset, supporting RFC 1035
// compression pointers with strict bounds and cycle checks.
func DecodeName(pkt []byte, offset int) (string, int, error) {
	if offset < 0 || offset >= len(pkt) {
		return "", 0, ErrPacketTooShort
	}

	var labels []string
	visited := make(map[int]struct{})
	pos := offset
	nextPos := 0
	jumped := false
	jumps := 0
	totalWireLen := 0

	for {
		if pos >= len(pkt) {
			return "", 0, ErrPacketTooShort
		}
		length := int(pkt[pos])
		if length == 0 {
			if !jumped {
				nextPos = pos + 1
			}
			totalWireLen++
			if totalWireLen > maxNameLen {
				return "", 0, ErrNameTooLong
			}
			break
		}

		// Compression pointer: top two bits are 11 (0xC0).
		if length&0xC0 == 0xC0 {
			if pos+1 >= len(pkt) {
				return "", 0, ErrPacketTooShort
			}
			ptr := ((length & 0x3F) << 8) | int(pkt[pos+1])
			if ptr >= len(pkt) {
				return "", 0, ErrCompressionBounds
			}
			if _, seen := visited[pos]; seen {
				return "", 0, ErrCompressionLoop
			}
			visited[pos] = struct{}{}
			if ptr == pos {
				return "", 0, ErrCompressionLoop
			}
			jumps++
			if jumps > maxPointerJumps {
				return "", 0, ErrCompressionLoop
			}
			if !jumped {
				nextPos = pos + 2
				jumped = true
			}
			pos = ptr
			continue
		}

		// Reserved label types (01 or 10 in top two bits) are invalid.
		if length&0xC0 != 0 {
			return "", 0, ErrInvalidName
		}
		if length > maxLabelLen {
			return "", 0, ErrLabelTooLong
		}
		if pos+1+length > len(pkt) {
			return "", 0, ErrPacketTooShort
		}
		if _, seen := visited[pos]; seen {
			return "", 0, ErrCompressionLoop
		}
		visited[pos] = struct{}{}

		label := string(pkt[pos+1 : pos+1+length])
		labels = append(labels, label)
		totalWireLen += 1 + length
		if totalWireLen > maxNameLen {
			return "", 0, ErrNameTooLong
		}
		pos += 1 + length
	}

	if len(labels) == 0 {
		return ".", nextPos, nil
	}
	return strings.Join(labels, ".") + ".", nextPos, nil
}

// EncodeTXT encodes TXT strings as length-prefixed character-strings (RFC 1035 / RFC 6763).
func EncodeTXT(entries []string) ([]byte, error) {
	if len(entries) == 0 {
		return []byte{0}, nil
	}
	out := make([]byte, 0, len(entries)*16)
	for _, entry := range entries {
		if len(entry) > 255 {
			return nil, fmt.Errorf("%w: TXT entry exceeds 255 bytes", ErrMalformedRecord)
		}
		out = append(out, byte(len(entry)))
		out = append(out, entry...)
	}
	return out, nil
}

// DecodeTXT decodes TXT RDATA into character-strings, enforcing MaxTXTRecords and MaxTXTBytes.
func DecodeTXT(rdata []byte) ([]string, error) {
	if len(rdata) == 0 {
		return nil, nil
	}
	var out []string
	pos := 0
	totalBytes := 0
	for pos < len(rdata) {
		n := int(rdata[pos])
		pos++
		if pos+n > len(rdata) {
			return nil, fmt.Errorf("%w: truncated TXT entry", ErrMalformedRecord)
		}
		if n > 0 {
			if len(out) >= MaxTXTRecords || totalBytes+n > MaxTXTBytes {
				break
			}
			out = append(out, string(rdata[pos:pos+n]))
			totalBytes += n
		}
		pos += n
		if pos > MaxTXTBytes+MaxTXTRecords {
			break
		}
	}
	return out, nil
}

// EncodeSRV encodes an SRV record's RDATA.
func EncodeSRV(srv SRVData) ([]byte, error) {
	targetWire, err := EncodeName(srv.Target)
	if err != nil {
		return nil, err
	}
	out := make([]byte, 6+len(targetWire))
	binary.BigEndian.PutUint16(out[0:2], srv.Priority)
	binary.BigEndian.PutUint16(out[2:4], srv.Weight)
	binary.BigEndian.PutUint16(out[4:6], srv.Port)
	copy(out[6:], targetWire)
	return out, nil
}

// EncodeMessage serializes a DNS Message into wire format.
func EncodeMessage(msg *Message) ([]byte, error) {
	if msg == nil {
		return nil, ErrMalformedRecord
	}
	buf := make([]byte, dnsHeaderSize, 512)
	binary.BigEndian.PutUint16(buf[0:2], msg.Header.ID)
	binary.BigEndian.PutUint16(buf[2:4], msg.Header.Flags)
	binary.BigEndian.PutUint16(buf[4:6], uint16(len(msg.Questions)))
	binary.BigEndian.PutUint16(buf[6:8], uint16(len(msg.Answers)))
	binary.BigEndian.PutUint16(buf[8:10], uint16(len(msg.Authorities)))
	binary.BigEndian.PutUint16(buf[10:12], uint16(len(msg.Additionals)))

	for _, q := range msg.Questions {
		nameWire, err := EncodeName(q.Name)
		if err != nil {
			return nil, err
		}
		buf = append(buf, nameWire...)
		buf = binary.BigEndian.AppendUint16(buf, q.Type)
		buf = binary.BigEndian.AppendUint16(buf, q.Class)
	}

	writeRR := func(rr ResourceRecord) error {
		nameWire, err := EncodeName(rr.Name)
		if err != nil {
			return err
		}
		rdata := rr.RData
		if len(rdata) == 0 {
			switch rr.Type {
			case TypePTR:
				rdata, err = EncodeName(rr.Target)
				if err != nil {
					return err
				}
			case TypeSRV:
				if rr.SRV == nil {
					return fmt.Errorf("%w: missing SRV payload", ErrMalformedRecord)
				}
				rdata, err = EncodeSRV(*rr.SRV)
				if err != nil {
					return err
				}
			case TypeTXT:
				rdata, err = EncodeTXT(rr.TXT)
				if err != nil {
					return err
				}
			case TypeA:
				if !rr.Addr.Is4() {
					return fmt.Errorf("%w: invalid A record address", ErrMalformedRecord)
				}
				a4 := rr.Addr.As4()
				rdata = a4[:]
			case TypeAAAA:
				if !rr.Addr.Is6() {
					return fmt.Errorf("%w: invalid AAAA record address", ErrMalformedRecord)
				}
				a16 := rr.Addr.As16()
				rdata = a16[:]
			}
		}
		if len(rdata) > 0xFFFF {
			return fmt.Errorf("%w: RDATA exceeds 65535 bytes", ErrMalformedRecord)
		}
		buf = append(buf, nameWire...)
		buf = binary.BigEndian.AppendUint16(buf, rr.Type)
		buf = binary.BigEndian.AppendUint16(buf, rr.Class)
		buf = binary.BigEndian.AppendUint32(buf, rr.TTL)
		buf = binary.BigEndian.AppendUint16(buf, uint16(len(rdata)))
		buf = append(buf, rdata...)
		return nil
	}

	for _, rr := range msg.Answers {
		if err := writeRR(rr); err != nil {
			return nil, err
		}
	}
	for _, rr := range msg.Authorities {
		if err := writeRR(rr); err != nil {
			return nil, err
		}
	}
	for _, rr := range msg.Additionals {
		if err := writeRR(rr); err != nil {
			return nil, err
		}
	}
	return buf, nil
}

// DecodeMessage parses a wire-format DNS/mDNS packet with strict bounds checks.
func DecodeMessage(pkt []byte) (*Message, error) {
	if len(pkt) < dnsHeaderSize {
		return nil, ErrPacketTooShort
	}
	hdr := Header{
		ID:      binary.BigEndian.Uint16(pkt[0:2]),
		Flags:   binary.BigEndian.Uint16(pkt[2:4]),
		QDCount: binary.BigEndian.Uint16(pkt[4:6]),
		ANCount: binary.BigEndian.Uint16(pkt[6:8]),
		NSCount: binary.BigEndian.Uint16(pkt[8:10]),
		ARCount: binary.BigEndian.Uint16(pkt[10:12]),
	}
	totalRecords := int(hdr.QDCount) + int(hdr.ANCount) + int(hdr.NSCount) + int(hdr.ARCount)
	if totalRecords > maxRecords {
		return nil, ErrRecordCountTooHigh
	}

	msg := &Message{
		Header:      hdr,
		Questions:   make([]Question, 0, hdr.QDCount),
		Answers:     make([]ResourceRecord, 0, hdr.ANCount),
		Authorities: make([]ResourceRecord, 0, hdr.NSCount),
		Additionals: make([]ResourceRecord, 0, hdr.ARCount),
	}

	pos := dnsHeaderSize
	for i := 0; i < int(hdr.QDCount); i++ {
		name, next, err := DecodeName(pkt, pos)
		if err != nil {
			return nil, err
		}
		if next+4 > len(pkt) {
			return nil, ErrPacketTooShort
		}
		q := Question{
			Name:  name,
			Type:  binary.BigEndian.Uint16(pkt[next : next+2]),
			Class: binary.BigEndian.Uint16(pkt[next+2 : next+4]),
		}
		msg.Questions = append(msg.Questions, q)
		pos = next + 4
	}

	decodeRRSection := func(count uint16) ([]ResourceRecord, error) {
		out := make([]ResourceRecord, 0, count)
		for i := 0; i < int(count); i++ {
			name, next, err := DecodeName(pkt, pos)
			if err != nil {
				return nil, err
			}
			if next+10 > len(pkt) {
				return nil, ErrPacketTooShort
			}
			rrType := binary.BigEndian.Uint16(pkt[next : next+2])
			rrClass := binary.BigEndian.Uint16(pkt[next+2 : next+4])
			ttl := binary.BigEndian.Uint32(pkt[next+4 : next+8])
			rdLen := int(binary.BigEndian.Uint16(pkt[next+8 : next+10]))
			rdataStart := next + 10
			rdataEnd := rdataStart + rdLen
			if rdataEnd > len(pkt) {
				return nil, ErrPacketTooShort
			}

			rdataCopy := make([]byte, rdLen)
			copy(rdataCopy, pkt[rdataStart:rdataEnd])
			rr := ResourceRecord{
				Name:  name,
				Type:  rrType,
				Class: rrClass,
				TTL:   ttl,
				RData: rdataCopy,
			}

			switch rrType {
			case TypePTR:
				target, consumed, err := DecodeName(pkt, rdataStart)
				if err != nil {
					return nil, err
				}
				if consumed != rdataEnd {
					return nil, fmt.Errorf("%w: trailing bytes in PTR RDATA", ErrMalformedRecord)
				}
				rr.Target = target
			case TypeSRV:
				if rdLen < 7 {
					return nil, fmt.Errorf("%w: SRV RDATA too short", ErrMalformedRecord)
				}
				target, consumed, err := DecodeName(pkt, rdataStart+6)
				if err != nil {
					return nil, err
				}
				if consumed != rdataEnd {
					return nil, fmt.Errorf("%w: trailing bytes in SRV RDATA", ErrMalformedRecord)
				}
				rr.SRV = &SRVData{
					Priority: binary.BigEndian.Uint16(pkt[rdataStart : rdataStart+2]),
					Weight:   binary.BigEndian.Uint16(pkt[rdataStart+2 : rdataStart+4]),
					Port:     binary.BigEndian.Uint16(pkt[rdataStart+4 : rdataStart+6]),
					Target:   target,
				}
			case TypeTXT:
				txt, err := DecodeTXT(rdataCopy)
				if err != nil {
					return nil, err
				}
				rr.TXT = txt
			case TypeA:
				if rdLen != 4 {
					return nil, fmt.Errorf("%w: A record length %d != 4", ErrMalformedRecord, rdLen)
				}
				var a4 [4]byte
				copy(a4[:], rdataCopy)
				rr.Addr = netip.AddrFrom4(a4)
			case TypeAAAA:
				if rdLen != 16 {
					return nil, fmt.Errorf("%w: AAAA record length %d != 16", ErrMalformedRecord, rdLen)
				}
				var a16 [16]byte
				copy(a16[:], rdataCopy)
				rr.Addr = netip.AddrFrom16(a16)
			}

			out = append(out, rr)
			pos = rdataEnd
		}
		return out, nil
	}

	var err error
	if msg.Answers, err = decodeRRSection(hdr.ANCount); err != nil {
		return nil, err
	}
	if msg.Authorities, err = decodeRRSection(hdr.NSCount); err != nil {
		return nil, err
	}
	if msg.Additionals, err = decodeRRSection(hdr.ARCount); err != nil {
		return nil, err
	}
	return msg, nil
}

// BuildQuery builds a standard mDNS PTR query for the given service (defaults to ServiceType).
func BuildQuery(service string) ([]byte, error) {
	if strings.TrimSpace(service) == "" {
		service = ServiceType
	}
	msg := &Message{
		Header: Header{
			ID:    0,
			Flags: 0,
		},
		Questions: []Question{
			{
				Name:  NormalizeName(service),
				Type:  TypePTR,
				Class: ClassIN,
			},
		},
	}
	return EncodeMessage(msg)
}

// LegacyUnicastMaxTTL is the maximum TTL (10s) for RFC 6762 §6.7 legacy unicast replies.
const LegacyUnicastMaxTTL uint32 = 10

// BuildAnnouncement encodes a Pen 2 Record into a DNS-SD mDNS response containing
// PTR, SRV, TXT, and A/AAAA records. Passing ttl == 0 produces a goodbye packet.
func BuildAnnouncement(rec Record, service string, ttl uint32) ([]byte, error) {
	return buildResponse(0, nil, rec, service, ttl, true)
}

// BuildLegacyUnicastReply encodes an RFC 6762 §6.7 legacy unicast response that echoes
// the query ID and question section (capped at MaxQuestionsPerPacket), clears cache-flush
// bits, and caps TTL at 10s.
func BuildLegacyUnicastReply(queryID uint16, questions []Question, rec Record, service string, ttl uint32) ([]byte, error) {
	if ttl == 0 || ttl > LegacyUnicastMaxTTL {
		ttl = LegacyUnicastMaxTTL
	}
	if len(questions) > MaxQuestionsPerPacket {
		questions = questions[:MaxQuestionsPerPacket]
	}
	return buildResponse(queryID, questions, rec, service, ttl, false)
}

func buildResponse(queryID uint16, questions []Question, rec Record, service string, ttl uint32, cacheFlush bool) ([]byte, error) {
	if strings.TrimSpace(service) == "" {
		service = ServiceType
	}
	svc := NormalizeName(service)
	instanceLabel := rec.Instance
	if strings.TrimSpace(instanceLabel) == "" {
		instanceLabel = rec.NodeID
	}
	if strings.TrimSpace(instanceLabel) == "" {
		return nil, fmt.Errorf("%w: record missing Instance and NodeID", ErrMalformedRecord)
	}
	fullInstance := FullInstanceName(instanceLabel, svc)

	hostName := NormalizeName(rec.HostName)
	if hostName == "." {
		hostName = NormalizeName(instanceLabel + ".local.")
	}

	txtEntries := recordToTXT(rec)
	rrClass := ClassIN
	if cacheFlush {
		rrClass = ClassCacheFlush
	}

	answers := []ResourceRecord{
		{
			Name:   svc,
			Type:   TypePTR,
			Class:  ClassIN,
			TTL:    ttl,
			Target: fullInstance,
		},
	}

	additionals := []ResourceRecord{
		{
			Name:  fullInstance,
			Type:  TypeSRV,
			Class: rrClass,
			TTL:   ttl,
			SRV: &SRVData{
				Priority: 0,
				Weight:   0,
				Port:     rec.Port,
				Target:   hostName,
			},
		},
		{
			Name:  fullInstance,
			Type:  TypeTXT,
			Class: rrClass,
			TTL:   ttl,
			TXT:   txtEntries,
		},
	}

	for _, addr := range rec.Addresses {
		if !addr.IsValid() {
			continue
		}
		unmapped := addr.Unmap()
		if unmapped.Is4() {
			additionals = append(additionals, ResourceRecord{
				Name:  hostName,
				Type:  TypeA,
				Class: rrClass,
				TTL:   ttl,
				Addr:  unmapped,
			})
		} else if unmapped.Is6() {
			additionals = append(additionals, ResourceRecord{
				Name:  hostName,
				Type:  TypeAAAA,
				Class: rrClass,
				TTL:   ttl,
				Addr:  unmapped,
			})
		}
	}

	var echoedQuestions []Question
	if len(questions) > 0 {
		if len(questions) > MaxQuestionsPerPacket {
			questions = questions[:MaxQuestionsPerPacket]
		}
		echoedQuestions = make([]Question, len(questions))
		for i, q := range questions {
			echoedQuestions[i] = Question{
				Name:  NormalizeName(q.Name),
				Type:  q.Type,
				Class: q.Class & 0x7FFF,
			}
		}
	}

	msg := &Message{
		Header: Header{
			ID:    queryID,
			Flags: FlagResponse | FlagAuth,
		},
		Questions:   echoedQuestions,
		Answers:     answers,
		Additionals: additionals,
	}
	return EncodeMessage(msg)
}

// BuildGoodbye builds a TTL=0 announcement packet signaling peer departure (RFC 6762 §10.1).
func BuildGoodbye(rec Record, service string) ([]byte, error) {
	return BuildAnnouncement(rec, service, 0)
}

func recordToTXT(rec Record) []string {
	kv := make(map[string]string, len(rec.TXT)+4)
	for k, v := range rec.TXT {
		if k != "" {
			kv[k] = v
		}
	}
	if rec.NodeID != "" {
		kv["node"] = rec.NodeID
	}
	if rec.MeshID != "" {
		kv["mesh"] = rec.MeshID
	}
	if rec.Version != "" {
		kv["ver"] = rec.Version
	}
	if len(rec.Caps) > 0 {
		kv["caps"] = strings.Join(rec.Caps, ",")
	}
	keys := make([]string, 0, len(kv))
	for k := range kv {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	out := make([]string, 0, len(keys))
	for _, k := range keys {
		out = append(out, k+"="+kv[k])
	}
	return out
}
