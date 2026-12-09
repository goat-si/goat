package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"reflect"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// fakeTailscale is Tailscale's CLI for the serve commands the Windows tailnet backend runs: "serve status --json"
// prints cfg, "serve --bg --tcp=P tcp://T" adds a TCP forward, "serve --tcp=P off" removes one. Every call is kept.
type fakeTailscale struct {
	mu     sync.Mutex
	cfg    serveConfig
	calls  []string
	broken error
}

func (f *fakeTailscale) run(_ context.Context, args ...string) ([]byte, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	line := strings.Join(args, " ")
	f.calls = append(f.calls, line)
	if f.broken != nil {
		return nil, f.broken
	}
	switch {
	case line == "serve status --json":
		return json.Marshal(f.cfg)
	case len(args) == 4 && args[0] == "serve" && args[1] == "--bg" && strings.HasPrefix(args[2], "--tcp=") && strings.HasPrefix(args[3], "tcp://"):
		port := strings.TrimPrefix(args[2], "--tcp=")
		if _, taken := f.cfg.TCP[port]; taken {
			return nil, errors.New("port already in use")
		}
		if f.cfg.TCP == nil {
			f.cfg.TCP = map[string]*serveTCPHandler{}
		}
		f.cfg.TCP[port] = &serveTCPHandler{TCPForward: strings.TrimPrefix(args[3], "tcp://")}
		return nil, nil
	case len(args) == 3 && args[0] == "serve" && strings.HasPrefix(args[1], "--tcp=") && args[2] == "off":
		delete(f.cfg.TCP, strings.TrimPrefix(args[1], "--tcp="))
		return nil, nil
	}
	return nil, errors.New("unexpected tailscale command: " + line)
}

func (f *fakeTailscale) config() serveConfig {
	f.mu.Lock()
	defer f.mu.Unlock()
	b, _ := json.Marshal(f.cfg)
	var c serveConfig
	json.Unmarshal(b, &c)
	return c
}

func (f *fakeTailscale) set(c serveConfig) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.cfg = c
}

// took returns the calls since the last one and forgets them.
func (f *fakeTailscale) took() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	out := f.calls
	f.calls = nil
	return out
}

func asWindows(t *testing.T) {
	t.Helper()
	old := goos
	goos = "windows"
	t.Cleanup(func() { goos = old })
}

// windowsTailnetNode is a Windows machine on Tailscale (tailnetIfaces) whose listens are faked and whose Tailscale CLI
// is ts; prepare runs on its state folder before it starts.
func windowsTailnetNode(t *testing.T, ctx context.Context, rs *relaytest.Server, ts *fakeTailscale, prepare func(*state.Store), set func(*Options)) (*node, *fakeListens) {
	t.Helper()
	asWindows(t)
	st := shortDir(t)
	id := identity(t, st, rs.URL, "win")
	if _, err := mesh.Found(st, id, "win", 1); err != nil {
		t.Fatal(err)
	}
	if prepare != nil {
		prepare(st)
	}
	fl := &fakeListens{}
	n := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectLAN = ":47021"
		o.InterfaceAddrs = tailnetIfaces
		o.ListenTCP = fl.listen
		o.TailscaleCLI = ts.run
		o.TailnetEvery = time.Hour
		if set != nil {
			set(o)
		}
	})
	return n, fl
}

func ownerFileExists(n *node) bool {
	_, err := os.Stat(n.d.st.Path(serveOwnerFile))
	return err == nil
}

// A user's own serve config on other ports (HTTPS on 443 with its web handler).
func usersOwnServe() serveConfig {
	return serveConfig{
		TCP: map[string]*serveTCPHandler{"443": {HTTPS: true}},
		Web: map[string]json.RawMessage{"win.tail1234.ts.net:443": json.RawMessage(`{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3000"}}}`)},
	}
}

