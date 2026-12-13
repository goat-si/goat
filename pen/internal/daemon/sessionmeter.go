package daemon

import (
	"encoding/hex"
	"sync"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

// SessionMeter is one Pen session's plaintext counters, flushed when the session closes.
type SessionMeter struct {
	AccountID string `json:"account_id"`
	PeerID    string `json:"peer_id"`
	SessionID string `json:"session_id"`
	TxBytes   uint64 `json:"tx_bytes"`
	RxBytes   uint64 `json:"rx_bytes"`
	TxPackets uint64 `json:"tx_packets"`
	RxPackets uint64 `json:"rx_packets"`
	Closed    bool   `json:"closed,omitempty"`
}

type meterBook struct {
	mu   sync.Mutex
	live map[*session.Secure]SessionMeter
	done []SessionMeter
}

func (d *Daemon) trackSession(sec *session.Secure) func() {
	if sec == nil {
		return func() {}
	}
	label := SessionMeter{SessionID: hex.EncodeToString(sec.HandshakeHash)}
	if v := d.view(); v != nil {
		if v.Account != nil {
			label.AccountID = v.Account.Sub
		}
		if m, ok := v.MemberByNoise(sec.RemoteStatic); ok {
			label.PeerID = m.NodeID
		}
	}
	if label.PeerID == "" && len(sec.RemoteStatic) > 0 {
		label.PeerID = ident.B64.EncodeToString(sec.RemoteStatic)
	}
	d.meters.mu.Lock()
	if d.meters.live == nil {
		d.meters.live = map[*session.Secure]SessionMeter{}
	}
	d.meters.live[sec] = label
	d.meters.mu.Unlock()
	return func() { d.flushSession(sec) }
}

func (d *Daemon) flushSession(sec *session.Secure) {
	u := sec.SnapshotUsage()
	d.meters.mu.Lock()
	defer d.meters.mu.Unlock()
	label, ok := d.meters.live[sec]
	if !ok {
		return
	}
	delete(d.meters.live, sec)
	label.TxBytes, label.RxBytes = u.TxBytes, u.RxBytes
	label.TxPackets, label.RxPackets = u.TxPackets, u.RxPackets
	label.Closed = true
	d.meters.done = append(d.meters.done, label)
	if len(d.meters.done) > 64 {
		d.meters.done = d.meters.done[len(d.meters.done)-64:]
	}
}

func (d *Daemon) sessionMeters() []SessionMeter {
	d.meters.mu.Lock()
	defer d.meters.mu.Unlock()
	out := make([]SessionMeter, 0, len(d.meters.live)+len(d.meters.done))
	for sec, label := range d.meters.live {
		u := sec.SnapshotUsage()
		label.TxBytes, label.RxBytes = u.TxBytes, u.RxBytes
		label.TxPackets, label.RxPackets = u.TxPackets, u.RxPackets
		out = append(out, label)
	}
	out = append(out, d.meters.done...)
	if len(out) == 0 {
		return nil
	}
	return out
}
