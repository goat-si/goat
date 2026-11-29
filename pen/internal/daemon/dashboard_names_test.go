package daemon

import (
	"regexp"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Review of ec4e8f28e4f, finding 1: the dashboard never tells a person to run v1's pen.
func TestTheDashboardNamesThisBuildsCommands(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	v1 := regexp.MustCompile(`(^|[^-\w./])pen (login|dashboard|up|pipe|forward)\b`)
	for ch, bin := range map[string]string{"": "goat2-pen", "dev": "goat2-dev-pen"} {
		state.Channel = ch
		for _, f := range []string{"app.js", "index.html"} {
			b, err := dashboardAsset(f)
			if err != nil {
				t.Fatal(err)
			}
			if m := v1.Find(b); m != nil {
				t.Fatalf("%s (%s build) still says %q", f, bin, m)
			}
		}
		js, _ := dashboardAsset("app.js")
		for _, want := range []string{bin + " login", bin + " dashboard", bin + " up"} {
			if !strings.Contains(string(js), want) {
				t.Fatalf("app.js (%s build) lacks %q", bin, want)
			}
		}
	}
}