// Windows tailnet mode listens on loopback only and puts GOAT's tailscale serve route in front of it: the backend
// listener is 127.0.0.1, the advertised endpoints are the Tailscale addresses the route covers. Mode off removes the
// route GOAT added and only that one; the user's own serve config on other ports is never touched.
func TestWindowsTailnetFrontsTheLoopbackBackendWithTailscaleServe(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	ts := &fakeTailscale{cfg: usersOwnServe()}
	a, fl := windowsTailnetNode(t, ctx, rs, ts, nil, nil)
	if got := ts.took(); len(got) != 0 {
		t.Fatalf("a node started off ran tailscale %v", got)
	}

	res := directSetMode(t, ctx, a, DirectModeTailnet)
	if binds := fl.taken(); !slices.Equal(binds, []string{"127.0.0.1:47021"}) {
		t.Fatalf("Windows tailnet bound %v, want only the loopback backend", binds)
	}
	want := []string{"serve status --json", "serve --bg --tcp=47021 tcp://127.0.0.1:47021", "serve status --json"}
	if got := ts.took(); !slices.Equal(got, want) {
		t.Fatalf("tailscale calls %q, want %q", got, want)
	}
	if res.DirectMode != DirectModeTailnet || res.Direct != "100.101.1.2:47021" || res.DirectError != "" {
		t.Fatalf("direct.set tailnet answered %+v", res)
	}
	if !ownerFileExists(a) {
		t.Fatal("the route GOAT added is not recorded")
	}
	if b := a.d.backendListeners(); len(b) != 1 || b[0].String() != "127.0.0.1:47021" {
		t.Fatalf("backend listeners %v, want 127.0.0.1:47021", b)
	}
	advertised := "100.101.1.2:47021,[fd7a:115c:a1e0::2]:47021"
	if got := strings.Join(a.d.advertisedEndpoints(), ","); got != advertised {
		t.Fatalf("advertised %q, want %q", got, advertised)
	}
	if got := strings.Join(a.d.directCandidates(), ","); got != advertised {
		t.Fatalf("phone candidates %q, want %q", got, advertised)
	}
	waitPublished(t, a, advertised)
	cfg := ts.config()
	if h := cfg.TCP["47021"]; h == nil || *h != (serveTCPHandler{TCPForward: "127.0.0.1:47021"}) {
		t.Fatalf("serve config after setup: %+v", cfg.TCP)
	}

	off := directSetMode(t, ctx, a, DirectModeOff)
	if got := ts.took(); !slices.Equal(got, []string{"serve status --json", "serve --tcp=47021 off"}) {
		t.Fatalf("teardown ran %q", got)
	}
	if off.Direct != "off" || len(a.d.backendListeners()) != 0 || len(a.d.advertisedEndpoints()) != 0 {
		t.Fatalf("off: answer %+v, listeners %v, advertised %v", off, a.d.backendListeners(), a.d.advertisedEndpoints())
	}
	if ownerFileExists(a) {
		t.Fatal("the removed route is still recorded")
	}
	if got := ts.config(); !reflect.DeepEqual(got, usersOwnServe()) {
		t.Fatalf("teardown changed the user's serve config: %+v", got)
	}
	waitPublished(t, a, "")

	// Back to tailnet and then lan: lan has no listener on Windows, and the route goes with tailnet.
	directSetMode(t, ctx, a, DirectModeTailnet)
	ts.took()
	lan := directSetMode(t, ctx, a, DirectModeLAN)
	if lan.Direct != "failed" || lan.DirectError != errRelayOnly {
		t.Fatalf("lan on Windows answered %+v", lan)
	}
	if _, present := ts.config().TCP["47021"]; present || ownerFileExists(a) {
		t.Fatal("tailnet -> lan left GOAT's route behind")
	}

	// The run's end removes the route too.
	directSetMode(t, ctx, a, DirectModeTailnet)
	a.d.endDirect()
	if _, present := ts.config().TCP["47021"]; present || ownerFileExists(a) {
		t.Fatal("the end of the run left GOAT's route behind")
	}
}

