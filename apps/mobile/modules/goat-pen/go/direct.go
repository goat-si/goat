package penbridge

import (
	"sync"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// The direct candidates each paired node told this phone (pen/mobile DirectAddrCache, contract "Direct addresses"):
// one cache for the process, in memory until SetDirectAddrCacheFile gives it a file.
var direct = struct {
	sync.Mutex
	path  string
	cache *mobile.DirectAddrCache
}{cache: mobile.NewDirectAddrCache("")}

func directCache() *mobile.DirectAddrCache {
	direct.Lock()
	defer direct.Unlock()
	return direct.cache
}

// SetDirectAddrCacheFile keeps the cache in the file at path (the app's no-backup storage) and loads what it holds in
// the background: the native module calls it while it is created and every dial reads the cache, so neither waits for
// storage. Calling it again with the same path keeps the cache it has.
func SetDirectAddrCacheFile(path string) {
	direct.Lock()
	defer direct.Unlock()
	if path == direct.path {
		return
	}
	direct.path, direct.cache = path, mobile.LoadDirectAddrCache(path)
}

// NodeWithDirectHints describes a node for a dial: the relays the node itself told this phone earlier, then its saved
// relays (pen/mobile DirectAddrCache.DialRelays), and the direct candidates LAN discovery found (lanHints,
// newline-separated) merged with the ones the node told this phone (pen/mobile NodeFromHints drops duplicates and
// unusable ones). Every candidate still has to pass the Noise handshake with noisePub.
func NodeWithDirectHints(nodeID, noisePub, lanHints, relays string) (*mobile.Node, error) {
	c := directCache()
	return mobile.NodeFromHints(nodeID, noisePub, lanHints+"\n"+c.Hints(nodeID, noisePub), c.DialRelays(nodeID, noisePub, relays))
}

// ForgetDirectAddrs drops what a node told this phone; call it when the phone unpairs the node.
func ForgetDirectAddrs(nodeID string) { directCache().Forget(nodeID) }

// ClearDirectAddrs drops every node's entry and the file (sign-out, reset).
func ClearDirectAddrs() { directCache().Clear() }

// observedDial reports the result to the cache: a session a relay won asks the node for its candidates in the
// background (or drops cached ones that lost the race), and the node's 4401 forgets it, except its "unregistered"
// answer (GOAT there restarting, Pen contract v1.15), which keeps what the node told this phone, and except a refusal
// to a dial that began before the phone unpaired and paired the node again (the token is no longer current).
func observedDial(id *mobile.Identity, node *mobile.Node, open func() (*mobile.Stream, error)) (*mobile.Stream, error) {
	cache := directCache()
	epoch := cache.Epoch() // a dial under way while the phone unpairs must not fill the cache again
	token := cache.DialToken(node.NodeID())
	s, err := open()
	path := ""
	if err == nil {
		path = s.Path()
	}
	cache.ObserveDialResultFenced(epoch, token, id, node, path, err)
	return s, err
}
