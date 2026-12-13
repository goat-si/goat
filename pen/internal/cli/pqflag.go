package cli

import "github.com/goat-si/goat/apps/pen/internal/session"

// StripRequirePQ removes --require-pq from args and, when it was present, sets the process PQ policy to require.
// GOAT2_PEN_PQ=require already does the same; the flag forces require even when the variable is prefer or off.
func StripRequirePQ(args []string) ([]string, bool) {
	out := make([]string, 0, len(args))
	on := false
	for _, a := range args {
		if a == "--require-pq" {
			on = true
			continue
		}
		out = append(out, a)
	}
	if on {
		session.SetPQMode(session.PQRequire)
	}
	return out, on
}
