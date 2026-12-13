package cli

import (
	"strings"
	"unicode/utf8"
)

// sanitizeQRLabel strips terminal and bidi controls from a host, account, or URL label
// before it is printed, including next to a QR code. ESC/C0, C1 (CSI/OSC), and bidi marks go.
func sanitizeQRLabel(s string) string {
	return strings.Map(func(r rune) rune {
		if r == utf8.RuneError {
			return -1
		}
		switch {
		case r < 0x20 || r == 0x7f || (r >= 0x80 && r <= 0x9f):
			return -1
		case r == 0x061c || r == 0x200e || r == 0x200f || (r >= 0x202a && r <= 0x202e) || (r >= 0x2066 && r <= 0x2069):
			return -1
		default:
			return r
		}
	}, s)
}
