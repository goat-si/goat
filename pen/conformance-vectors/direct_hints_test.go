package conformancevectors

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/mobile"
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

func directHintNode(t *testing.T) (string, string) {
	t.Helper()
	id, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	return strings.Repeat("e", 26), id.NoisePub()
}

// The Go side of the handoff: what the cache file hands Rust, what Rust's answers become in it, and which relays the
// allowlist keeps (Rust checks the same file in tests/pen_conformance_vectors.rs).
func TestConformanceDirectHintHandoff(t *testing.T) {
	raw, err := os.ReadFile("06-direct-hint-handoff.json")
	if err != nil {
		t.Fatal(err)
	}
	var v directHintVectors
	if err := json.Unmarshal(raw, &v); err != nil || v.Version != "pen-conformance/1" {
		t.Fatalf("06-direct-hint-handoff.json: %v (version %q)", err, v.Version)
	}
	nodeID, pub := directHintNode(t)

	for _, c := range v.GoStoredToRust {
		path := filepath.Join(t.TempDir(), "direct.json")
		file, _ := json.Marshal(map[string]any{"v": 1, "nodes": []map[string]any{{
			"node": nodeID, "key": pub, "addrs": []string{c.Stored}, "at": time.Now().UnixMilli(),
		}}})
		if err := os.WriteFile(path, file, 0o600); err != nil {
			t.Fatal(err)
		}
		cache := mobile.NewDirectAddrCache(path)
		var got struct{ Direct []string }
		if err := json.Unmarshal([]byte(cache.SharedHints(cache.DialToken(nodeID), nodeID, pub)), &got); err != nil {
			t.Fatal(err)
		}
		want := []string{}
		if c.Shared != nil {
			want = []string{*c.Shared}
		}
		if strings.Join(got.Direct, ",") != strings.Join(want, ",") {
			t.Errorf("stored %q: Go handed Rust %v, want %v", c.Stored, got.Direct, want)
		}
	}

	for _, c := range v.RustAnswerToGo {
		cache := mobile.NewDirectAddrCache("")
		tok := cache.DialToken(nodeID)
		res := cache.ObserveShared(tok, nodeID, pub, "", mobile.SharedWinnerRelay, "", false)
		cache.CompleteShared(res, tok, nodeID, pub, "", true, c.Answer, "https://goat2-pen-relay.pos090001.workers.dev")
		want := ""
		if c.Stored != nil {
			want = *c.Stored
		}
		if got := cache.Hints(nodeID, pub); got != want {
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
