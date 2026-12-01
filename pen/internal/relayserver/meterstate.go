package relayserver

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// Meter persistence: a relay that meters saves its accounts so a restart resets neither the
// month's bytes nor the control allowance (contract "Relay metering"; owner 2026-11-30: counts
// persist before metering is ever on by default). The relay package writes and reads the
// snapshot; goat2-pen relay serve --meter-state keeps it in a file.

// meterStateVersion is the snapshot's "v". Version 2 lists accounts in an array, streamed.
const meterStateVersion = 2

// maxCount bounds a restored byte count: far above any month of traffic, far below a wrap.
const maxCount = 1 << 62

type meterState struct {
	V        int            `json:"v"`
	Accounts []accountState `json:"accounts"`
}

// accountState is one account as saved: its month and day counts and its control allowance.
type accountState struct {
	ID          string  `json:"id"`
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

// TakeMeterChange reports whether any account was charged since the last call, and clears the
// mark; MarkMeterChanged sets it again (after a save that failed).
func (s *Server) TakeMeterChange() bool { return s.meterDirty.Swap(false) }

// MarkMeterChanged marks the meter as changed.
func (s *Server) MarkMeterChanged() { s.meterDirty.Store(true) }

// WriteMeter streams the accounts that would lose something if forgotten to w as JSON. It holds
// the meter's lock only to copy the account pointers, then reads each account under its own lock,
// so admissions and room teardown never wait for the encoding or for w.
func (s *Server) WriteMeter(w io.Writer) error {
	type entry struct {
		id string
		a  *account
	}
	s.meterMu.Lock()
	all := make([]entry, 0, len(s.accounts))
	for id, a := range s.accounts {
		all = append(all, entry{id, a})
	}
	s.meterMu.Unlock()
	now := s.traffic.clock()
	bw := bufio.NewWriterSize(w, 64<<10)
	fmt.Fprintf(bw, "{\"v\":%d,\"accounts\":[", meterStateVersion)
	first := true
	for _, e := range all {
		a := e.a
		if a.idle(now, s.Meter) {
			continue
		}
		a.mu.Lock()
		u := a.usage
		st := accountState{ID: e.id, Month: u.Month, Day: a.day, Used: u.Used, ToNode: u.ToNode, FromNode: u.FromNode,
			ControlFree: u.ControlFree, ControlOver: u.ControlOver, Tokens: a.tokens, RefilledMs: a.refilled.UnixMilli()}
		a.mu.Unlock()
		b, err := json.Marshal(st)
		if err != nil {
			return err
		}
		if !first {
			bw.WriteByte(',')
		}
		first = false
		bw.Write(b)
	}
	bw.WriteString("]}\n")
	return bw.Flush()
}

// RestoreMeter loads a snapshot WriteMeter wrote. Set Meter first and call it before the relay
// serves. It refuses a snapshot it cannot read whole or whose values could not have been counted
// (a month or day more than a day after now, a negative allowance, a count near a wrap), so a
// damaged file never starts the relay with counts silently at zero or a cap that no longer holds.
// An allowance above the burst is cut to it, and a refill time after now starts from now.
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
	now := s.traffic.clock()
	_, burst := (&account{}).refillLocked(now, s.Meter)
	// A clock that moved back a little since the save (across midnight, say) must not stop the
	// relay: a month or day up to a day after now is kept as saved, and rolls only forward.
	skewed := now.Add(24 * time.Hour)
	accounts := make(map[string]*account, len(st.Accounts))
	for _, a := range st.Accounts {
		id := a.ID
		bad := func(what string) error { return fmt.Errorf("meter state: account %q: %s", id, what) }
		key, ok := parseMeterAccountKey(id)
		if !ok {
			return bad("bad id")
		}
		if accounts[key] != nil {
			return bad("listed twice")
		}
		var y, m int
		if n, err := fmt.Sscanf(a.Month, "%04d-%02d", &y, &m); err != nil || n != 2 || m < 1 || m > 12 ||
			fmt.Sprintf("%04d-%02d", y, m) != a.Month {
			return bad("bad month")
		}
		month := y*12 + m - 1
		if month > monthOf(skewed) || a.Day < 0 || a.Day > skewed.Unix()/86400 {
			return bad("month or day after now")
		}
		if math.IsNaN(a.Tokens) || a.Tokens < 0 {
			return bad("negative control allowance")
		}
		for _, c := range []uint64{a.Used, a.ToNode, a.FromNode, a.ControlFree, a.ControlOver} {
			if c > maxCount {
				return bad("count out of range")
			}
		}
		// An operator may have lowered --control-burst-mib since the save: keep at most the burst.
		acct := &account{month: month, day: a.Day, tokens: min(a.Tokens, burst),
			usage: Usage{Month: a.Month, Used: a.Used, ToNode: a.ToNode, FromNode: a.FromNode, ControlFree: a.ControlFree, ControlOver: a.ControlOver}}
		if a.RefilledMs != 0 {
			// A refill time after now would never let the allowance refill: start it from now.
			acct.refilled = time.UnixMilli(min(a.RefilledMs, now.UnixMilli()))
		}
		accounts[key] = acct
	}
	s.meterMu.Lock()
	defer s.meterMu.Unlock()
	if len(s.accounts) != 0 {
		return errors.New("meter state: restore after the relay started counting")
	}
	s.accounts = accounts
	return nil
}

// parseMeterAccountKey validates and normalizes a persisted billing key:
//   - "acct:<validAccountID>" -> "acct:<validAccountID>"
//   - "node:<validNodeID>" -> "node:<validNodeID>"
//   - legacy unprefixed "<validNodeID>" -> "node:<validNodeID>"
//   - legacy unprefixed "<validAccountID>" (len >= 3) -> "acct:<validAccountID>"
func parseMeterAccountKey(id string) (string, bool) {
	if rest, ok := strings.CutPrefix(id, acctKeyPrefix); ok {
		if ValidAccountID(rest) {
			return accountBillingKey(rest), true
		}
		return "", false
	}
	if rest, ok := strings.CutPrefix(id, nodeKeyPrefix); ok {
		if ident.ValidNodeID(rest) {
			return nodeBillingKey(rest), true
		}
		return "", false
	}
	if ident.ValidNodeID(id) {
		return nodeBillingKey(id), true
	}
	if len(id) >= 3 && ValidAccountID(id) {
		return accountBillingKey(id), true
	}
	return "", false
}
