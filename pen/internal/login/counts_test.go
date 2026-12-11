package login

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestEntitlementCountPresence(t *testing.T) {
	for _, target := range []any{&EntitlementRefreshResult{}, &EarlyAccessStatus{}} {
		if err := json.Unmarshal([]byte(`{"activeHosts":0,"activePhones":2}`), target); err != nil {
			t.Fatal(err)
		}
		out, err := json.Marshal(target)
		if err != nil {
			t.Fatal(err)
		}
		if !strings.Contains(string(out), `"activeHosts":0`) || !strings.Contains(string(out), `"activePhones":2`) {
			t.Fatalf("counts absent from %T: %s", target, out)
		}
	}
}
