package mobile

import (
	"bufio"
	"context"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// macNode is a real Pen node the way a Mac host runs it under macOS 15+ Local Network privacy: mDNS off (its multicast
// is blocked, so the phone's LAN discovery never sees it), the direct listener up (here on loopback, published as its
// configured address), a goat2 program registered that echoes, and the phone's key on the program's client list.
type macNode struct {
	nodeID, noisePub string
	direct           string // the listener's ip:port
	d                *daemon.Daemon
	// op sends one line on the registration's control socket and requires the answer's type (test goroutine only).
	op func(line, want string)
}

func startMacNode(t *testing.T, ctx context.Context, rs *relaytest.Server, phone *Identity) *macNode {
	t.Helper()
	return startNode(t, ctx, rs, phone, echoProgram, nil)
}

// startNode is startMacNode with program as the registered goat2 program and opts applied to the node's options.
func startNode(t *testing.T, ctx context.Context, rs *relaytest.Server, phone *Identity, program func(*testing.T, []byte) int, opts func(*daemon.Options)) *macNode {
	t.Helper()
	root := ""
	if runtime.GOOS != "windows" {
		root = "/tmp" // the control socket path must stay under macOS's 104 bytes
	}
	dir, err := os.MkdirTemp(root, "pen")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	st, err := state.OpenDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if err := st.SaveConfig(state.Config{Relay: rs.URL, Name: "mac"}); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "mac", 1); err != nil {
		t.Fatal(err)
	}
	ready := make(chan struct{})
	o := daemon.Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", MDNSDisabled: true,
		DirectListen: "127.0.0.1:0", DirectAddrs: []string{"127.0.0.1"}, InterfaceAddrs: func() []daemon.IfaceAddr { return nil },
		Ready: func() { close(ready) }, Logf: t.Logf}
	if opts != nil {
		opts(&o)
	}
	d, err := daemon.New(o)
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	t.Cleanup(func() { d.Stop(); <-done })
	if err := rs.WaitOnline(ctx, d.NodeID()); err != nil {
		t.Fatal(err)
	}
	key := make([]byte, 32)
	rand.Read(key)
	port := program(t, key)
	ctl, err := net.Dial("unix", daemon.SocketPath(st))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ctl.Close() })
	r := bufio.NewReader(ctl)
	op := func(line string, want string) {
		t.Helper()
		if _, err := ctl.Write([]byte(line + "\n")); err != nil {
			t.Fatal(err)
		}
		b, err := r.ReadBytes('\n')
		if err != nil {
			t.Fatal(err)
		}
		var m map[string]any
		if json.Unmarshal(b, &m) != nil || m["t"] != want {
			t.Fatalf("%s answered %s", line, b)
		}
	}
	op(fmt.Sprintf(`{"op":"service.register","name":"goat2","port":%d,"key":"%s"}`, port, ident.B64.EncodeToString(key)), "registered")
	op(fmt.Sprintf(`{"op":"service.clients","gen":1,"clients":[{"id":"%s","noisePub":"%s"}]}`, strings.Repeat("a", 26), phone.NoisePub()), "clients")
	return &macNode{nodeID: d.NodeID(), noisePub: ident.B64.EncodeToString(id.NoisePub), direct: d.DirectAddr(), d: d, op: op}
}

// echoProgram is a goat2 program: it answers the node's local delivery proof (contract "Local delivery") and echoes.
func echoProgram(t *testing.T, key []byte) int {
	t.Helper()
	return goat2Program(t, key, func(c net.Conn, r *bufio.Reader) {
		io.Copy(c, r)
		c.(*net.TCPConn).CloseWrite()
	})
}

