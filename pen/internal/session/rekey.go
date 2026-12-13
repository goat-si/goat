package session

import (
	"encoding/json"
	"sync/atomic"
)

// NegotiatedRekeyInterval is the only rekey interval a peer may offer (2^16 records).
// Any other value in the handshake JSON closes 4400. A missing field keeps RekeyInterval (2^20).
const NegotiatedRekeyInterval = 1 << 16

// rekeyOf reads the optional rekey member of one handshake JSON line.
func rekeyOf(line []byte) (interval uint64, reject bool) {
	body := line
	if n := len(body); n > 0 && body[n-1] == 10 {
		body = body[:n-1]
	}
	var raw map[string]json.RawMessage
	if json.Unmarshal(body, &raw) != nil {
		return 0, true
	}
	b, ok := raw["rekey"]
	if !ok {
		return RekeyInterval, false
	}
	if string(b) != "65536" {
		return 0, true
	}
	return NegotiatedRekeyInterval, false
}

func (s *Secure) rekeyEvery() uint64 {
	n := s.rekeyInterval
	if n == 0 {
		return RekeyInterval
	}
	return n
}

func (s *Secure) notePlaintext(out bool, n int) {
	if out {
		s.usage.txB.Add(uint64(n))
		s.usage.txP.Add(1)
		return
	}
	s.usage.rxB.Add(uint64(n))
	s.usage.rxP.Add(1)
}

// Usage is one session's record counts. Bytes are plaintext lengths.
type Usage struct {
	TxBytes, RxBytes, TxPackets, RxPackets uint64
}

// SnapshotUsage reads the counters. They stay after close so the last read is the flushed total.
func (s *Secure) SnapshotUsage() Usage {
	return Usage{
		TxBytes: s.usage.txB.Load(), RxBytes: s.usage.rxB.Load(),
		TxPackets: s.usage.txP.Load(), RxPackets: s.usage.rxP.Load(),
	}
}

type usageCounters struct {
	txB, rxB, txP, rxP atomic.Uint64
}
