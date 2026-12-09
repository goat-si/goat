package penbridge

import (
	"errors"
	"strings"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// RefusedCode starts the error of an open the node refused with relay close 4401 (a spent, expired or cancelled
// invite, an unlisted key, or a phone and machine of different GOAT channels). Swift and Kotlin reject the JS promise
// with it as the error code, so JS never reads error text.
const RefusedCode = "ERR_PEN_REFUSED"

// UnlistedCode follows RefusedCode in the error of an open the node refused with its own "no longer listed" answer
// (pen/mobile ErrNotListed, Pen contract v1.8): "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: ...". The error code stays
// RefusedCode, so a JS bundle older than this bridge reads it as any 4401; the app's JS reads this marker as the
// definite refusal (GOAT 1 #3472/#3473). A plain 4401 never carries it.
const UnlistedCode = "ERR_PEN_UNLISTED"

// UnregisteredCode follows RefusedCode in the error of an open the node refused with its own "GOAT is not registered
// right now" answer (pen/mobile ErrNotRegistered, Pen contract v1.15): "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: ...".
// GOAT on that machine quit, crashed, is updating or restarting, so the app's JS keeps reconnecting and never offers to
// pair again. The error code stays RefusedCode, so a JS bundle older than this bridge reads it as any 4401.
const UnregisteredCode = "ERR_PEN_UNREGISTERED"

// OverCapCode starts the error of an open the relay refused with close code 4430 (monthly metered relay allowance used
// up). Swift and Kotlin reject the JS promise with it as the error code.
const OverCapCode = mobile.OverCapErrorCode

// Fallback prefixes for text-only errors from pen/mobile.
const (
	mobileRefusedText = "the node refused this phone (4401)"
	mobileOverCapText = "the account monthly metered relay cap is reached (4430)"
)

type codedOpenError struct {
	code string
	// marker, when set, follows code in the text (UnlistedCode or UnregisteredCode).
	marker    string
	closeCode int
	err       error
}

func (e *codedOpenError) Error() string {
	msg := e.err.Error()
	msg = strings.TrimPrefix(msg, e.code+": ")
	if e.marker != "" && !strings.HasPrefix(msg, e.marker+": ") {
		msg = e.marker + ": " + msg
	}
	return e.code + ": " + msg
}
func (e *codedOpenError) Unwrap() error  { return e.err }
func (e *codedOpenError) CloseCode() int { return e.closeCode }

// CloseCodeOf returns the Pen relay close code carried by err (for example 4401, 4404, or 4430), or 0 if none.
func CloseCodeOf(err error) int {
	return mobile.RelayCloseCode(err)
}

// classifyOpen marks pen/mobile's 4401 refusal with RefusedCode and 4430 OverCap with OverCapCode,
// preserving the underlying error and close code, and returns every other error unchanged.
func classifyOpen(err error) error {
	if err == nil {
		return nil
	}
	code := mobile.RelayCloseCode(err)
	switch {
	case errors.Is(err, mobile.ErrNotListed):
		return &codedOpenError{code: RefusedCode, marker: UnlistedCode, closeCode: mobile.CloseCodeNotAdmitted, err: err}
	case errors.Is(err, mobile.ErrNotRegistered):
		return &codedOpenError{code: RefusedCode, marker: UnregisteredCode, closeCode: mobile.CloseCodeNotAdmitted, err: err}
	case code == mobile.CloseCodeNotAdmitted || errors.Is(err, mobile.ErrNotAdmitted) || strings.HasPrefix(err.Error(), mobileRefusedText):
		return &codedOpenError{code: RefusedCode, closeCode: mobile.CloseCodeNotAdmitted, err: err}
	case mobile.IsOverCap(err) || code == mobile.CloseCodeOverCap || errors.Is(err, mobile.ErrRelayOverCap) || strings.HasPrefix(err.Error(), OverCapCode+": ") || strings.HasPrefix(err.Error(), mobileOverCapText):
		return &codedOpenError{code: OverCapCode, closeCode: mobile.CloseCodeOverCap, err: err}
	default:
		return err
	}
}