// goat2Program runs a goat2 program that answers the node's local delivery proof and hands every delivered stream,
// after its identity line, to serve; the connection closes when serve returns.
func goat2Program(t *testing.T, key []byte, serve func(c net.Conn, r *bufio.Reader)) int {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	mac := func(label string, parts ...[]byte) []byte {
		h := hmac.New(sha256.New, key)
		h.Write([]byte(label))
		for _, p := range parts {
			h.Write(p)
		}
		return h.Sum(nil)
	}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				r := bufio.NewReader(c)
				line1, err := r.ReadString('\n')
				if err != nil || !strings.HasPrefix(line1, "PENSVC/1 ") || len(line1) != 53 {
					return
				}
				nd, err := ident.B64.DecodeString(line1[9:52])
				if err != nil {
					return
				}
				ng := make([]byte, 32)
				rand.Read(ng)
				a := mac(state.Proto()+"-svc/1 goat2", nd, ng)
				if _, err := c.Write([]byte(ident.B64.EncodeToString(ng) + " " + ident.B64.EncodeToString(a) + "\n")); err != nil {
					return
				}
				if _, err := r.ReadBytes('\n'); err != nil { // the identity line
					return
				}
				serve(c, r)
			}()
		}
	}()
	return ln.Addr().(*net.TCPAddr).Port
}

// dialWithCache dials node's goat2 the way the goat-pen bridge does: LAN hints (lan) merged with the cache's, then
// Observe. It returns the open stream.
func dialWithCache(t *testing.T, c *DirectAddrCache, phone *Identity, nodeID, noisePub, lan, relayURL string) (*Stream, *Node) {
	t.Helper()
	node, err := NodeFromHints(nodeID, noisePub, lan+"\n"+c.Hints(nodeID, noisePub), relayURL)
	if err != nil {
		t.Fatal(err)
	}
	s, err := Dial(phone, node, "goat2", 10000)
	path := ""
	if err == nil {
		path = s.Path()
	}
	c.Observe(phone, node, path, RelayCloseCode(err))
	if err != nil {
		t.Fatalf("dial: %v", err)
	}
	return s, node
}

func TestFetchedRelaysPersistAndJoinNextDial(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, pub := cacheNode(t, "10.0.0.7:47021")
	cache := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))
	cache.fetchAnswer = func(*Identity, *Node, int) ([]string, []string, error) {
		return []string{"ws://10.0.0.7:47021"}, []string{"https://pen-relay.pos090001.workers.dev"}, nil
	}
	cache.Observe(phone, node, "relay", 0)
	cache.wait()
	again := NewDirectAddrCache(cache.path)
	got := again.RelayHints(node.nodeID, pub)
	if got != "https://pen-relay.pos090001.workers.dev" {
		t.Fatalf("reloaded relays = %q", got)
	}
	next, err := NodeFromHints(node.nodeID, pub, "", got+"\nhttps://goat2-pen-relay.pos090001.workers.dev")
	if err != nil {
		t.Fatal(err)
	}
	_, paths := next.paths()
	if len(paths) != 2 || paths[0] != got {
		t.Fatalf("next dial relays = %v", paths)
	}
	cache.now = func() time.Time { return time.Now().Add(time.Minute) }
	cache.fetchAnswer = func(*Identity, *Node, int) ([]string, []string, error) {
		return nil, []string{"https://evil.example"}, nil
	}
	cache.Observe(phone, node, "relay", 0)
	cache.wait()
	if got := NewDirectAddrCache(cache.path).RelayHints(node.nodeID, pub); got != "https://pen-relay.pos090001.workers.dev" {
		t.Fatalf("invalid answer cleared relays: %q", got)
	}
}

// Relays the node told the phone keep their own 7-day lifetime: later answers without relays keep the addresses fresh
// but never make the relays younger (review of #4127).
func TestRelaysANodeStoppedSendingExpireAfterSevenDays(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, pub := cacheNode(t, "10.0.0.7:47021")
	cache := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))
	start := time.Now()
	cache.now = func() time.Time { return start }
	cache.fetchAnswer = func(*Identity, *Node, int) ([]string, []string, error) {
		return []string{"ws://10.0.0.7:47021"}, []string{"https://pen-relay.pos090001.workers.dev"}, nil
	}
	cache.Observe(phone, node, "relay", 0)
	cache.wait()
	cache.fetchAnswer = func(*Identity, *Node, int) ([]string, []string, error) {
		return []string{"ws://10.0.0.7:47021"}, nil, nil
	}
	for day := 1; day <= 8; day++ {
		at := start.Add(time.Duration(day)*24*time.Hour + time.Minute)
		cache.now = func() time.Time { return at }
		cache.Observe(phone, node, "relay", 0)
		cache.wait()
	}
	if got := cache.RelayHints(node.nodeID, pub); got != "" {
		t.Fatalf("relays told 8 days ago still hinted: %q", got)
	}
	if got := cache.Hints(node.nodeID, pub); got == "" {
		t.Fatal("the fresh addresses were dropped with the stale relays")
	}
	if got := NewDirectAddrCache(cache.path).RelayHints(node.nodeID, pub); got != "" {
		t.Fatalf("reloaded stale relays: %q", got)
	}
}

