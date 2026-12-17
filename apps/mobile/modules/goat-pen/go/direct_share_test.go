package penbridge

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

type testHintOwner struct {
	store DirectAddrStore
	path  string
	calls int
}

func (o *testHintOwner) RustStore() DirectAddrStore { o.calls++; return o.store }
func (o *testHintOwner) CacheFilePath() string      { return o.path }

type testDelegate struct {
	*mobile.DirectAddrCache
	observed bool
}

func (s *testDelegate) ObserveShared(token, node, key, phone, winner, raced string, refused bool) string {
	s.observed = winner == "" && !refused && raced == "ws://10.0.0.1:9" && phone != ""
	return s.DirectAddrCache.ObserveShared(token, node, key, phone, winner, raced, refused)
}

func isolateOwner(t *testing.T) {
	t.Helper()
	direct.Lock()
	oldPath, oldCache := direct.path, direct.cache
	direct.path, direct.cache = "", mobile.NewDirectAddrCache("")
	direct.Unlock()
	t.Cleanup(func() {
		direct.Lock()
		direct.path, direct.cache = oldPath, oldCache
		direct.owner, direct.delegate, direct.resolved = nil, nil, false
		direct.Unlock()
	})
}

func TestRustOwnerReceivesGoDialsWithoutOpeningGoFile(t *testing.T) {
	isolateOwner(t)
	phone, _ := mobile.NewIdentity()
	id, _ := mobile.NewIdentity()
	node, key := strings.Repeat("a", 26), id.NoisePub()
	s := &testDelegate{DirectAddrCache: mobile.NewDirectAddrCache("")}
	tok := s.DialToken(node)
	res := s.ObserveShared(tok, node, key, phone.NoisePub(), "relay", "", false)
	s.CompleteShared(res, tok, node, key, phone.NoisePub(), true, "10.0.0.1:9", "")
	owner := &testHintOwner{store: s, path: filepath.Join(t.TempDir(), "cache")}
	SetDirectAddrOwner(owner)
	if owner.calls != 0 {
		t.Fatal("installation resolved early")
	}
	if hintStore() != s {
		t.Fatal("first use did not resolve the Rust owner")
	}
	SetDirectAddrOwner(&testHintOwner{path: owner.path})
	n, err := NodeWithDirectHints(node, key, "", "")
	if err != nil || n.DirectAddrs() != "ws://10.0.0.1:9" {
		t.Fatalf("delegate snapshot: %v %v", n, err)
	}
	_, err = observedDial(phone, n, func() (*mobile.Stream, error) { return nil, errors.New("dial failed") })
	if err == nil || !s.observed {
		t.Fatal("failed dial not reported to owner")
	}
	ForgetDirectAddrsStoredBefore(node, 0)
	if s.Len() != 1 {
		t.Fatal("late cutoff erased new answer")
	}
	ForgetDirectAddrsStoredBefore(node, time.Now().UnixMilli())
	if s.Len() != 0 {
		t.Fatal("cutoff not delegated")
	}
	for _, suffix := range []string{"b", "c"} {
		node = strings.Repeat(suffix, 26)
		tok = s.DialToken(node)
		res = s.ObserveShared(tok, node, key, "", "relay", "", false)
		s.CompleteShared(res, tok, node, key, "", true, "10.0.0.1:9", "")
		if s.Len() != 1 {
			t.Fatal("seed")
		}
		if suffix == "c" {
			ClearDirectAddrs()
		} else {
			ForgetDirectAddrs(node)
		}
		if s.Len() != 0 {
			t.Fatal("forget not delegated")
		}
	}
	if owner.calls != 1 || direct.path != "" {
		t.Fatalf("resolution count %d, Go file %q", owner.calls, direct.path)
	}
	if _, err := os.Stat(owner.path); !os.IsNotExist(err) {
		t.Fatalf("Go touched file: %v", err)
	}
}

func TestGoOwnerKeepsFileAcrossReinstallation(t *testing.T) {
	isolateOwner(t)
	id, _ := mobile.NewIdentity()
	node, key := strings.Repeat("e", 26), id.NoisePub()
	owner := &testHintOwner{path: filepath.Join(t.TempDir(), "cache")}
	b, _ := json.Marshal(map[string]any{"v": 1, "nodes": []map[string]any{{"node": node, "key": key, "addrs": []string{"wss://10.0.0.1:9"}, "at": time.Now().UnixMilli()}}})
	if err := os.WriteFile(owner.path, b, 0600); err != nil {
		t.Fatal(err)
	}
	SetDirectAddrOwner(owner)
	if _, err := NodeWithDirectHints(node, key, "", ""); err != nil {
		t.Fatal(err)
	}
	late := &testHintOwner{store: mobile.NewDirectAddrCache(""), path: "ignored"}
	SetDirectAddrOwner(late)
	if hintStore() != direct.cache {
		t.Fatal("late installation displaced Go")
	}
	n, err := NodeWithDirectHints(node, key, "", "")
	if err != nil || n.DirectAddrs() != "wss://10.0.0.1:9" {
		t.Fatalf("Go lost file: %v", err)
	}
	ForgetDirectAddrs(node)
	if owner.calls != 1 || late.calls != 0 || direct.path != owner.path {
		t.Fatal("owner changed")
	}
	if _, err := os.Stat(owner.path); !os.IsNotExist(err) {
		t.Fatalf("Go did not unpair: %v", err)
	}
}
