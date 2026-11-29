package relayserver

import (
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// A restarted relay that restores the snapshot keeps an account past its cap past it, and keeps
// what its control allowance has left (owner 2026-11-30: a restart must not reset counts).
func TestARestoredRelayKeepsTheCapAndTheControlAllowance(t *testing.T) {
	lv, clk := meterLive(t, 100)
	id := newID(t)
	n := lv.uplink(id, true)
	lv.answered(t, n, false, 100)
	lv.answered(t, n, true, 3000)
	b, changed, err := lv.s.MeterSnapshot()
	if err != nil || !changed {
		t.Fatalf("snapshot: changed %v, %v", changed, err)
	}
	if _, again, _ := lv.s.MeterSnapshot(); again {
		t.Fatal("a second snapshot with nothing charged in between reports a change")
	}
	before := usage(t, lv.s, n)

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

// A snapshot the relay cannot read whole is refused, so a damaged file never zeroes the counts.
func TestRestoreRefusesADamagedSnapshot(t *testing.T) {
	id := newID(t).NodeID()
	good := `{"month":"2026-11","day":20787,"used":5,"tokens":1,"refilledMs":1}`
	for name, b := range map[string]string{
		"not JSON":      `{"v":1,"accounts":`,
		"other version": `{"v":2,"accounts":{}}`,
		"bad node id":   `{"v":1,"accounts":{"x":` + good + `}}`,
		"bad month":     `{"v":1,"accounts":{"` + id + `":{"month":"2026-13","used":5}}}`,
		"bad allowance": `{"v":1,"accounts":{"` + id + `":{"month":"2026-11","tokens":-1}}}`,
	} {
		s := New(DefaultLimits())
		s.Meter = Meter{Cap: 100}
		if err := s.RestoreMeter([]byte(b)); err == nil {
			t.Fatalf("%s: restored", name)
		}
	}
	s := New(DefaultLimits())
	s.Meter = Meter{Cap: 100}
	if err := s.RestoreMeter([]byte(`{"v":1,"accounts":{"` + id + `":` + good + `}}`)); err != nil {
		t.Fatal(err)
	}
	if err := s.RestoreMeter([]byte(`{"v":1,"accounts":{}}`)); err == nil || !strings.Contains(err.Error(), "after") {
		t.Fatalf("a second restore over live counts: %v", err)
	}
}
