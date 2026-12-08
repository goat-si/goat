//go:build !unix

package cli

import "io"

// watchReader does nothing where poll(2) is missing (Windows): the pipe ends there as before, on its signals, on
// stdin's EOF and when the far end closes.
func watchReader(io.Writer, func()) (stop func()) { return func() {} }
