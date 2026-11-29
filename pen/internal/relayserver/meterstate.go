package relayserver

import (
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// Meter persistence: a relay that meters saves its accounts so a restart resets neither the
// month's bytes nor the control allowance (contract "Relay metering"; owner 2026-11-30: counts
// persist before metering is ever on by default). The relay package only builds and reads the
// snapshot; goat2-pen relay serve --meter-state writes it to a file.

// meterStateVersion is the snapshot's "v".
const meterStateVersion = 1

type meterState struct {
	V        int                     `json:"v"`
	Accounts map[string]accountState `json:"accounts"`
}

// accountState is one account as saved: its month and day counts and its control allowance.
type accountState struct {
	Month       string  `json:"month"`
	Day         int64   `json:"day"` // UTC days since the Unix epoch
	Used        uint64  `json:"used"`
	ToNode      uint64  `json:"toNode"`
	FromNode    uint64  `json:"fromNode"`
	ControlFree uint64  `json:"controlFree"`
	ControlOver uint64  `json:"controlOver"`
	Tokens      float64 `json:"tokens"`
	RefilledMs  int64   `json:"refilledMs"`
}

// MeterSnapshot is the accounts that would lose something if forgotten, as JSON, and whether
// any account was charged since the last snapshot (changed is false and b nil when metering is
// off). It takes the meter's locks briefly and never a room's.
func (s *Server) MeterSnapshot() (b []byte, changed bool, err error) {
	if !s.metering() {
		return nil, false, nil
	}
	changed = s.meterDirty.Swap(false)
	now := s.traffic.clock()
	st := meterState{V: meterStateVersion, Accounts: map[string]accountState{}}
	s.meterMu.Lock()
	for id, a := range s.accounts {
		if a.idle(now, s.Meter) {
			continue
		}
		a.mu.Lock()
		u := a.usage
		st.Accounts[id] = accountState{Month: u.Month, Day: a.day, Used: u.Used, ToNode: u.ToNode, FromNode: u.FromNode,
			ControlFree: u.ControlFree, ControlOver: u.ControlOver, Tokens: a.tokens, RefilledMs: a.refilled.UnixMilli()}
		a.mu.Unlock()
	}
	s.meterMu.Unlock()
	b, err = json.Marshal(st)
	if err != nil {
		// Put the mark back so the next snapshot is not skipped.
		s.meterDirty.Store(changed || s.meterDirty.Load())
	}
	return b, changed, err
}

// RestoreMeter loads a MeterSnapshot. Call it before the relay serves; it refuses a snapshot it
// cannot read whole, so a damaged file never starts the relay with counts silently at zero.
func (s *Server) RestoreMeter(b []byte) error {
	var st meterState
	if err := json.Unmarshal(b, &st); err != nil {
		return fmt.Errorf("meter state: %w", err)
	}
	if st.V != meterStateVersion {
		return fmt.Errorf("meter state: version %d, want %d", st.V, meterStateVersion)
	}
	if len(st.Accounts) > MaxAccounts {
		return fmt.Errorf("meter state: %d accounts, more than %d", len(st.Accounts), MaxAccounts)
	}
	accounts := make(map[string]*account, len(st.Accounts))
	for id, a := range st.Accounts {
		var y, m int
		if !ident.ValidNodeID(id) {
			return fmt.Errorf("meter state: bad account %q", id)
		}
		if n, err := fmt.Sscanf(a.Month, "%04d-%02d", &y, &m); err != nil || n != 2 || m < 1 || m > 12 ||
			fmt.Sprintf("%04d-%02d", y, m) != a.Month {
			return fmt.Errorf("meter state: account %s: bad month %q", id, a.Month)
		}
		if a.Tokens < 0 || math.IsNaN(a.Tokens) || math.IsInf(a.Tokens, 0) || a.Day < 0 {
			return errors.New("meter state: account " + id + ": bad allowance or day")
		}
		acct := &account{month: y*12 + m - 1, day: a.Day, tokens: a.Tokens,
			usage: Usage{Month: a.Month, Used: a.Used, ToNode: a.ToNode, FromNode: a.FromNode, ControlFree: a.ControlFree, ControlOver: a.ControlOver}}
		if a.RefilledMs != 0 {
			acct.refilled = time.UnixMilli(a.RefilledMs)
		}
		accounts[id] = acct
	}
	s.meterMu.Lock()
	defer s.meterMu.Unlock()
	if len(s.accounts) != 0 {
		return errors.New("meter state: restore after the relay started counting")
	}
	s.accounts = accounts
	return nil
}