// Protect existing, reject new: whatever Tailscale already serves on the direct port (a forward elsewhere, the same
// forward with the PROXY protocol, HTTPS, a web handler, a Funnel, a foreground serve) is left exactly as it is; the
// node adds no route, closes its loopback backend, advertises nothing and says why.
func TestWindowsTailnetNeverOverwritesAForeignServeHandler(t *testing.T) {
	foreign := map[string]serveConfig{
		"forward elsewhere": {TCP: map[string]*serveTCPHandler{"47021": {TCPForward: "127.0.0.1:8080"}}},
		"proxy protocol":    {TCP: map[string]*serveTCPHandler{"47021": {TCPForward: "127.0.0.1:47021", ProxyProtocol: 2}}},
		"tls terminated":    {TCP: map[string]*serveTCPHandler{"47021": {TCPForward: "127.0.0.1:47021", TerminateTLS: "win.tail1234.ts.net"}}},
		"https":             {TCP: map[string]*serveTCPHandler{"47021": {HTTPS: true}}},
		"web handler":       {Web: map[string]json.RawMessage{"win.tail1234.ts.net:47021": json.RawMessage(`{}`)}},
		"funnel":            {AllowFunnel: map[string]bool{"win.tail1234.ts.net:47021": true}},
		"foreground":        {Foreground: map[string]*serveConfig{"session1": {TCP: map[string]*serveTCPHandler{"47021": {TCPForward: "127.0.0.1:47021"}}}}},
	}
	for name, cfg := range foreign {
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			ts := &fakeTailscale{}
			ts.set(cfg)
			before := ts.config()
			a, _ := windowsTailnetNode(t, ctx, rs, ts, nil, nil)
			res := directSetMode(t, ctx, a, DirectModeTailnet)
			if res.Direct != "failed" || !strings.Contains(res.DirectError, "already has a handler on TCP port 47021 that GOAT did not set up") {
				t.Fatalf("direct.set tailnet answered %+v", res)
			}
			for _, call := range ts.took() {
				if call != "serve status --json" {
					t.Fatalf("ran %q against a foreign handler", call)
				}
			}
			if got := ts.config(); !reflect.DeepEqual(got, before) {
				t.Fatalf("serve config changed: %+v, was %+v", got, before)
			}
			if b := a.d.backendListeners(); len(b) != 0 {
				t.Fatalf("the loopback backend stayed open: %v", b)
			}
			if adv := a.d.advertisedEndpoints(); len(adv) != 0 {
				t.Fatalf("advertised %v without a route", adv)
			}
			if ownerFileExists(a) {
				t.Fatal("a refused route is recorded as GOAT's")
			}
			// Off afterwards touches nothing either.
			directSetMode(t, ctx, a, DirectModeOff)
			for _, call := range ts.took() {
				if call != "serve status --json" {
					t.Fatalf("off ran %q against a foreign handler", call)
				}
			}
			if got := ts.config(); !reflect.DeepEqual(got, before) {
				t.Fatalf("off changed the serve config: %+v", got)
			}
		})
	}
}

// A route GOAT added that someone replaced since is theirs: the teardown leaves it and forgets it, and the tailnet
// watcher's recheck drops the frontends and reports the conflict.
func TestWindowsTailnetLeavesARouteReplacedOutsideGOAT(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	ts := &fakeTailscale{}
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a, _ := windowsTailnetNode(t, ctx, rs, ts, nil, func(o *Options) { o.Now = clk.now })
	directSetMode(t, ctx, a, DirectModeTailnet)
	waitPublished(t, a, "100.101.1.2:47021,[fd7a:115c:a1e0::2]:47021")
	replaced := serveConfig{TCP: map[string]*serveTCPHandler{"47021": {TCPForward: "127.0.0.1:9999"}}}
	ts.set(replaced)
	ts.took()

	var w tailnetWatch
	a.d.tailnetStep(ctx, &w)
	if got := ts.took(); len(got) != 0 {
		t.Fatalf("rechecked before serveRecheck: %q", got)
	}
	clk.advance(serveRecheck)
	a.d.tailnetStep(ctx, &w)
	for _, call := range ts.took() {
		if call != "serve status --json" {
			t.Fatalf("the recheck ran %q against the replaced route", call)
		}
	}
	state, failure, _ := a.d.directReport()
	if state != "failed" || !strings.Contains(failure, "already has a handler on TCP port 47021") {
		t.Fatalf("after the replacement: %q %q", state, failure)
	}
	waitPublished(t, a, "")
	if ownerFileExists(a) {
		t.Fatal("the replaced route is still recorded as GOAT's")
	}
	directSetMode(t, ctx, a, DirectModeOff)
	if got := ts.config(); !reflect.DeepEqual(got, replaced) {
		t.Fatalf("off changed the replaced route: %+v", got)
	}
}