// (1) A Mac host whose mDNS cannot reach the LAN: the phone's first connection goes over the relay, the node tells the
// phone its direct candidates on that authenticated session's node, and the second connection is direct.
func TestAPhonePairedToANodeWithoutMDNSDialsDirectlyOnTheSecondConnection(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, rs, phone)
	cache := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))

	first, _ := dialWithCache(t, cache, phone, mac.nodeID, mac.noisePub, "", rs.URL)
	if first.Path() != rs.URL {
		t.Fatalf("first connection Path() = %q, want the relay", first.Path())
	}
	roundTrip(t, first, "first")
	first.Close()
	cache.wait()
	if got, want := cache.Hints(mac.nodeID, mac.noisePub), "ws://"+mac.direct; got != want {
		t.Fatalf("cached hints = %q, want %q", got, want)
	}

	second, _ := dialWithCache(t, cache, phone, mac.nodeID, mac.noisePub, "", rs.URL)
	if second.Path() != relay.DirectLabel {
		t.Fatalf("second connection Path() = %q, want direct", second.Path())
	}
	roundTrip(t, second, "second")
	second.Close()

	// The entry survives a restart of the app (the file), bound to the node's key.
	again := NewDirectAddrCache(cache.path)
	if got := again.Hints(mac.nodeID, mac.noisePub); got != "ws://"+mac.direct {
		t.Fatalf("reloaded hints = %q", got)
	}
	other, _ := ident.Generate(rand.Reader)
	if got := again.Hints(mac.nodeID, ident.B64.EncodeToString(other.NoisePub)); got != "" {
		t.Fatalf("hints for another key = %q, want none", got)
	}
}

// oldNode answers like a node older than 1.5: a listed phone's service stream is echoed, every other stream (addrs
// included) is refused 4401 before message 2.
func oldNode(t *testing.T, ctx context.Context, rs *relaytest.Server, phone *Identity) *ident.Identity {
	t.Helper()
	node, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	up := relay.NewUplink(rs.URL, node)
	go up.Run(ctx)
	if err := rs.WaitOnline(ctx, node.NodeID()); err != nil {
		t.Fatal(err)
	}
	go func() {
		for {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			go func() {
				sec, err := session.Respond(ctx, conn, node, node.NodeID(), func(kind byte, remote []byte, p session.Payload) ([]byte, error) {
					if kind == session.KindSession && p.Stream == "service" && p.Name == "goat2" && ident.B64.EncodeToString(remote) == phone.NoisePub() {
						return nil, nil
					}
					return nil, &relay.CloseError{Code: wire.CodeNotAdmitted}
				})
				if err != nil {
					return
				}
				r, w := io.Pipe()
				stream.Splice(ctx, sec, r, w, w.Close)
			}()
		}
	}()
	return node
}

