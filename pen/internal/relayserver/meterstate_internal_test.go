package relayserver

import (
	"bytes"
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// snapshot is what WriteMeter streams now.
func snapshot(t *testing.T, s *Server) []byte {
	t.Helper()
	var b bytes.Buffer
	if err := s.WriteMeter(&b); err != nil {
		t.Fatal(err)
	}
	return b.Bytes()
}

// A restarted relay that restores the snapshot keeps an account past its cap past it, and keeps
// what its control allowance has left (owner 2026-11-30: a restart must not reset counts).
func TestARestoredRelayKeepsTheCapAndTheControlAllowance(t *testing.T) {
	lv, clk := meterLive(t, 100)
	id := newID(t)
	n := lv.uplink(id, true)
	lv.answered(t, n, false, 100)
	lv.answered(t, n, true, 3000)
	if !lv.s.TakeMeterChange() {
		t.Fatal("charges did not mark the meter changed")
	}
	if lv.s.TakeMeterChange() {
		t.Fatal("the change mark survived being taken")
	}
	b := snapshot(t, lv.s)
	before := usage(t, lv.s, n)
	if before.Used != 100 || before.ControlFree != 3000 || before.ControlOver != 0 {
		t.Fatalf("usage before snapshot = %+v, want Used=100 ControlFree=3000 ControlOver=0", before)
	}

	next, nclk := meterLive(t, 100)
	nclk.Add(clk.Now().Sub(nclk.Now()))
	if err := next.s.RestoreMeter(b); err != nil {
		t.Fatal(err)
	}
	if got, ok := next.s.Usage(id.NodeID()); !ok || got != before {
		t.Fatalf("restored usage %+v (%v), want %+v", got, ok, before)
	}
	n = next.uplink(id, true)
	if got := readClose(t, next.dialChannel(t, n, false)); got != int(wire.CodeOverCap) {
		t.Fatalf("after a restart a metered session past the cap closed %d, want %d", got, wire.CodeOverCap)
	}
	// 1000 of the 4000-byte allowance is left (a refilled one would hold 4000): those go free, and
	// with the cap reached the next control byte ends the session.
	c, sid := next.answered(t, n, true, 1000)
	if got := usage(t, next.s, n); got.ControlFree != before.ControlFree+1000 || got.ControlOver != 0 {
		t.Fatalf("usage %+v after 1000 control bytes, want them all free", got)
	}
	n.data(t, sid, 1)
	if got := readClose(t, c); got != int(wire.CodeOverCap) {
		t.Fatalf("control past the restored allowance and the cap closed %d, want %d", got, wire.CodeOverCap)
	}
}

// restoring is a metering relay whose clock reads 2026-11-30 12:00 UTC.
func restoring() *Server {
	s := New(DefaultLimits())
	s.Meter = Meter{Cap: 100, ControlRate: 1000, ControlBurst: 4000}
	s.traffic.now = func() time.Time { return time.Date(2026, 11, 30, 12, 0, 0, 0, time.UTC) }
	return s
}

// A snapshot the relay cannot read whole, or whose values it could not have counted, is refused:
// a damaged file never zeroes the counts or lifts the cap (review P3: a huge allowance or a count
// near a wrap would).
func TestRestoreRefusesADamagedSnapshot(t *testing.T) {
	id := newID(t).NodeID()
	const today = 20787 // 2026-11-30 UTC
	acct := func(fields string) string {
		return fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":"2026-11","day":%d%s}]}`, id, today, fields)
	}
	for name, b := range map[string]string{
		"not JSON":           `{"v":2,"accounts":`,
		"version 1":          `{"v":1,"accounts":[]}`,
		"bad id":             strings.Replace(acct(""), id, "x", 1),
		"bad month":          strings.Replace(acct(""), "2026-11", "2026-13", 1),
		"month after now":    strings.Replace(acct(""), "2026-11", "2027-01", 1),
		"day after now":      strings.Replace(acct(""), fmt.Sprint(today), fmt.Sprint(today+2), 1),
		"negative allowance": acct(`,"tokens":-1`),
		"count near a wrap":  acct(`,"used":9223372036854775807`),
		"listed twice": fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":"2026-11","day":%d},{"id":%q,"month":"2026-11","day":%d}]}`,
			id, today, id, today),
	} {
		if err := restoring().RestoreMeter([]byte(b)); err == nil {
			t.Fatalf("%s: restored", name)
		}
	}
	s := restoring()
	if err := s.RestoreMeter([]byte(acct(`,"used":5,"tokens":4000,"refilledMs":1`))); err != nil {
		t.Fatal(err)
	}
	if err := s.RestoreMeter([]byte(`{"v":2,"accounts":[]}`)); err == nil || !strings.Contains(err.Error(), "after") {
		t.Fatalf("a second restore over live counts: %v", err)
	}
}