// A route an earlier run added and could not remove (it stopped first) is removed at the next start in off mode, and
// adopted (and so removed later) at a start in tailnet mode; an identical route the user added is used but never
// removed.
func TestWindowsServeRouteOfAnEarlierRun(t *testing.T) {
	ours := func() serveConfig {
		return serveConfig{TCP: map[string]*serveTCPHandler{"47021": {TCPForward: "127.0.0.1:47021"}}}
	}
	recorded := func(st *state.Store) {
		if err := st.WriteJSON(serveOwnerFile, serveOwner{Port: 47021, Target: "127.0.0.1:47021"}, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	t.Run("off start removes it", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		rs := relaytest.New()
		defer rs.Close()
		ts := &fakeTailscale{}
		ts.set(ours())
		a, _ := windowsTailnetNode(t, ctx, rs, ts, recorded, nil)
		if _, present := ts.config().TCP["47021"]; present || ownerFileExists(a) {
			t.Fatalf("the earlier run's route stayed: %+v", ts.config())
		}
	})
	t.Run("tailnet start adopts it", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		rs := relaytest.New()
		defer rs.Close()
		ts := &fakeTailscale{}
		ts.set(ours())
		a, _ := windowsTailnetNode(t, ctx, rs, ts, recorded, func(o *Options) { o.DirectMode = DirectModeTailnet })
		for _, call := range ts.took() {
			if strings.Contains(call, "--bg") || strings.HasSuffix(call, " off") {
				t.Fatalf("adopting ran %q", call)
			}
		}
		waitPublished(t, a, "100.101.1.2:47021,[fd7a:115c:a1e0::2]:47021")
		directSetMode(t, ctx, a, DirectModeOff)
		if _, present := ts.config().TCP["47021"]; present {
			t.Fatal("the adopted route was not removed")
		}
	})
	t.Run("the user's identical route stays", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		rs := relaytest.New()
		defer rs.Close()
		ts := &fakeTailscale{}
		ts.set(ours())
		a, _ := windowsTailnetNode(t, ctx, rs, ts, nil, nil)
		directSetMode(t, ctx, a, DirectModeTailnet)
		waitPublished(t, a, "100.101.1.2:47021,[fd7a:115c:a1e0::2]:47021")
		directSetMode(t, ctx, a, DirectModeOff)
		if got := ts.config(); !reflect.DeepEqual(got, ours()) {
			t.Fatalf("the user's route was removed: %+v", got)
		}
		for _, call := range ts.took() {
			if strings.HasSuffix(call, " off") || strings.Contains(call, "--bg") {
				t.Fatalf("ran %q on the user's route", call)
			}
		}
	})
}

// Without a usable Tailscale CLI the node stays relay only, closes its loopback backend and says why.
func TestWindowsTailnetWithoutTailscaleServe(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	ts := &fakeTailscale{broken: errors.New("exec: \"tailscale\": executable file not found")}
	a, _ := windowsTailnetNode(t, ctx, rs, ts, nil, nil)
	res := directSetMode(t, ctx, a, DirectModeTailnet)
	if res.Direct != "failed" || !strings.HasPrefix(res.DirectError, "tailscale serve is not available") {
		t.Fatalf("direct.set tailnet answered %+v", res)
	}
	if len(a.d.backendListeners()) != 0 || len(a.d.advertisedEndpoints()) != 0 || ownerFileExists(a) {
		t.Fatalf("listeners %v advertised %v", a.d.backendListeners(), a.d.advertisedEndpoints())
	}
	// A refusal is not asked again on every watcher pass.
	var w tailnetWatch
	ts.took()
	for i := 0; i < 3; i++ {
		a.d.tailnetStep(ctx, &w)
	}
	if got := ts.took(); len(got) != 0 {
		t.Fatalf("the watcher asked Tailscale again at once: %q", got)
	}
}