// (2) A node that does not know the addrs stream: the phone stays on the relay, no error reaches the caller, and
// nothing is cached.
func TestAnOldNodeWithoutTheAddrsStreamLeavesThePhoneOnTheRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node := oldNode(t, ctx, rs, phone)
	nid, pub := node.NodeID(), ident.B64.EncodeToString(node.NoisePub)
	cache := NewDirectAddrCache("")
	for i := range 2 {
		s, _ := dialWithCache(t, cache, phone, nid, pub, "", rs.URL)
		if s.Path() != rs.URL {
			t.Fatalf("connection %d Path() = %q, want the relay", i, s.Path())
		}
		roundTrip(t, s, "old")
		s.Close()
		cache.wait()
		if cache.Len() != 0 || cache.Hints(nid, pub) != "" {
			t.Fatalf("connection %d cached %q", i, cache.Hints(nid, pub))
		}
		cache.lastAsk = map[string]askHistory{} // ask again on the next connection
	}
	n, _ := NodeFromHints(nid, pub, "", rs.URL)
	if _, err := FetchDirectAddrs(phone, n, 5000); RelayCloseCode(err) != CloseCodeNotAdmitted {
		t.Fatalf("FetchDirectAddrs from an old node: %v, want its 4401", err)
	}
}

// (3) A cached address the node no longer answers on (here a socket that accepts and never replies): the dial falls
// back to the relay within the race's bound, the stale entry is dropped, and the node's current candidates replace it.
func TestAStaleCachedAddressFallsBackToTheRelayAndIsDropped(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, rs, phone)
	silent, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer silent.Close()
	go func() {
		for {
			c, err := silent.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); io.Copy(io.Discard, c) }()
		}
	}()
	stale := "ws://" + silent.Addr().String()
	cache := NewDirectAddrCache("")
	cache.entries[mac.nodeID] = directEntry{Node: mac.nodeID, Key: mac.noisePub, Addrs: []string{stale}, At: time.Now().UnixMilli()}
	// The first ask after the relay win gets no answer, so only the drop can clear the stale entry.
	ask := cache.fetch
	cache.fetch = func(*Identity, *Node, int) ([]string, error) { return nil, errors.New("no answer") }

	start := time.Now()
	s, node := dialWithCache(t, cache, phone, mac.nodeID, mac.noisePub, "", rs.URL)
	took := time.Since(start)
	if s.Path() != rs.URL {
		t.Fatalf("Path() = %q, want the relay", s.Path())
	}
	if node.DirectAddrs() != stale {
		t.Fatalf("the race had %q, want the stale entry %q", node.DirectAddrs(), stale)
	}
	// The relays wait 100 ms for the direct candidates (pathrace.directHeadStart); then a loopback relay answers at once.
	if took > 3*time.Second {
		t.Fatalf("fell back to the relay after %v", took)
	}
	roundTrip(t, s, "past-the-stale")
	s.Close()
	cache.wait()
	if got := cache.Hints(mac.nodeID, mac.noisePub); got != "" {
		t.Fatalf("hints after the relay win = %q, want the stale entry dropped", got)
	}

	// The next connection (on the relay: nothing cached) asks the node and caches its current candidates.
	cache.fetch = ask
	cache.lastAsk = map[string]askHistory{}
	s, _ = dialWithCache(t, cache, phone, mac.nodeID, mac.noisePub, "", rs.URL)
	s.Close()
	cache.wait()
	if got, want := cache.Hints(mac.nodeID, mac.noisePub), "ws://"+mac.direct; got != want {
		t.Fatalf("hints after the next connection = %q, want the node's current %q", got, want)
	}
}

// cacheNode makes a Node for cache tests (no network).
func cacheNode(t *testing.T, direct ...string) (*Node, string) {
	t.Helper()
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pub := ident.B64.EncodeToString(id.NoisePub)
	n, err := NodeFromHints(id.NodeID(), pub, strings.Join(direct, "\n"), "https://relay.example")
	if err != nil {
		t.Fatal(err)
	}
	return n, pub
}

