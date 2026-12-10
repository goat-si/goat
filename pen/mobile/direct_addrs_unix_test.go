//go:build unix

package mobile

import (
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"syscall"
	"testing"
	"time"
)

// slowFile makes a FIFO at path: every read of it blocks until feed writes content into it, standing for storage that
// answers slowly.
func slowFile(t *testing.T) (path string, feed func(content []byte)) {
	t.Helper()
	path = filepath.Join(t.TempDir(), "direct.json")
	if err := syscall.Mkfifo(path, 0o600); err != nil {
		t.Fatal(err)
	}
	fed := false
	feed = func(content []byte) {
		if fed {
			return
		}
		fed = true
		// Opening for writing waits for the reader; closing ends its read.
		if f, err := os.OpenFile(path, os.O_WRONLY, 0); err == nil {
			_, _ = f.Write(content)
			_ = f.Close()
		}
	}
	t.Cleanup(func() { feed(nil) })
	return path, feed
}

// within fails the test when fn does not return within a second; release then lets it finish.
func within(t *testing.T, what string, fn func(), release func()) {
	t.Helper()
	done := make(chan struct{})
	go func() { fn(); close(done) }()
	select {
	case <-done:
	case <-time.After(time.Second):
		release()
		<-done
		t.Fatalf("%s waited for the cache file", what)
	}
}

// A dial reads the cache (Hints, RelayHints) and records its result (ObserveDial); both may change what the file must
// hold (an expired entry dropped, a node that refused this phone forgotten). Neither may wait for storage: not for
// another write in progress, not for the file still being read.
func TestDirectAddrCacheDialPathNeverWaitsForTheFile(t *testing.T) {
	expired := func(c *DirectAddrCache) (*Node, string) {
		node, pub := cacheNode(t, "192.168.1.20:47021")
		c.mu.Lock()
		c.entries[node.nodeID] = directEntry{Node: node.nodeID, Key: pub, Addrs: []string{"ws://192.168.1.20:47021"},
			At: time.Now().Add(-8 * 24 * time.Hour).UnixMilli()}
		c.mu.Unlock()
		return node, pub
	}

	t.Run("a write in progress", func(t *testing.T) {
		c := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))
		entered, release := make(chan struct{}), make(chan struct{})
		released := false
		unblock := func() {
			if !released {
				released = true
				close(release)
			}
		}
		defer unblock()
		c.writeFile = func(path string, data []byte) error {
			select {
			case <-entered:
			default:
				close(entered)
			}
			<-release
			return writeDirectFile(path, data)
		}
		go c.Clear()
		<-entered
		node, pub := expired(c)
		within(t, "Hints dropping an expired entry", func() { c.Hints(node.nodeID, pub) }, unblock)
		other, _ := cacheNode(t)
		within(t, "ObserveDial forgetting a node that refused", func() {
			c.ObserveDial(c.Epoch(), nil, other, "", CloseCodeNotAdmitted)
		}, unblock)
		unblock()
		c.wait()
	})

	t.Run("the file still being read", func(t *testing.T) {
		path, feed := slowFile(t)
		c := NewDirectAddrCacheLoading(path)
		node, pub := expired(c)
		within(t, "Hints dropping an expired entry", func() { c.Hints(node.nodeID, pub) }, func() { feed(nil) })
		other, _ := cacheNode(t)
		within(t, "ObserveDial forgetting a node that refused", func() {
			c.ObserveDial(c.Epoch(), nil, other, "", CloseCodeNotAdmitted)
		}, func() { feed(nil) })
		feed(nil)
		c.wait()
	})
}

// waitStored returns once the cache stored (or refused) its ask to nodeID: storeAnswer clears inflight under the lock
// it stores under.
func waitStored(t *testing.T, c *DirectAddrCache, nodeID string) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		c.mu.Lock()
		asking := c.inflight[nodeID]
		c.mu.Unlock()
		if !asking {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("the ask to %s never ended", nodeID)
		}
		runtime.Gosched()
	}
}

// The file may be read after this run already changed the cache (NewDirectAddrCacheLoading on slow storage). What the
// file alone holds survives, and what this run stored, emptied or forgot wins: the file is written with both, and a
// node this run dropped does not come back from it.
func TestDirectAddrCacheFileReadLateKeepsWhatThisRunChanged(t *testing.T) {
	path, feed := slowFile(t)
	c := NewDirectAddrCacheLoading(path)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	answered, aPub := cacheNode(t)
	onlyInFile, bPub := cacheNode(t)
	emptied, cPub := cacheNode(t)
	forgotten, dPub := cacheNode(t)
	answers := map[string][]string{answered.nodeID: {"ws://192.168.1.40:47021"}, emptied.nodeID: {}}
	c.fetch = func(_ *Identity, n *Node, _ int) ([]string, error) { return answers[n.nodeID], nil }
	c.askLater(c.Epoch(), phone, answered, aPub)
	c.askLater(c.Epoch(), phone, emptied, cPub)
	waitStored(t, c, answered.nodeID)
	waitStored(t, c, emptied.nodeID)
	forgot := make(chan struct{})
	go func() { c.Forget(forgotten.nodeID); close(forgot) }()

	now := time.Now().UnixMilli()
	entry := func(n *Node, pub, addr string) directEntry {
		return directEntry{Node: n.nodeID, Key: pub, Addrs: []string{addr}, At: now}
	}
	file, err := json.Marshal(directFile{V: 1, Nodes: []directEntry{
		entry(answered, aPub, "ws://192.168.1.30:47021"),
		entry(onlyInFile, bPub, "ws://192.168.1.31:47021"),
		entry(emptied, cPub, "ws://192.168.1.32:47021"),
		entry(forgotten, dPub, "ws://192.168.1.33:47021"),
	}})
	if err != nil {
		t.Fatal(err)
	}
	feed(file)
	<-forgot
	c.wait()

	for name, cache := range map[string]*DirectAddrCache{"in memory": c, "after a restart": NewDirectAddrCache(path)} {
		if got := cache.Hints(answered.nodeID, aPub); got != "ws://192.168.1.40:47021" {
			t.Errorf("%s: the node this run asked: %q, want its new answer", name, got)
		}
		if got := cache.Hints(onlyInFile.nodeID, bPub); got != "ws://192.168.1.31:47021" {
			t.Errorf("%s: the node only the file knew: %q, want the file's entry", name, got)
		}
		if got := cache.Hints(emptied.nodeID, cPub); got != "" {
			t.Errorf("%s: the node that answered nothing came back from the file: %q", name, got)
		}
		if got := cache.Hints(forgotten.nodeID, dPub); got != "" {
			t.Errorf("%s: the forgotten node came back from the file: %q", name, got)
		}
	}
}
