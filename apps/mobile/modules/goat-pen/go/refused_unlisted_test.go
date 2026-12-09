package penbridge

import (
	"errors"
	"fmt"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/mobile"
)

type notListedErr struct{}

func (notListedErr) Error() string {
	return "the node refused this phone (4401): GOAT there no longer lists this phone (it was removed or replaced there)"
}
func (notListedErr) CloseCode() int { return 4401 }
func (notListedErr) Is(err error) bool {
	return err == mobile.ErrNotListed || err == mobile.ErrNotAdmitted
}

// GOAT 1 #3472/#3473 (P1-01.5): the node's definite "no longer listed" answer (pen/mobile ErrNotListed, contract v1.8)
// keeps the error code RefusedCode, so a JS bundle older than this bridge (an over-the-air update may run either)
// reads it as every 4401 before; its text names UnlistedCode right after the code, which this app's JS reads as the
// definite refusal. A plain 4401 never carries the marker.
func TestANotListedOpenKeepsTheRefusedCodeAndNamesUnlisted(t *testing.T) {
	got := classifyOpen(fmt.Errorf("dial: %w", notListedErr{}))
	if !strings.HasPrefix(got.Error(), RefusedCode+": "+UnlistedCode+": ") || !strings.Contains(got.Error(), "(4401)") {
		t.Fatalf("not listed = %q, want %s then %s first", got, RefusedCode, UnlistedCode)
	}
	if !errors.Is(got, mobile.ErrNotListed) || !errors.Is(got, mobile.ErrNotAdmitted) || CloseCodeOf(got) != 4401 {
		t.Fatalf("not listed = %q (code %d), want the chain kept with 4401", got, CloseCodeOf(got))
	}
	plain := classifyOpen(errors.New("the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed"))
	if strings.Contains(plain.Error(), UnlistedCode) || strings.Contains(plain.Error(), UnregisteredCode) || !strings.HasPrefix(plain.Error(), RefusedCode+": ") {
		t.Fatalf("plain 4401 = %q, want %s without %s", plain, RefusedCode, UnlistedCode)
	}
}

type notRegisteredErr struct{}

func (notRegisteredErr) Error() string {
	return "the node refused this phone (4401): GOAT there is not running right now (it quit, crashed, or is updating or restarting)"
}
func (notRegisteredErr) CloseCode() int { return 4401 }
func (notRegisteredErr) Is(err error) bool {
	return err == mobile.ErrNotRegistered || err == mobile.ErrNotAdmitted
}

// Backlog P2 (Pen contract v1.15): the node's "GOAT is not registered right now" answer keeps RefusedCode and names
// UnregisteredCode, never UnlistedCode, so this app's JS keeps reconnecting instead of offering to pair again.
func TestAnUnregisteredOpenKeepsTheRefusedCodeAndNamesUnregistered(t *testing.T) {
	got := classifyOpen(fmt.Errorf("dial: %w", notRegisteredErr{}))
	if !strings.HasPrefix(got.Error(), RefusedCode+": "+UnregisteredCode+": ") || strings.Contains(got.Error(), UnlistedCode) {
		t.Fatalf("unregistered = %q, want %s then %s first", got, RefusedCode, UnregisteredCode)
	}
	if !errors.Is(got, mobile.ErrNotRegistered) || errors.Is(got, mobile.ErrNotListed) || CloseCodeOf(got) != 4401 {
		t.Fatalf("unregistered = %q (code %d), want the chain kept with 4401", got, CloseCodeOf(got))
	}
}