// (4) The cache holds at most 256 nodes, forgets entries after 7 days, forgets a node that refused the phone (4401),
// drops a node on Forget (unpair) and everything on Clear (removing its file), never stores an ask that was in flight
// across a Forget, and asks one node at most once per 30 s.
func TestTheCacheIsBoundedExpiresAndIsClearedOnUnpair(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	path := filepath.Join(t.TempDir(), "direct.json")
	now := time.Now().Add(-10 * time.Minute)
	c := NewDirectAddrCache(path)
	c.now = func() time.Time { return now }
	asks := 0
	release := make(chan struct{})
	var hold bool
	c.fetch = func(_ *Identity, n *Node, _ int) ([]string, error) {
		asks++
		if hold {
			<-release
		}
		return []string{"ws://10.0.0.7:47021"}, nil
	}
	phone, _ := NewIdentity()

	var nodes []*Node
	for range directCacheMaxNodes + 8 {
		n, _ := cacheNode(t)
		nodes = append(nodes, n)
		c.Observe(phone, n, "https://relay.example", 0)
		c.wait()
		now = now.Add(time.Second)
	}
	if c.Len() != directCacheMaxNodes {
		t.Fatalf("Len() = %d, want the bound %d", c.Len(), directCacheMaxNodes)
	}
	if c.Hints(nodes[0].nodeID, ident.B64.EncodeToString(nodes[0].noisePub)) != "" {
		t.Fatal("the entry fetched longest ago survived the bound")
	}
	last := nodes[len(nodes)-1]
	lastPub := ident.B64.EncodeToString(last.noisePub)
	if c.Hints(last.nodeID, lastPub) != "ws://10.0.0.7:47021" {
		t.Fatal("the newest entry is missing")
	}
	if fi, err := os.Stat(path); err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("cache file: %v, %v", fi, err)
	}

	// A second relay win right away asks no more (30 s gap); after the gap it asks again.
	before := asks
	c.Observe(phone, last, "https://relay.example", 0)
	c.wait()
	if asks != before {
		t.Fatalf("asked %d more times within the gap", asks-before)
	}
	now = now.Add(directRefreshGap)
	c.Observe(phone, last, "https://relay.example", 0)
	c.wait()
	if asks != before+1 {
		t.Fatalf("asked %d times after the gap, want 1", asks-before)
	}
	// A direct win with a fresh entry asks nothing.
	now = now.Add(directRefreshGap)
	c.Observe(phone, last, relay.DirectLabel, 0)
	c.wait()
	if asks != before+1 {
		t.Fatal("a direct win with a fresh entry asked again")
	}

	// The node refused this phone: forgotten.
	c.Observe(phone, last, "", CloseCodeNotAdmitted)
	if c.Hints(last.nodeID, lastPub) != "" {
		t.Fatal("a 4401 kept the entry")
	}
	// A failure without the node's refusal keeps the entries.
	n1 := nodes[len(nodes)-2]
	c.Observe(phone, n1, "", CloseCodeOffline)
	if c.Hints(n1.nodeID, ident.B64.EncodeToString(n1.noisePub)) == "" {
		t.Fatal("a 4404 dropped the entry")
	}
	// Backlog P2 (contract v1.15): GOAT on the node is not registered right now (it quit, crashed, is updating or
	// restarting). That passes, so the entry stays; the node's unlisted answer forgets it.
	n1Pub := ident.B64.EncodeToString(n1.noisePub)
	unregistered := &relayOpenError{code: CloseCodeNotAdmitted, sentinel: ErrNotRegistered, also: ErrNotAdmitted, message: "unregistered"}
	c.ObserveDialResult(c.Epoch(), phone, n1, "", unregistered)
	if c.Hints(n1.nodeID, n1Pub) == "" {
		t.Fatal("the node's unregistered answer dropped the entry")
	}
	unlisted := &relayOpenError{code: CloseCodeNotAdmitted, sentinel: ErrNotListed, also: ErrNotAdmitted, message: "unlisted"}
	c.ObserveDialResult(c.Epoch(), phone, n1, "", unlisted)
	if c.Hints(n1.nodeID, n1Pub) != "" {
		t.Fatal("the node's unlisted answer kept the entry")
	}

	// Unpair while an ask is in flight: the ask's answer is not stored.
	hold = true
	now = now.Add(directRefreshGap)
	c.Observe(phone, last, "https://relay.example", 0)
	c.Forget(last.nodeID)
	close(release)
	c.wait()
	if c.Hints(last.nodeID, lastPub) != "" {
		t.Fatal("an ask in flight across Forget was stored")
	}
	hold = false

	// Expiry: the reloaded file drops entries older than 7 days.
	reloaded := NewDirectAddrCache(path)
	reloaded.now = func() time.Time { return now.Add(directCacheTTL) }
	if reloaded.Len() != 0 {
		t.Fatalf("Len() after the TTL = %d", reloaded.Len())
	}
	reloaded.wait() // a read writes the file in the background: a dial never waits for storage
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("an empty cache left its file: %v", err)
	}

	c.Clear()
	if c.Len() != 0 {
		t.Fatal("Clear kept entries")
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("Clear left the file: %v", err)
	}
}

