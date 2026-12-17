package penbridge

import (
	"sync"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// The direct candidates each paired node told this phone (pen/mobile DirectAddrCache, contract "Direct addresses"):
// Before the native adapter resolves ownership, Go can only use memory.
var direct = struct {
	sync.Mutex
	owner    DirectAddrOwner
	delegate DirectAddrStore
	resolved bool
	path     string
	cache    *mobile.DirectAddrCache
}{cache: mobile.NewDirectAddrCache("")}

// Only resolveLocked may start a file loader, after the native registry chose Go.
func loadDirectAddrCacheLocked(path string) {
	direct.path, direct.cache = path, mobile.LoadDirectAddrCache(path)
}

// NodeWithDirectHints describes a node for a dial: the relays the node itself told this phone earlier, then its saved
// relays (pen/mobile DirectAddrCache.DialRelays), and the direct candidates LAN discovery found (lanHints,
// newline-separated) merged with the ones the node told this phone (pen/mobile NodeFromHints drops duplicates and
// unusable ones). Every candidate still has to pass the Noise handshake with noisePub.
func NodeWithDirectHints(nodeID, noisePub, lanHints, relays string) (*mobile.Node, error) {
	store, c := dialStores()
	if c == nil {
		return mobile.NodeFromSharedHints(store, nodeID, noisePub, lanHints, relays)
	}
	return mobile.NodeFromHints(nodeID, noisePub, lanHints+"\n"+c.Hints(nodeID, noisePub), c.DialRelays(nodeID, noisePub, relays))
}

// ForgetDirectAddrs drops what a node told this phone; call it when the phone unpairs the node.
func ForgetDirectAddrs(nodeID string) { hintStore().Forget(nodeID) }

// ClearDirectAddrs drops every node's entry and the file (sign-out, reset).
func ClearDirectAddrs() { hintStore().Clear() }

// observedDial reports the result to the cache: a session a relay won asks the node for its candidates in the
// background (or drops cached ones that lost the race), and the node's 4401 forgets it, except its "unregistered"
// answer (GOAT there restarting, Pen contract v1.15), which keeps what the node told this phone, and except a refusal
// to a dial that began before the phone unpaired and paired the node again (the token is no longer current).
func observedDial(id *mobile.Identity, node *mobile.Node, open func() (*mobile.Stream, error)) (*mobile.Stream, error) {
	store, cache := dialStores()
	var epoch int64
	if cache != nil {
		epoch = cache.Epoch()
	}
	token := store.DialToken(node.NodeID())
	s, err := open()
	path := ""
	if err == nil {
		path = s.Path()
	}
	if cache != nil {
		cache.ObserveDialResultFenced(epoch, token, id, node, path, err)
	} else {
		mobile.ObserveSharedDial(store, token, id, node, path, err)
	}
	return s, err
}
