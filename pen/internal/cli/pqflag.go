package cli

import (
	"os"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// RequirePQ is set when this process was started with --require-pq.
var RequirePQ bool

const pqRequireFile = "pq-require"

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
	RequirePQ = on
	if on {
		session.SetPQMode(session.PQRequire)
	}
	return out, on
}

// SavePQRequire records that services and later daemon starts must refuse classical sessions.
func SavePQRequire(st *state.Store) error {
	return st.WriteAtomic(pqRequireFile, []byte("require\n"), 0o600)
}

// SavedPQRequire reports whether a previous --require-pq saved the policy for this state dir.
func SavedPQRequire(st *state.Store) bool {
	b, err := os.ReadFile(st.Path(pqRequireFile))
	return err == nil && strings.TrimSpace(string(b)) == "require"
}

// ApplySavedPQRequire turns the process policy to require when the state dir says so.
func ApplySavedPQRequire(st *state.Store) {
	// An explicit GOAT2_PEN_PQ value wins, including off. The marker covers service restarts,
	// which do not receive the flag or the variable.
	if os.Getenv(state.Env("PQ")) == "" && SavedPQRequire(st) {
		session.SetPQMode(session.PQRequire)
	}
}

// WithPQEnv puts GOAT2_PEN_PQ=require on env when this process requires the hybrid exchange,
// so a spawned daemon does not stay on prefer.
func WithPQEnv(env []string) []string {
	if session.CurrentPQMode() != session.PQRequire {
		return env
	}
	key := state.Env("PQ")
	line := key + "=require"
	for i, e := range env {
		if strings.HasPrefix(e, key+"=") {
			env[i] = line
			return env
		}
	}
	return append(env, line)
}