// A file entry that is damaged, names a public address, or comes from the future is not loaded.
func TestTheCacheLoadsOnlyWellFormedEntries(t *testing.T) {
	path := filepath.Join(t.TempDir(), "direct.json")
	good, goodPub := cacheNode(t)
	bad, badPub := cacheNode(t)
	future, futurePub := cacheNode(t)
	now := time.Now().Add(-10 * time.Minute).UnixMilli()
	f := directFile{V: 1, Nodes: []directEntry{
		{Node: good.nodeID, Key: goodPub, Addrs: []string{"ws://192.168.1.20:47021"}, At: now},
		{Node: bad.nodeID, Key: badPub, Addrs: []string{"ws://8.8.8.8:47021"}, At: now},
		{Node: future.nodeID, Key: futurePub, Addrs: []string{"ws://10.0.0.1:47021"}, At: now + time.Hour.Milliseconds()},
	}}
	b, _ := json.Marshal(f)
	if err := os.WriteFile(path, b, 0o600); err != nil {
		t.Fatal(err)
	}
	c := NewDirectAddrCache(path)
	if c.Len() != 1 || c.Hints(good.nodeID, goodPub) != "ws://192.168.1.20:47021" {
		t.Fatalf("loaded %d entries: %v", c.Len(), c.entries)
	}
	if err := os.WriteFile(path, []byte("not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	if NewDirectAddrCache(path).Len() != 0 {
		t.Fatal("a damaged file gave entries")
	}
}

// TestMeasureSecondConnection prints the time from Dial to the first echoed byte of a phone's second connection to a
// Mac-like node (mDNS off, so LAN discovery finds nothing), on loopback with the relay holding each client message
// 40 ms: before this change it goes over the relay, after it the node's answer from the first connection makes it
// direct. It only measures; run it with GOAT2_PEN_MEASURE=1 go test -run TestMeasureSecondConnection -v ./mobile.
func TestMeasureSecondConnection(t *testing.T) {
	if os.Getenv("GOAT2_PEN_MEASURE") != "1" {
		t.Skip("measurement only: set GOAT2_PEN_MEASURE=1")
	}
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.ForwardDelay = 40 * time.Millisecond
	rs.Start()
	defer rs.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, rs, phone)
	ttfb := func(hints string) (time.Duration, string) {
		node, err := NodeFromHints(mac.nodeID, mac.noisePub, hints, rs.URL)
		if err != nil {
			t.Fatal(err)
		}
		start := time.Now()
		d, err := Dial(phone, node, "goat2", 10000)
		if err != nil {
			t.Fatal(err)
		}
		defer d.Close()
		if err := d.Send([]byte("x")); err != nil {
			t.Fatal(err)
		}
		if _, err := d.Recv(); err != nil {
			t.Fatal(err)
		}
		return time.Since(start), d.Path()
	}
	cache := NewDirectAddrCache("")
	first, _ := dialWithCache(t, cache, phone, mac.nodeID, mac.noisePub, "", rs.URL)
	first.Close()
	cache.wait()
	learned := cache.Hints(mac.nodeID, mac.noisePub)
	if learned == "" {
		t.Fatal("the node told the phone nothing")
	}
	const runs = 21
	median := func(name, hints string) {
		var ds []time.Duration
		path := ""
		for range runs {
			d, p := ttfb(hints)
			ds = append(ds, d)
			path = p
		}
		slices.Sort(ds)
		t.Logf("%-58s median %6.1f ms  p90 %6.1f ms  path %s", name, ms(ds[runs/2]), ms(ds[runs*9/10]), path)
	}
	median("second connection, relay only (before: no addrs stream)", "")
	median("second connection, the node's answer cached (after)", learned)
}