// Review P2/P3 on d012183ef: a burst lowered since the save caps the restored allowance instead of
// stopping the relay, and a clock a little behind the save (across midnight) still restores.
func TestRestoreCapsTheAllowanceAndToleratesAClockSlightlyBehind(t *testing.T) {
	id := newID(t).NodeID()
	s := restoring() // burst 4000
	b := fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":"2026-12","day":20788,"used":9,"tokens":9000}]}`, id)
	if err := s.RestoreMeter([]byte(b)); err != nil {
		t.Fatal(err)
	}
	if a := s.accounts[nodeBillingKey(id)]; a == nil || a.tokens != 4000 {
		t.Fatalf("restored allowance %v, want it capped at the burst 4000", a)
	}
	if u, _ := s.Usage(id); u.Used != 9 || u.Month != "2026-12" {
		t.Fatalf("usage %+v under a clock a day behind, want the saved month kept", u)
	}
}

// A clock set back across a month boundary keeps the month's count: counts roll only forward.
func TestAClockSetBackNeverResetsTheCap(t *testing.T) {
	lv, clk := meterLive(t, 1000)
	clk.Add(12*time.Hour + 30*time.Minute) // 2026-12-01 00:30 UTC
	n := lv.uplink(newID(t), true)
	lv.answered(t, n, false, 100)
	clk.Add(-time.Hour) // back into November
	if u := usage(t, lv.s, n); u.Used != 100 || u.Month != "2026-12" || u.FromNode != 100 {
		t.Fatalf("usage %+v after the clock went back, want December's 100 kept", u)
	}
}

// A refill time after now (a damaged file, or a clock set back) starts refilling from now, so the
// allowance is not frozen.
func TestARestoredRefillTimeAfterNowStartsFromNow(t *testing.T) {
	s := restoring()
	id := newID(t).NodeID()
	future := time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC).UnixMilli()
	b := fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":"2026-11","day":20787,"used":1,"tokens":0,"refilledMs":%d}]}`, id, future)
	if err := s.RestoreMeter([]byte(b)); err != nil {
		t.Fatal(err)
	}
	a := s.accounts[nodeBillingKey(id)]
	if a == nil || !a.refilled.Equal(s.traffic.clock()) {
		t.Fatalf("refill time %v, want now", a)
	}
}

func TestRestoreMeterAcceptsNamespacedAndLegacyKeysWithoutCollision(t *testing.T) {
	id := newID(t).NodeID()
	const today = 20787
	s := restoring()
	// Same raw string under "acct:" and "node:" must coexist without colliding.
	b := fmt.Sprintf(`{"v":2,"accounts":[`+
		`{"id":"acct:%s","month":"2026-11","day":%d,"used":77,"tokens":4000},`+
		`{"id":"node:%s","month":"2026-11","day":%d,"used":33,"tokens":4000},`+
		`{"id":"acct:a","month":"2026-11","day":%d,"used":5,"tokens":4000}`+
		`]}`, id, today, id, today, today)
	if err := s.RestoreMeter([]byte(b)); err != nil {
		t.Fatalf("RestoreMeter namespaced: %v", err)
	}
	if u, ok := s.Usage("acct:" + id); !ok || u.Used != 77 {
		t.Fatalf("acct usage = %+v (%v), want 77", u, ok)
	}
	if u, ok := s.Usage("node:" + id); !ok || u.Used != 33 {
		t.Fatalf("node usage = %+v (%v), want 33", u, ok)
	}
	if u, ok := s.Usage("acct:a"); !ok || u.Used != 5 {
		t.Fatalf("1-char acct usage = %+v (%v), want 5", u, ok)
	}
	// Duplicate after legacy normalization ("node:<id>" + "<id>") must be rejected.
	dup := fmt.Sprintf(`{"v":2,"accounts":[{"id":"node:%s","month":"2026-11","day":%d,"used":1},{"id":%q,"month":"2026-11","day":%d,"used":2}]}`, id, today, id, today)
	if err := restoring().RestoreMeter([]byte(dup)); err == nil {
		t.Fatal("duplicate legacy + namespaced node id was accepted")
	}
	// Invalid prefixed ids rejected.
	for _, badID := range []string{"acct:-bad", "acct:bad@id", "node:notanodeid", "acct:bad..id"} {
		bad := fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":"2026-11","day":%d,"used":1}]}`, badID, today)
		if err := restoring().RestoreMeter([]byte(bad)); err == nil {
			t.Fatalf("bad prefixed id %q was accepted", badID)
		}
	}
}

