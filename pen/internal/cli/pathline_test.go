package cli

import "testing"

// The path line follows the ready line: the address class of a direct win, or the relay's URL (contract "Exact dial and
// the ready line"). A relay URL loses userinfo, query and fragment; one that could break the line is left out.
func TestPathLineNamesTheDirectClassOrTheRelay(t *testing.T) {
	for _, tc := range []struct{ used, winner, want string }{
		{"direct", "ws://100.70.1.2:47021", "pen-path v1 direct tailscale\n"},
		{"direct", "ws://192.168.1.5:47021", "pen-path v1 direct lan\n"},
		{"direct", "ws://203.0.113.9:47021", "pen-path v1 direct other\n"},
		{"https://relay.example", "https://relay.example", "pen-path v1 relay https://relay.example\n"},
		{"https://bad relay", "https://bad relay", "pen-path v1 relay\n"},
		{"https://bad\nrelay", "https://bad\nrelay", "pen-path v1 relay\n"},
		{"https://user:secret@relay.example:8443/r?token=abc#frag", "", "pen-path v1 relay https://relay.example:8443/r\n"},
		{"https://relay.example/?key=k", "", "pen-path v1 relay https://relay.example/\n"},
		{"relay.example", "", "pen-path v1 relay\n"},
		{"https://", "", "pen-path v1 relay\n"},
	} {
		if got := pathLine(tc.used, tc.winner); got != tc.want {
			t.Errorf("pathLine(%q, %q) = %q, want %q", tc.used, tc.winner, got, tc.want)
		}
	}
}