// A dial that was under way when the phone unpaired the node (Forget) or cleared everything (Clear) neither asks nor
// stores anything when it ends, so the cleared cache stays clear.
func TestADialThatEndsAfterForgetOrClearDoesNotRefillTheCache(t *testing.T) {
	c := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))
	asks := 0
	c.fetch = func(*Identity, *Node, int) ([]string, error) { asks++; return []string{"ws://10.0.0.7:47021"}, nil }
	phone, _ := NewIdentity()
	n, pub := cacheNode(t, "10.0.0.7:47021")
	for _, unpair := range []func(){func() { c.Forget(n.nodeID) }, c.Clear} {
		epoch := c.Epoch() // the dial starts
		unpair()           // the phone unpairs while it runs
		c.ObserveDial(epoch, phone, n, "https://relay.example", 0)
		c.ObserveDial(epoch, phone, n, relay.DirectLabel, 0)
		c.wait()
		if asks != 0 || c.Hints(n.nodeID, pub) != "" || c.Len() != 0 {
			t.Fatalf("a dial from before the unpair asked %d times, cached %q", asks, c.Hints(n.nodeID, pub))
		}
	}
	// A dial that starts afterwards asks as usual.
	c.Observe(phone, n, "https://relay.example", 0)
	c.wait()
	if asks != 1 || c.Hints(n.nodeID, pub) == "" {
		t.Fatalf("a dial after the unpair asked %d times", asks)
	}
}

// When lastAsk reaches its bound, only asks older than the gap leave: a node asked a moment ago keeps its 30 s gap.
func TestAskTimesWithinTheGapSurviveChurnPastTheBound(t *testing.T) {
	now := time.Now().Add(-10 * time.Minute)
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	asked := map[string]int{}
	c.fetch = func(_ *Identity, n *Node, _ int) ([]string, error) {
		asked[n.nodeID]++
		return nil, errors.New("no answer")
	}
	phone, _ := NewIdentity()
	for range maxAskTimes - 1 {
		n, _ := cacheNode(t)
		c.Observe(phone, n, "https://relay.example", 0)
		c.wait()
	}
	now = now.Add(directRefreshGap) // those asks expire
	first, _ := cacheNode(t)
	c.Observe(phone, first, "https://relay.example", 0) // the map is now full
	c.wait()
	now = now.Add(time.Second)
	next, _ := cacheNode(t)
	c.Observe(phone, next, "https://relay.example", 0) // adding one more prunes
	c.wait()
	if len(c.lastAsk) > maxAskTimes {
		t.Fatalf("lastAsk holds %d, bound %d", len(c.lastAsk), maxAskTimes)
	}
	now = now.Add(time.Second)
	c.Observe(phone, first, "https://relay.example", 0)
	c.wait()
	if asked[first.nodeID] != 1 {
		t.Fatalf("first node asked %d times within the gap", asked[first.nodeID])
	}
}

// A write of the cache file (Forget, Clear, an answer stored, an expired entry dropped) may meet slow storage; the
// reads every dial makes (Hints, RelayHints) must not wait for it.
func TestDirectAddrCacheReadsDoNotWaitForAFileWrite(t *testing.T) {
	c := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))
	entered, release := make(chan struct{}), make(chan struct{})
	c.writeFile = func(path string, data []byte) error {
		select {
		case <-entered:
		default:
			close(entered)
		}
		<-release
		return writeDirectFile(path, data)
	}
	cleared := make(chan struct{})
	go func() { c.Clear(); close(cleared) }()
	select {
	case <-entered:
	case <-time.After(10 * time.Second):
		t.Fatal("Clear never wrote the cache file")
	}
	read := make(chan struct{})
	go func() { c.Hints("node", "key"); c.RelayHints("node", "key"); close(read) }()
	select {
	case <-read:
	case <-time.After(time.Second):
		close(release)
		<-cleared
		t.Fatal("Hints waited for a cache file write in progress")
	}
	close(release)
	<-cleared
}

