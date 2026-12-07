package daemon

import (
	"context"
	"errors"
	"net"
	"net/http"
	"runtime"
	"sync"
	"sync/atomic"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
)

// directState is the node's direct listener. One listener runs at a time; each open gets a new generation, so the
// goroutines of a listener that was closed can never clear the state of the one that replaced it.
type directState struct {
	mu   sync.Mutex
	addr string
	// gen counts opens; a listener's goroutines touch addr only while gen is still theirs.
	gen uint64
	// stop ends the current listener (its HTTP server and every upgraded socket); done closes once they are gone.
	stop context.CancelFunc
	done chan struct{}
	// failed is the last open's error while no listener runs.
	failed string
	// runCtx is the daemon run's context, kept so direct.set can open a listener after startup.
	runCtx context.Context
	// controlled is set by the first direct.set: from then on mDNS follows the listener (docs/design/pen-lan-off.md).
	controlled bool
	// stopping is set under op when the run ends: no direct.set opens, starts mDNS or spawns after it.
	stopping bool
	// op serializes startup, opens, closes and the run's end.
	op sync.Mutex
	// addrsQueued is set while the addrs worker runs; addrsDirty asks it for another pass (kickAddrsLocked).
	addrsQueued atomic.Bool
	addrsDirty  atomic.Bool
	// startupHook, when set, runs inside startup with op held (tests).
	startupHook func()
}

// goos is runtime.GOOS; tests set it to check the Windows rule.
var goos = runtime.GOOS

// errRelayOnly answers a direct.set lan on Windows (owner decision 2026-12-07, docs/design/pen-lan-off.md rule 3).
const errRelayOnly = "connections on this network are off on Windows; this machine uses its relays"

// relayOnly reports an address this node must not listen on: on Windows every address beyond loopback, so Windows
// Defender Firewall never asks (rule 3). Loopback stays allowed (tests, forwards).
func relayOnly(addr string) bool {
	if goos != "windows" {
		return false
	}
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		return true
	}
	if host == "localhost" {
		return false
	}
	ip := net.ParseIP(host)
	return ip == nil || !ip.IsLoopback()
}

// DirectAddr is the address the direct listener serves on, or "" when none runs.
func (d *Daemon) DirectAddr() string {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	return d.direct.addr
}

// directReport is the listener's state for status and snapshots: "off", "failed" or the address it serves on.
func (d *Daemon) directReport() (state, failure string) {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	switch {
	case d.direct.addr != "":
		return d.direct.addr, ""
	case d.direct.failed != "":
		return "failed", d.direct.failed
	}
	return "off", ""
}

// startDirect opens the direct listener when Options.DirectListen names one. Its sessions join the uplinks' on
// d.accept, so everything after the handshake is the same whichever path a session took.
// The run context is published under op, so a direct.set either comes before it (and is refused) or after the
// startup open (and sees its listener).
func (d *Daemon) startDirect(ctx context.Context) {
	d.direct.op.Lock()
	defer d.direct.op.Unlock()
	d.direct.mu.Lock()
	d.direct.runCtx = ctx
	hook := d.direct.startupHook
	d.direct.mu.Unlock()
	if hook != nil {
		hook()
	}
	if d.opt.DirectListen == "" {
		return
	}
	if relayOnly(d.opt.DirectListen) {
		d.opt.Logf("direct: not listening on %s: %s", d.opt.DirectListen, errRelayOnly)
		return
	}
	d.openDirectLocked(ctx, d.opt.DirectListen, d.opt.DirectPrivatePeersOnly)
}

// endDirect marks the run as ending, under op: an in-flight direct.set finishes first, and none starts a listener,
// mDNS or a goroutine afterwards. The listener itself closes with the run's context.
func (d *Daemon) endDirect() {
	d.direct.op.Lock()
	defer d.direct.op.Unlock()
	d.direct.mu.Lock()
	d.direct.stopping = true
	d.direct.runCtx = nil
	d.direct.mu.Unlock()
}

