package daemon

import (
	"context"
	"errors"
	"net"
	"net/http"
	"sync"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
)

// directState is the node's direct listener once it runs.
type directState struct {
	mu   sync.Mutex
	addr string
}

// DirectAddr is the address the direct listener serves on, or "" when none runs.
func (d *Daemon) DirectAddr() string {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	return d.direct.addr
}

// startDirect opens the direct listener when Options.DirectListen names one. Its sessions join the uplinks' on
// d.accept, so everything after the handshake is the same whichever path a session took.
func (d *Daemon) startDirect(ctx context.Context) {
	if d.opt.DirectListen == "" {
		return
	}
	ln, err := net.Listen("tcp", d.opt.DirectListen)
	if err != nil {
		d.opt.Logf("direct: cannot listen on %s: %v; this node is reached through its relays only", d.opt.DirectListen, err)
		return
	}
	ds := &relay.DirectServer{NodeID: d.nodeID, NoisePub: ident.B64.EncodeToString(d.id.NoisePub), Accept: d.accept, Ctx: ctx, Logf: d.opt.Logf, PrivatePeersOnly: d.opt.DirectPrivatePeersOnly, Now: d.opt.DirectNow}
	srv := ds.Server()
	ln = ds.Listen(ln)
	d.direct.mu.Lock()
	d.direct.addr = ln.Addr().String()
	d.direct.mu.Unlock()
	d.opt.Logf("direct: listening on %s", ln.Addr())
	d.spawn(func() {
		<-ctx.Done()
		// Close ends the listener and every connection still in HTTP at once; upgraded sockets end on ctx.
		srv.Close()
	})
	d.spawn(func() {
		if err := srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
			d.opt.Logf("direct: %v", err)
		}
		// The listener is gone from here on, whatever ended it.
		d.direct.mu.Lock()
		d.direct.addr = ""
		d.direct.mu.Unlock()
		// Serve ends when ctx does (srv.Close); every upgraded socket closes on ctx too, so Run waits for them here.
		<-ctx.Done()
		ds.Wait()
	})
}