// Durable v1 files keep at most directCachePersistMaxNodes (32) newest entries while RAM holds up to
// directCacheMaxNodes (256), so a rollback to a 32-cap reader followed by Forget and upgrade within TTL
// can never resurrect a forgotten node.
func TestDirectAddrCachePersistsAtMost32NewestForRollbackSafety(t *testing.T) {
	path := filepath.Join(t.TempDir(), "direct.json")
	c := NewDirectAddrCache(path)
	now := time.Now().Add(-10 * time.Minute)
	c.now = func() time.Time { return now }
	c.fetch = func(_ *Identity, _ *Node, _ int) ([]string, error) {
		return []string{"ws://10.0.0.9:47021"}, nil
	}
	phone, _ := NewIdentity()

	const total = directCachePersistMaxNodes + 12
	nodes := make([]*Node, 0, total)
	for range total {
		n, _ := cacheNode(t)
		nodes = append(nodes, n)
		c.Observe(phone, n, "https://relay.example", 0)
		c.wait()
		now = now.Add(time.Second)
	}
	c.persists.Wait()

	if c.Len() != total {
		t.Fatalf("RAM Len() = %d, want %d", c.Len(), total)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read cache file: %v", err)
	}
	var f directFile
	if err := json.Unmarshal(raw, &f); err != nil {
		t.Fatalf("unmarshal cache file: %v", err)
	}
	if len(f.Nodes) != directCachePersistMaxNodes {
		t.Fatalf("persisted nodes = %d, want %d", len(f.Nodes), directCachePersistMaxNodes)
	}
	// Oldest node was evicted from the durable file, so a reload after forgetting it never resurrects it.
	oldest := nodes[0]
	oldestPub := ident.B64.EncodeToString(oldest.noisePub)
	reloaded := NewDirectAddrCache(path)
	reloaded.now = func() time.Time { return now }
	if reloaded.Hints(oldest.nodeID, oldestPub) != "" {
		t.Fatal("oldest node beyond durable v1 cap survived into reloaded cache")
	}
	newest := nodes[len(nodes)-1]
	newestPub := ident.B64.EncodeToString(newest.noisePub)
	if reloaded.Hints(newest.nodeID, newestPub) != "ws://10.0.0.9:47021" {
		t.Fatal("newest node missing from reloaded durable v1 cache")
	}
}

// A relay win that raced stale cached addresses must still drop those stale hints even while empty-answer
// refresh cooldown suppresses scheduling another background fetch.
func TestObserveSharedDropsRacedAddrsEvenWhileCooling(t *testing.T) {
	c := NewDirectAddrCache("")
	now := time.Now().Add(-10 * time.Minute)
	c.now = func() time.Time { return now }
	node, _ := cacheNode(t)
	phone, _ := NewIdentity()
	pub := ident.B64.EncodeToString(node.noisePub)
	phonePub := phone.NoisePub()

	// Record an empty answer so this node enters empty-answer cooldown.
	tok0 := c.DialToken(node.nodeID)
	res0 := c.ObserveShared(tok0, node.nodeID, pub, phonePub, SharedWinnerRelay, "", false)
	if res0 == "" {
		t.Fatal("expected initial refresh reservation")
	}
	c.CompleteShared(res0, tok0, node.nodeID, pub, phonePub, true, "", "")

	// Seed a stale direct entry as if discovered earlier, then report a relay win that raced it.
	c.mu.Lock()
	c.entries[node.nodeID] = directEntry{
		Node:  node.nodeID,
		Key:   pub,
		Addrs: []string{"ws://10.0.0.8:47021"},
		At:    now.UnixMilli(),
	}
	c.mu.Unlock()
	now = now.Add(time.Second)
	tok1 := c.DialToken(node.nodeID)
	res1 := c.ObserveShared(tok1, node.nodeID, pub, phonePub, SharedWinnerRelay, "ws://10.0.0.8:47021", false)
	if res1 != "" {
		t.Fatalf("expected cooldown to suppress refresh reservation, got %q", res1)
	}
	if got := c.Hints(node.nodeID, pub); got != "" {
		t.Fatalf("stale raced hint survived while cooling: %q", got)
	}
}