func TestMeterStateRoundTripsNodeIDAndNonNodeAccountIDs(t *testing.T) {
	nodeID := newID(t).NodeID()
	const today = 20787 // 2026-11-30 UTC
	type testCase struct {
		inputID string
		wantKey string
	}
	validCases := []testCase{
		{inputID: nodeID, wantKey: nodeBillingKey(nodeID)},
		{inputID: "acct_01HZX9A2BC", wantKey: accountBillingKey("acct_01HZX9A2BC")},
		{inputID: "google:109876543210987654321", wantKey: accountBillingKey("google:109876543210987654321")},
		{inputID: "550e8400-e29b-41d4-a716-446655440000", wantKey: accountBillingKey("550e8400-e29b-41d4-a716-446655440000")},
		{inputID: "1001", wantKey: accountBillingKey("1001")},
		{inputID: "acct:a", wantKey: "acct:a"},
		{inputID: "acct:provider.user-01_a:sub", wantKey: "acct:provider.user-01_a:sub"},
	}

	first := restoring()
	nowMs := first.traffic.clock().UnixMilli()
	var entries []string
	for i, tc := range validCases {
		entries = append(entries, fmt.Sprintf(
			`{"id":%q,"month":"2026-11","day":%d,"used":%d,"toNode":%d,"fromNode":%d,"controlFree":%d,"controlOver":0,"tokens":%d,"refilledMs":%d}`,
			tc.inputID, today, 10+i, 4+i, 6, 100+i, 3000-i*10, nowMs,
		))
	}
	raw := `{"v":2,"accounts":[` + strings.Join(entries, ",") + `]}`

	if err := first.RestoreMeter([]byte(raw)); err != nil {
		t.Fatalf("RestoreMeter with mixed nodeId and accountId failed: %v", err)
	}
	for i, tc := range validCases {
		u, ok := first.Usage(tc.inputID)
		if !ok || u.Used != uint64(10+i) || u.Month != "2026-11" {
			t.Fatalf("first Usage(%q) = %+v (%v), want used=%d", tc.inputID, u, ok, 10+i)
		}
		uk, okk := first.Usage(tc.wantKey)
		if !okk || uk != u {
			t.Fatalf("first Usage(%q) = %+v (%v), want %+v", tc.wantKey, uk, okk, u)
		}
	}

	// WriteMeter -> RestoreMeter round-trip into a fresh server normalizes to canonical prefixed keys.
	saved := snapshot(t, first)
	for _, tc := range validCases {
		if !strings.Contains(string(saved), fmt.Sprintf(`"id":%q`, tc.wantKey)) {
			t.Fatalf("saved snapshot missing canonical key %q: %s", tc.wantKey, string(saved))
		}
	}
	second := restoring()
	if err := second.RestoreMeter(saved); err != nil {
		t.Fatalf("round-trip RestoreMeter failed: %v", err)
	}
	for i, tc := range validCases {
		u1, ok1 := first.Usage(tc.inputID)
		u2, ok2 := second.Usage(tc.inputID)
		if !ok1 || !ok2 || u1 != u2 {
			t.Fatalf("round-trip Usage(%q): got %+v (%v), want %+v (%v)", tc.inputID, u2, ok2, u1, ok1)
		}
		if second.accounts[tc.wantKey] == nil || second.accounts[tc.wantKey].tokens != float64(3000-i*10) {
			t.Fatalf("round-trip tokens(%q) = %v, want %v", tc.wantKey, second.accounts[tc.wantKey], float64(3000-i*10))
		}
	}

	// Reject malformed, empty, short legacy, disallowed chars (e.g. email @/+), path traversal, and overlong IDs.
	for _, badID := range []string{
		"",
		"x",
		"ab",
		"   ",
		"alice+pen@example.com",
		"acct:alice+pen@example.com",
		"acct with space",
		"acct\t123",
		"acct\n123",
		"acct\x00123",
		"acct\x1b[31m",
		"../etc/passwd",
		"acct..bad",
		"acct:acct..bad",
		"acct/sub",
		"-leading-dash",
		".leading-dot",
		"_leading-underscore",
		"acct_unicode_\u00e9",
		strings.Repeat("a", 129),
		"acct:" + strings.Repeat("a", 129),
	} {
		b := fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":"2026-11","day":%d,"used":1,"tokens":1000}]}`, badID, today)
		if err := restoring().RestoreMeter([]byte(b)); err == nil {
			t.Fatalf("RestoreMeter accepted malformed id %q", badID)
		}
	}
}
