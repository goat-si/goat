package ident

import (
	"encoding/json"
	"os"
	"testing"
)

// The golden node id vectors shared with the Rust contracts and @goat2/client
// (packages/goat2-client/fixtures/golden/pen-node-id.json): Pen mints node ids, the host and the phone read them, and
// all three must agree on every vector. The test reads the byte-identical copy in testdata/ (scripts/check-surface-parity.ts
// keeps the two equal) because go test caches results only against files inside this module.
func TestGoldenNodeIDVectors(t *testing.T) {
	raw, err := os.ReadFile("testdata/pen-node-id.json")
	if err != nil {
		t.Fatal(err)
	}
	var golden struct {
		Schema  string
		Domain  string
		Vectors []struct {
			Name  string
			Value string
			Valid bool
		}
	}
	if err := json.Unmarshal(raw, &golden); err != nil {
		t.Fatal(err)
	}
	if golden.Schema != "goat2-golden/1" || golden.Domain != "pen-node-id" || len(golden.Vectors) == 0 {
		t.Fatalf("unexpected golden file: schema %q domain %q, %d vectors", golden.Schema, golden.Domain, len(golden.Vectors))
	}
	for _, v := range golden.Vectors {
		if got := ValidNodeID(v.Value); got != v.Valid {
			t.Errorf("%s: ValidNodeID(%q) = %v, want %v", v.Name, v.Value, got, v.Valid)
		}
	}
}
