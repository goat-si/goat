package conformancevectors

import (
	"encoding/json"
	"os"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
	"github.com/goat-si/goat/apps/pen/internal/relays"
)

// ---- 06-direct-hint-handoff.json ----

type directHintVectors struct {
	Version        string `json:"version"`
	GoStoredToRust []struct {
		Stored    string  `json:"stored"`
		Shared    *string `json:"shared"`
		RustDials bool    `json:"rustDials"`
	} `json:"goStoredToRust"`
	RustAnswerToGo []struct {
		Answer string  `json:"answer"`
		Stored *string `json:"stored"`
	} `json:"rustAnswerToGo"`
	RustSnapshotRejects []string `json:"rustSnapshotRejects"`
	Relays              []struct {
		Offered string  `json:"offered"`
		Allowed *string `json:"allowed"`
	} `json:"relays"`
}

// The Go side of the handoff through the reference phone's rules (pen/internal/phoneoracle): a stored candidate a
// phone's cache keeps only in canonical form and hands Rust as bare ip:port (ws:// only), a Rust answer is stored
// canonical or not at all, and the allowlist keeps the relays it names. Rust checks the same file in
// crates/goat2-mobile-transport/tests/pen_conformance_vectors.rs; the Go cache that applies these rules
// (pen/mobile DirectAddrCache) is checked against the file in pen/mobile/conformance_direct_hints_test.go.
func TestConformanceDirectHintHandoff(t *testing.T) {
	raw, err := os.ReadFile("06-direct-hint-handoff.json")
	if err != nil {
		t.Fatal(err)
	}
	var v directHintVectors
	if err := json.Unmarshal(raw, &v); err != nil || v.Version != "pen-conformance/1" {
		t.Fatalf("06-direct-hint-handoff.json: %v (version %q)", err, v.Version)
	}

	for _, c := range v.GoStoredToRust {
		got := []string{}
		if canon, err := phoneoracle.DirectCandidate(c.Stored, false); err == nil && canon == c.Stored {
			if bare, ok := phoneoracle.SharedDirect(c.Stored); ok {
				got = append(got, bare)
			}
		}
		want := []string{}
		if c.Shared != nil {
			want = []string{*c.Shared}
		}
		if strings.Join(got, ",") != strings.Join(want, ",") {
			t.Errorf("stored %q: Go handed Rust %v, want %v", c.Stored, got, want)
		}
	}

	for _, c := range v.RustAnswerToGo {
		got := strings.Join(phoneoracle.CanonicalDirectLines(c.Answer, false), "\n")
		want := ""
		if c.Stored != nil {
			want = *c.Stored
		}
		if got != want {
			t.Errorf("Rust answered %q: Go stored %q, want %q", c.Answer, got, want)
		}
	}

	for _, c := range v.Relays {
		got := relays.Allowed([]string{c.Offered})
		want := []string{}
		if c.Allowed != nil {
			want = []string{*c.Allowed}
		}
		if strings.Join(got, ",") != strings.Join(want, ",") {
			t.Errorf("offered %q: Go allowed %v, want %v", c.Offered, got, want)
		}
	}
}
