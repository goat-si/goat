package penbridge

import (
	"strings"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// RefusedCode starts the error of an open the node refused with relay close 4401 (a spent, expired or cancelled
// invite, an unlisted key, or a phone and machine of different GOAT channels). Swift and Kotlin reject the JS promise
// with it as the error code, so JS never reads error text.
const RefusedCode = "ERR_PEN_REFUSED"

// OverCapCode starts the error of an open the relay refused with close code 4430 (monthly metered relay allowance used
// up). Swift and Kotlin reject the JS promise with it as the error code.
const OverCapCode = mobile.OverCapErrorCode

// pen/mobile reports a 4401 as text only (mobile.go explain() wraps it with fmt.Errorf without %w, and the relay close
// code lives in pen/internal, which this module cannot import), so this is the one place that matches that text.
const mobileRefusedText = "the node refused this phone (4401)"

type refusedError struct{ err error }

func (e refusedError) Error() string { return RefusedCode + ": " + e.err.Error() }
func (e refusedError) Unwrap() error { return e.err }

type overCapError struct{ err error }

func (e overCapError) Error() string {
	msg := e.err.Error()
	if strings.HasPrefix(msg, OverCapCode+": ") {
		return msg
	}
	return OverCapCode + ": " + msg
}
func (e overCapError) Unwrap() error { return e.err }

// classifyOpen marks pen/mobile's 4401 refusal with RefusedCode, 4430 OverCap with OverCapCode, and returns every
// other error unchanged.
func classifyOpen(err error) error {
	if err == nil {
		return nil
	}
	if strings.HasPrefix(err.Error(), mobileRefusedText) {
		return refusedError{err: err}
	}
	if mobile.IsOverCap(err) || strings.HasPrefix(err.Error(), OverCapCode+": ") {
		return overCapError{err: err}
	}
	return err
}