// openDirectLocked listens on addr; d.direct.op is held and no listener runs.
func (d *Daemon) openDirectLocked(ctx context.Context, addr string, privateOnly bool) bool {
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		d.opt.Logf("direct: cannot listen on %s: %v; this node is reached through its relays only", addr, err)
		d.direct.mu.Lock()
		d.direct.failed = err.Error()
		d.direct.mu.Unlock()
		return false
	}
	lctx, stop := context.WithCancel(ctx)
	ds := &relay.DirectServer{NodeID: d.nodeID, NoisePub: ident.B64.EncodeToString(d.id.NoisePub), Accept: d.accept, Ctx: lctx, Logf: d.opt.Logf, PrivatePeersOnly: privateOnly, Now: d.opt.DirectNow}
	srv := ds.Server()
	ln = ds.Listen(ln)
	done := make(chan struct{})
	d.direct.mu.Lock()
	d.direct.gen++
	gen := d.direct.gen
	d.direct.addr = ln.Addr().String()
	d.direct.failed = ""
	d.direct.stop = stop
	d.direct.done = done
	d.direct.mu.Unlock()
	d.opt.Logf("direct: listening on %s", ln.Addr())
	d.spawn(func() {
		<-lctx.Done()
		// Close ends the listener and every connection still in HTTP at once; upgraded sockets end on lctx.
		srv.Close()
	})
	d.spawn(func() {
		defer close(done)
		if err := srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
			d.opt.Logf("direct: %v", err)
		}
		// However Serve ended, this generation is over: end its sockets too, so its goroutines finish now.
		stop()
		// The listener is gone from here on, whatever ended it; a newer listener's state is not this one's to clear.
		d.direct.mu.Lock()
		if d.direct.gen == gen {
			d.direct.addr = ""
		}
		d.direct.mu.Unlock()
		// Serve ends when lctx does (srv.Close); every upgraded socket closes on lctx too, so wait for them here.
		<-lctx.Done()
		ds.Wait()
	})
	return true
}

// closeDirectLocked ends the current listener and every live direct session on it (they resume over a relay through
// the normal reconnect path), and returns once they are gone; d.direct.op is held.
func (d *Daemon) closeDirectLocked() {
	d.direct.mu.Lock()
	stop, done := d.direct.stop, d.direct.done
	d.direct.stop, d.direct.done = nil, nil
	d.direct.gen++
	d.direct.addr = ""
	d.direct.failed = ""
	d.direct.mu.Unlock()
	if stop == nil {
		return
	}
	stop()
	<-done
}

// DirectSetResult answers op direct.set.
type DirectSetResult struct {
	Direct      string `json:"direct"`
	DirectError string `json:"directError,omitempty"`
}

// setDirect runs op direct.set: the host's switch for connections on this network. lan opens the listener on the
// configured address (Options.DirectListen, else Options.DirectLAN) and starts mDNS with it; !lan closes both. The
// signed addrs record follows at once. The first call hands mDNS to the listener for the rest of the run.
func (d *Daemon) setDirect(lan bool) (DirectSetResult, error) {
	d.direct.op.Lock()
	d.direct.mu.Lock()
	ctx, stopping := d.direct.runCtx, d.direct.stopping
	running := d.direct.addr != ""
	d.direct.mu.Unlock()
	if ctx == nil || stopping {
		d.direct.op.Unlock()
		return DirectSetResult{}, errors.New("direct.set while the daemon is not running")
	}
	addr, privateOnly := d.opt.DirectListen, d.opt.DirectPrivatePeersOnly
	if addr == "" {
		addr, privateOnly = d.opt.DirectLAN, true
	}
	if lan && addr == "" {
		d.direct.op.Unlock()
		return DirectSetResult{}, errors.New("no address for connections on this network (GOAT2_PEN_DIRECT)")
	}
	d.direct.mu.Lock()
	d.direct.controlled = true
	d.direct.mu.Unlock()
	switch {
	case lan && !running && relayOnly(addr):
		d.stopMDNS()
		d.direct.mu.Lock()
		d.direct.failed = errRelayOnly
		d.direct.mu.Unlock()
	case lan && !running:
		if d.openDirectLocked(ctx, addr, privateOnly) {
			d.startMDNSOnce(ctx)
		} else {
			// No listener, so no mDNS either, whatever ran before the switch took over.
			d.stopMDNS()
		}
	case !lan:
		d.stopMDNS()
		d.closeDirectLocked()
	}
	// Withdraw or republish the signed addresses now, not on the periodic pass (one pending check at a time), and
	// tell snapshot watchers. Spawned under op, so never after endDirect.
	d.kickAddrsLocked(ctx)
	d.direct.op.Unlock()
	d.mu.Lock()
	d.publishSnapshotLocked()
	d.mu.Unlock()
	state, failure := d.directReport()
	return DirectSetResult{Direct: state, DirectError: failure}, nil
}

// kickAddrsLocked asks for an addrs check: one worker runs at a time and runs again while kicks keep coming, so slow
// pushes never pile up goroutines (slice 1 review r2 P2). d.direct.op is held, so it never spawns after endDirect.
func (d *Daemon) kickAddrsLocked(ctx context.Context) {
	d.direct.addrsDirty.Store(true)
	if !d.direct.addrsQueued.CompareAndSwap(false, true) {
		return
	}
	d.spawn(func() {
		for {
			d.direct.addrsDirty.Store(false)
			d.checkAddrs(ctx)
			if d.direct.addrsDirty.Load() {
				continue
			}
			d.direct.addrsQueued.Store(false)
			// A kick between the check and the reset found the worker still queued: take it over or leave it.
			if !d.direct.addrsDirty.Load() || !d.direct.addrsQueued.CompareAndSwap(false, true) {
				return
			}
		}
	})
}

// directControlled reports whether direct.set has taken over mDNS for this run.
func (d *Daemon) directControlled() bool {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	return d.direct.controlled
}
