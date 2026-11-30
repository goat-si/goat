package penbridge

import "strings"

// RefusedCode starts the error of an open the node refused with relay close 4401 (a spent, expired or cancelled
// invite, an unlisted key, or a phone and machine of different GOAT channels). Swift and Kotlin reject the JS promise
// with it as the error code, so JS never reads error text.
const RefusedCode = "ERR_PEN_REFUSED"

// pen/mobile reports a 4401 as text only (mobile.go explain() wraps it with fmt.Errorf without %w, and the relay close
// code lives in pen/internal, which this module cannot import), so this is the one place that matches that text.
const mobileRefusedText = "the node refused this phone (4401)"

type refusedError struct{ err error }

func (e refusedError) Error() string { return RefusedCode + ": " + e.err.Error() }
func (e refusedError) Unwrap() error { return e.err }

// classifyOpen marks pen/mobile's 4401 refusal with RefusedCode and returns every other error unchanged.
func classifyOpen(err error) error {
	if err != nil && strings.HasPrefix(err.Error(), mobileRefusedText) {
		return refusedError{err: err}
	}
	return err
}
