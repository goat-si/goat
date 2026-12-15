package penbridge

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

type rustHints struct {
	Direct []string `json:"direct"`
	Relays []string `json:"relays"`
}

func readRustHints(t *testing.T, nodeID, pub string) rustHints {
	t.Helper()
	var h rustHints
	if err := json.Unmarshal([]byte(RustDirectHints(RustDirectDialToken(nodeID), nodeID, pub)), &h); err != nil {
		t.Fatal(err)
	}
	return h
}

// waitForFile returns once the cache file holds want (writes after a dial run in the background).
func waitForFile(t *testing.T, path, want string) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		if b, err := os.ReadFile(path); err == nil && strings.Contains(string(b), want) {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("the cache file never held %q", want)
		}
		time.Sleep(5 * time.Millisecond) // discipline-allow: test-fixed-sleep bounded poll for the background file write
	}
}

// The Go-era file feeds the first Rust dial after the upgrade; what Rust learns is written to the same file, survives a
// restart, and is what Go's own (HTTP) dial target races; an answer with a public address, an unlisted relay or a
// key that is not the node's stores nothing.
func TestRustDialsShareTheGoCacheFileAcrossUpgradeAndRestart(t *testing.T) {
	node, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	nid, pub := strings.Repeat("d", 26), node.NoisePub()
	path := filepath.Join(t.TempDir(), "direct.json")
	file, _ := json.Marshal(map[string]any{"v": 1, "nodes": []map[string]any{{
		"node": nid, "key": pub, "addrs": []string{"ws://192.168.1.20:47021", "wss://192.168.1.21:47021"}, "at": time.Now().UnixMilli(),
	}}})
	if err := os.WriteFile(path, file, 0o600); err != nil {
		t.Fatal(err)
	}
	SetDirectAddrCacheFile(path)
	t.Cleanup(func() { SetDirectAddrCacheFile("") })

	// Upgrade: the Go-era entry, bare for Rust, wss left out.
	if h := readRustHints(t, nid, pub); len(h.Direct) != 1 || h.Direct[0] != "192.168.1.20:47021" {
		t.Fatalf("Rust's first dial after the upgrade got %+v", h)
	}

	// A Rust dial a relay won (the cached candidate lost the race) asks the node and stores its answer.
	tok := RustDirectDialToken(nid)
	phone, _ := mobile.NewIdentity()
	res := RustObserveDirectDial(tok, nid, pub, phone.NoisePub(), "relay", "192.168.1.20:47021", false)
	if res == "" {
		t.Fatal("no reservation after a relay win")
	}
	if h := readRustHints(t, nid, pub); len(h.Direct) != 0 {
		t.Fatalf("the raced candidate survived the lost race: %+v", h)
	}
	RustCompleteDirectAsk(res, tok, nid, pub, phone.NoisePub(), true, "192.168.1.30:47021\n203.0.113.7:47021", "https://goat2-pen-relay.pos090001.workers.dev\nhttps://evil.example")
	waitForFile(t, path, "192.168.1.30:47021")

	// Restart: a fresh cache reads the file.
	SetDirectAddrCacheFile("")
	SetDirectAddrCacheFile(path)
	h := readRustHints(t, nid, pub)
	if len(h.Direct) != 1 || h.Direct[0] != "192.168.1.30:47021" {
		t.Fatalf("after the restart Rust got %+v, want the stored private candidate only", h)
	}
	if len(h.Relays) != 1 || h.Relays[0] != "https://goat2-pen-relay.pos090001.workers.dev" {
		t.Fatalf("relays after the restart %v, want the allowlisted one only", h.Relays)
	}
	// Go's own dial target (the HTTP tunnel, a rollback to Go) races what Rust learned.
	n, err := NodeWithDirectHints(nid, pub, "", "https://pen-relay.pos090001.workers.dev")
	if err != nil {
		t.Fatal(err)
	}
	if got := n.DirectAddrs(); got != "ws://192.168.1.30:47021" {
		t.Fatalf("Go's dial target DirectAddrs() = %q", got)
	}

	// Another key under the node id reads nothing and its answer is not stored.
	other, _ := mobile.NewIdentity()
	if h := readRustHints(t, nid, other.NoisePub()); len(h.Direct)+len(h.Relays) != 0 {
		t.Fatalf("another key read %+v", h)
	}
	// Unpair: Go's Forget fences the Rust dial that was under way.
	tok = RustDirectDialToken(nid)
	ForgetDirectAddrs(nid)
	if RustObserveDirectDial(tok, nid, pub, phone.NoisePub(), "relay", "", false) != "" {
		t.Fatal("a dial from before the unpair reserved an ask")
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("the file outlived the unpair of its only node: %v", err)
	}
}

// Until the app names the cache file the bridge runs on a memory-only cache that is replaced then: a Rust dial gets no
// token from it, so nothing it reserved there can meet the file-backed cache. The sign-out forget run late leaves what a
// new pairing learned afterwards.
func TestRustDialsWaitForTheFileBackedCacheAndALateSignOutForgetIsFenced(t *testing.T) {
	SetDirectAddrCacheFile("")
	t.Cleanup(func() { SetDirectAddrCacheFile("") })
	nid := strings.Repeat("f", 26)
	if tok := RustDirectDialToken(nid); tok != "" {
		t.Fatalf("the memory-only cache issued a Rust token %q", tok)
	}
	SetDirectAddrCacheFile(filepath.Join(t.TempDir(), "direct.json"))
	node, _ := mobile.NewIdentity()
	phone, _ := mobile.NewIdentity()
	pub := node.NoisePub()
	asked := time.Now().UnixMilli() - 1
	tok := RustDirectDialToken(nid)
	if tok == "" {
		t.Fatal("no token from the file-backed cache")
	}
	res := RustObserveDirectDial(tok, nid, pub, phone.NoisePub(), "relay", "", false)
	RustCompleteDirectAsk(res, tok, nid, pub, phone.NoisePub(), true, "192.168.1.40:47021", "")
	ForgetDirectAddrsStoredBefore(nid, asked)
	if h := readRustHints(t, nid, pub); len(h.Direct) != 1 {
		t.Fatalf("a sign-out forget asked for before the answer erased it: %+v", h)
	}
	ForgetDirectAddrsStoredBefore(nid, time.Now().UnixMilli())
	if h := readRustHints(t, nid, pub); len(h.Direct) != 0 {
		t.Fatalf("an on-time sign-out forget kept %+v", h)
	}
}
