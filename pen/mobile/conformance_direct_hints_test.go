package mobile

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relays"
)

// The Go cache's side of the direct-hint handoff vectors (pen/conformance-vectors/06-direct-hint-handoff.json and
// 06-rust-direct-file.json): the stored candidates DirectAddrCache hands the Rust transport, what it stores from Rust's
// answers, and the rollback that reads a file Rust wrote. pen/conformance-vectors checks the same file against the
// rules this cache delegates to (pen/internal/phoneoracle), which outlive this package.

const (
	handoffVectors = "../conformance-vectors/06-direct-hint-handoff.json"
	rustDirectFile = "../conformance-vectors/06-rust-direct-file.json"
)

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
	id, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	return strings.Repeat("e", 26), id.NoisePub()
}

// What the cache file hands Rust, what Rust's answers become in it, and which relays the allowlist keeps (Rust checks
// the same file in crates/goat2-mobile-transport/tests/pen_conformance_vectors.rs).
func TestDirectHintHandoffThroughTheGoCache(t *testing.T) {
	raw, err := os.ReadFile(handoffVectors)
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
		cache := NewDirectAddrCache(path)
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
		cache := NewDirectAddrCache("")
		tok := cache.DialToken(nodeID)
		res := cache.ObserveShared(tok, nodeID, pub, "", SharedWinnerRelay, "", false)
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

// NewDirectAddrCache uses time.Now. Shift all timestamps together so the checked-in
// clock remains meaningful regardless of when the test is run.
type hintFile struct {
	V     int `json:"v"`
	Nodes []struct {
		Node     string   `json:"node"`
		Key      string   `json:"key"`
		Addrs    []string `json:"addrs"`
		Relays   []string `json:"relays,omitempty"`
		At       int64    `json:"at"`
		RelaysAt int64    `json:"relaysAt,omitempty"`
		Phone    string   `json:"phone,omitempty"`
	} `json:"nodes"`
}

func openHintFile(t *testing.T, f hintFile, now int64) (*DirectAddrCache, string) {
	t.Helper()
	delta := time.Now().UnixMilli() - now
	for i := range f.Nodes {
		n := &f.Nodes[i]
		n.At += delta
		if n.RelaysAt != 0 {
			n.RelaysAt += delta
		}
	}
	b, err := json.Marshal(f)
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "direct.json")
	if err := os.WriteFile(path, b, 0600); err != nil {
		t.Fatal(err)
	}
	return NewDirectAddrCache(path), path
}

func TestDirectHintFilesAndGoRollback(t *testing.T) {
	var v struct {
		NowMs    int64
		GoFile   hintFile
		Expected map[string]json.RawMessage
	}
	raw, err := os.ReadFile(handoffVectors)
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(raw, &v); err != nil {
		t.Fatal(err)
	}
	cache, _ := openHintFile(t, v.GoFile, v.NowMs)
	if cache.Len() != len(v.Expected) || cache.Len() != 32 {
		t.Fatalf("Go fixture yielded %d", cache.Len())
	}
	for _, n := range v.GoFile.Nodes {
		want, ok := v.Expected[n.Node]
		if !ok {
			if cache.Hints(n.Node, n.Key) != "" || cache.RelayHints(n.Node, n.Key) != "" {
				t.Fatalf("accepted %s", n.Node)
			}
			continue
		}
		compact, err := json.Marshal(want)
		if err != nil {
			t.Fatal(err)
		}
		if got := cache.SharedHints(cache.DialToken(n.Node), n.Node, n.Key); got != string(compact) {
			t.Fatalf("%s: %s, want %s", n.Node, got, compact)
		}
	}
	var rust hintFile
	b, err := os.ReadFile(rustDirectFile)
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(b, &rust); err != nil {
		t.Fatal(err)
	}
	rollback, path := openHintFile(t, rust, v.NowMs)
	if len(rust.Nodes) != 32 || rollback.Len() != 32 {
		t.Fatalf("rollback loaded %d", rollback.Len())
	}
	for _, n := range rust.Nodes {
		if rollback.Hints(n.Node, n.Key) != strings.Join(n.Addrs, "\n") || rollback.RelayHints(n.Node, n.Key) != strings.Join(n.Relays, "\n") {
			t.Fatalf("lost Rust entry %s", n.Node)
		}
	}
	oldest := rust.Nodes[0]
	rollback.Forget(oldest.Node)
	if after := NewDirectAddrCache(path); after.Len() != 31 || after.Hints(oldest.Node, oldest.Key) != "" {
		t.Fatal("resurrected unpaired node")
	}
	// The bytes Rust reloads are exactly the v1 file minus the oldest persisted entry.
	rust.Nodes = rust.Nodes[1:]
	want, err := json.Marshal(rust)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := os.ReadFile(path); err != nil || string(got) != string(want) {
		t.Fatalf("unexpected rollback file: %v", err)
	}
}
