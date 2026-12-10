//go:build unix

package penbridge

import (
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"
)

// The native module calls SetDirectAddrCacheFile while it is created (Swift and Kotlin OnCreate), and every dial reads
// the cache through the same lock: neither may wait for the file. A FIFO with no writer blocks every read of it and
// stands for storage that answers slowly.
func TestSetDirectAddrCacheFileDoesNotWaitForTheFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "direct.json")
	if err := syscall.Mkfifo(path, 0o600); err != nil {
		t.Fatal(err)
	}
	direct.Lock()
	oldPath, oldCache := direct.path, direct.cache
	direct.Unlock()
	t.Cleanup(func() {
		direct.Lock()
		direct.path, direct.cache = oldPath, oldCache
		direct.Unlock()
	})
	// Opening the FIFO for writing waits for its reader, then closing it ends that read with EOF.
	unblock := func() {
		if f, err := os.OpenFile(path, os.O_WRONLY, 0); err == nil {
			_ = f.Close()
		}
	}
	returned := make(chan struct{})
	go func() { SetDirectAddrCacheFile(path); close(returned) }()
	select {
	case <-returned:
	case <-time.After(time.Second):
		unblock()
		<-returned
		t.Fatal("SetDirectAddrCacheFile waited for the cache file to be read")
	}
	hinted := make(chan struct{})
	go func() { directCache().Hints("node", "key"); close(hinted) }()
	select {
	case <-hinted:
	case <-time.After(time.Second):
		unblock()
		t.Fatal("a dial's cache read waited for the cache file to be read")
	}
	unblock()
}
