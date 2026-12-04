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

// A dial target carries LAN discovery's hints and what the node told the phone (from the cache file), merged; forgetting
// the node (unpair) leaves only LAN discovery's and removes the file's last entry.
func TestNodeWithDirectHintsMergesTheCacheAndForgetDropsIt(t *testing.T) {
	node, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	nid, pub := strings.Repeat("b", 26), node.NoisePub()
	path := filepath.Join(t.TempDir(), "direct.json")
	file, _ := json.Marshal(map[string]any{"v": 1, "nodes": []map[string]any{{
		"node": nid, "key": pub, "addrs": []string{"ws://192.168.1.20:47021"}, "at": time.Now().UnixMilli(),
	}}})
	if err := os.WriteFile(path, file, 0o600); err != nil {
		t.Fatal(err)
	}
	SetDirectAddrCacheFile(path)
	t.Cleanup(func() { SetDirectAddrCacheFile("") })

	n, err := NodeWithDirectHints(nid, pub, "192.168.1.30:47021\n192.168.1.20:47021", "https://relay.example")
	if err != nil {
		t.Fatal(err)
	}
	if got, want := n.DirectAddrs(), "ws://192.168.1.30:47021\nws://192.168.1.20:47021"; got != want {
		t.Fatalf("DirectAddrs() = %q, want %q", got, want)
	}
	ForgetDirectAddrs(nid)
	n, err = NodeWithDirectHints(nid, pub, "192.168.1.30:47021", "https://relay.example")
	if err != nil {
		t.Fatal(err)
	}
	if got := n.DirectAddrs(); got != "ws://192.168.1.30:47021" {
		t.Fatalf("after Forget DirectAddrs() = %q", got)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("the cache file outlived its last entry: %v", err)
	}
}
