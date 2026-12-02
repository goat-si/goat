package penbridge

import (
	"errors"
	"strings"
	"testing"
)

// pen/mobile words a 4401 refusal as text only (mobile.go explain); the bridge marks it with RefusedCode so Swift and
// Kotlin can reject with that code, and leaves every other open error as it was.
func TestRefusedOpenCarriesCode(t *testing.T) {
	mobileRefusal := errors.New("the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed")
	got := classifyOpen(mobileRefusal)
	if !strings.HasPrefix(got.Error(), RefusedCode+": ") || !errors.Is(got, mobileRefusal) {
		t.Fatalf("refusal = %q, want %s prefix wrapping the original", got, RefusedCode)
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

func TestOverCapOpenCarriesCode(t *testing.T) {
	overCap := errors.New("ERR_PEN_OVER_CAP: relay metered allowance reached (4430): reconnect after backoff or use a control session")
	got := classifyOpen(overCap)
	if !strings.HasPrefix(got.Error(), OverCapCode+": ") || !errors.Is(got, overCap) {
		t.Fatalf("overcap = %q, want %s prefix wrapping the original", got, OverCapCode)
	}
}
