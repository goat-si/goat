package penbridge

import (
	"errors"
	"fmt"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/mobile"
)

type fakeCloseErr struct {
	code int
	msg  string
}

func (e fakeCloseErr) Error() string  { return e.msg }
func (e fakeCloseErr) CloseCode() int { return e.code }

// pen/mobile reports 4401 refusals and 4430 relay cap exhaustion with structured close codes and text; the bridge
// marks them with RefusedCode / OverCapCode so Swift and Kotlin can reject with those codes while preserving the
// underlying close code and error chain.
func TestRefusedOpenCarriesCode(t *testing.T) {
	mobileRefusal := errors.New("the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed")
	got := classifyOpen(mobileRefusal)
	if !strings.HasPrefix(got.Error(), RefusedCode+": ") || !errors.Is(got, mobileRefusal) || CloseCodeOf(got) != 4401 {
		t.Fatalf("refusal = %q (code=%d), want %s prefix wrapping the original with code 4401", got, CloseCodeOf(got), RefusedCode)
	}
	for _, other := range []error{errors.New("the node is offline (4404)"), errors.New("dial: refused this phone (4401) later in text")} {
		if got := classifyOpen(other); got != other {
			t.Fatalf("classifyOpen(%q) = %q, want unchanged", other, got)
		}
	}
	if classifyOpen(nil) != nil {
		t.Fatal("classifyOpen(nil) is not nil")
	}
}

// A node out of phone slots answers 4429 (contract "Phone slots", v1.6): the bridge passes it through unrefused, so JS
// sees ERR_PEN_OPEN and keeps the machine (penPairing marks only ERR_PEN_REFUSED as no longer listed).
func TestABusyOpenIsNotARefusal(t *testing.T) {
	busy := fmt.Errorf("dial: %w", fakeCloseErr{code: 4429, msg: "the node is busy (4429): every session slot of this phone is in use; try again"})
	got := classifyOpen(busy)
	if strings.HasPrefix(got.Error(), RefusedCode) || strings.HasPrefix(got.Error(), OverCapCode) || CloseCodeOf(got) != 4429 {
		t.Fatalf("classifyOpen(4429) = %q (code=%d), want it unrefused with code 4429", got, CloseCodeOf(got))
	}
	if mobile.CloseCodeBusy != 4429 || !strings.HasPrefix(mobile.ErrNodeBusy.Error(), "mobile: node is busy (4429)") {
		t.Fatalf("pen/mobile busy code %d, sentinel %q", mobile.CloseCodeBusy, mobile.ErrNodeBusy)
	}
}

func TestOverCapOpenCarriesCode(t *testing.T) {
	cases := []struct {
		name string
		err  error
	}{
		{
			name: "prefixed OverCapError message without double prefix",
			err:  errors.New("ERR_PEN_OVER_CAP: relay metered allowance reached (4430): reconnect after backoff or use a control session"),
		},
		{
			name: "sentinel ErrRelayOverCap",
			err:  fmt.Errorf("wrapped: %w", mobile.ErrRelayOverCap),
		},
		{
			name: "typed close code 4430",
			err:  fakeCloseErr{code: 4430, msg: "relay closed 4430"},
		},
		{
			name: "explained 4430 text",
			err:  errors.New("the account monthly metered relay cap is reached (4430): metered sessions are blocked while the control channel stays available"),
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := classifyOpen(tc.err)
			if !strings.HasPrefix(got.Error(), OverCapCode+": ") {
				t.Fatalf("classifyOpen = %q, want prefix %q", got.Error(), OverCapCode+": ")
			}
			if strings.HasPrefix(got.Error(), OverCapCode+": "+OverCapCode+": ") {
				t.Fatalf("classifyOpen double-prefixed error: %q", got.Error())
			}
			if !errors.Is(got, tc.err) {
				t.Fatalf("classifyOpen did not wrap original error")
			}
			if CloseCodeOf(got) != mobile.CloseCodeOverCap || CloseCodeOf(got) != 4430 {
				t.Fatalf("CloseCodeOf = %d, want 4430", CloseCodeOf(got))
			}
		})
	}
}
