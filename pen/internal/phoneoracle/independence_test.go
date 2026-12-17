package phoneoracle

import (
	"os/exec"
	"strings"
	"testing"
)

// The oracle and everything that checks Go against the Rust phone transport build without the phone bindings, so
// deleting pen/mobile (mobile Go to Rust, phase 3) leaves them compiling and running.
func TestTheOracleAndItsConsumersDoNotNeedThePhoneBindings(t *testing.T) {
	const bindings = "github.com/goat-si/goat/apps/pen/mobile"
	cmd := exec.Command("go", "list", "-deps", "-test", "./internal/phoneoracle", "./internal/interoptest",
		"./conformance-vectors", "./internal/daemon", ".")
	cmd.Dir = "../.."
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("go list: %v", err)
	}
	pkgs := strings.Fields(string(out))
	if len(pkgs) < 20 {
		t.Fatalf("go list named only %d packages", len(pkgs))
	}
	for _, p := range pkgs {
		if p == bindings || strings.HasPrefix(p, bindings+"/") || strings.HasPrefix(p, bindings+" ") {
			t.Fatalf("%s is reached from the oracle or its consumers", p)
		}
	}
}
