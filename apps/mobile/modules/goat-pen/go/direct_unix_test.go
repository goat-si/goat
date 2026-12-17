//go:build unix

package penbridge

import (
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"
)

// First use resolves the native owner and starts a background loader. A FIFO
// with no writer stands for storage that answers slowly.
func TestGoOwnerResolutionDoesNotWaitForTheFile(t *testing.T) {
	isolateOwner(t)
	path := filepath.Join(t.TempDir(), "direct.json")
	if err := syscall.Mkfifo(path, 0o600); err != nil {
		t.Fatal(err)
	}
	// Opening the FIFO for writing waits for its reader, then closing it ends that read with EOF.
	unblock := func() {
		if f, err := os.OpenFile(path, os.O_WRONLY, 0); err == nil {
			_ = f.Close()
		}
	}
	returned := make(chan struct{})
	go func() {
		SetDirectAddrOwner(&testHintOwner{path: path})
		hintStore()
		close(returned)
	}()
	select {
	case <-returned:
	case <-time.After(time.Second):
		unblock()
		<-returned
		t.Fatal("owner resolution waited for the cache file to be read")
	}
	hinted := make(chan struct{})
	go func() {
		_, cache := dialStores()
		cache.Hints("node", "key")
		close(hinted)
	}()
	select {
	case <-hinted:
	case <-time.After(time.Second):
		unblock()
		t.Fatal("a dial's cache read waited for the cache file to be read")
	}
	unblock()
}
