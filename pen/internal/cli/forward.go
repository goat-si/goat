package cli

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// RunForward listens on 127.0.0.1:<localPort> and opens one session per connection to node:port, or, in the exact
// form (--node and --noise), to port on exactly that node (contract "Exact dial and the ready line").
func RunForward(args []string, stdout, stderr io.Writer) int {
	return forwardCmd(context.Background(), args, os.Stdin, stdout, stderr, func(local int) (net.Listener, error) {
		return net.Listen("tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(local)))
	})
}

// onceString is a string flag that may be given once: a second --node or --noise is refused, never overwritten.
type onceString struct {
	v   string
	set bool
}

func (o *onceString) String() string { return o.v }

func (o *onceString) Set(s string) error {
	if o.set {
		return errors.New("given more than once")
	}
	o.v, o.set = s, true
	return nil
}

// forwardCmd is RunForward with its parent context and its listener (listen gets the local port) given. The stop
// signals end the forward once it listens; before that they end the process as they always did.
func forwardCmd(ctx context.Context, args []string, stdin io.Reader, stdout, stderr io.Writer, listen func(local int) (net.Listener, error)) int {
	fs := newFlags("forward", stderr)
	var nodeFlag, noiseFlag onceString
	fs.Var(&nodeFlag, "node", "exact node id, with --noise: no name or prefix lookup")
	fs.Var(&noiseFlag, "noise", "the Noise key the --node member must have in this machine's view")
	stopOnEOF := fs.Bool("stop-on-stdin-eof", false, "stop once stdin ends (a program that starts the forward holds it open)")
	node, noise := &nodeFlag.v, &noiseFlag.v
	pos, err := parse(fs, args)
	if err != nil {
		return 2
	}
	// The parent holds stdin open while it wants the forward: its exit or crash closes it, and the forward stops (exit
	// 0), also when that happens before it listens.
	if *stopOnEOF {
		var stop context.CancelFunc
		ctx, stop = context.WithCancel(ctx)
		defer stop()
		go func() {
			if stdin != nil {
				_, _ = io.Copy(io.Discard, stdin)
			}
			stop()
		}()
	}
	// Either flag, even given empty, asks for the exact form, which never falls back to a name lookup.
	exact := flagPassed(fs, "node") || flagPassed(fs, "noise")
	if exact && (*node == "" || *noise == "" || len(pos) != 2) {
		fmt.Fprintln(stderr, "usage: goat2-pen forward --node <nodeId> --noise <noisePub> <localPort> <port>")
		return 2
	}
	if !exact && len(pos) != 2 {
		fmt.Fprintln(stderr, "usage: goat2-pen forward <localPort> <node>:<port>")
		return 2
	}
	local, err := parsePort(pos[0])
	if err != nil {
		return fail(stderr, err)
	}
	name, target := "", pos[1]
	if exact {
		if !ident.ValidNodeID(*node) {
			return fail(stderr, fmt.Errorf("bad --node %q: a node id is 26 lowercase base32 characters", *node))
		}
		if _, err := ident.DecodeKey(*noise); err != nil {
			return fail(stderr, fmt.Errorf("bad --noise %q: a Noise key is 32 bytes in unpadded base64url", *noise))
		}
		if strings.Contains(target, ":") {
			return fail(stderr, fmt.Errorf("the exact form takes <port> alone (the node is --node), not %q", target))
		}
	} else {
		i := strings.LastIndexByte(target, ':')
		if i < 0 {
			return fail(stderr, errors.New("target must be <node>:<port>"))
		}
		name, target = target[:i], target[i+1:]
	}
	port, err := parsePort(target)
	if err != nil {
		return fail(stderr, err)
	}
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	p, err := loadPeer(st)
	if err != nil {
		return fail(stderr, err)
	}
	var m mesh.Member
	if exact {
		m, err = ResolveExact(p.view.SortedMembers(), *node, *noise)
	} else {
		m, err = Resolve(p.view.SortedMembers(), name)
	}
	if err != nil {
		return fail(stderr, err)
	}
	ln, err := listen(local)
	if err != nil {
		return fail(stderr, err)
	}
	ctx, cancel := signal.NotifyContext(ctx, sessionStopSignals()...)
	defer cancel()
	return runForward(ctx, ln, st, p, m, port, stdout, stderr, nil)
}

// runForward serves ln until ctx ends, or m or this node is revoked (goat2-pen leave revokes this node);
// connDone (may be nil) runs after each connection's last output.
func runForward(ctx context.Context, ln net.Listener, st *state.Store, p *peer, m mesh.Member, port int, stdout, stderr io.Writer, connDone func()) int {
	// A forward that is stopping ends its connections itself (ctx is done): none of them reports that as an error.
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	// Each connection sends its last traffic report as it ends: wait for them before returning (and exiting),
	// cancelling first so they end.
	var conns sync.WaitGroup
	defer waitConns(&conns)
	defer cancel()
	self := p.id.NodeID()
	revoked, stopWatch, err := watchRevoked(st, p, m)
	if err != nil {
		ln.Close()
		return fail(stderr, err)
	}
	defer stopWatch()
	var mu sync.Mutex
	open := map[*session.Secure]bool{}
	var wasRevoked atomic.Bool
	var revokedErr error
	go func() {
		select {
		case who := <-revoked:
			mu.Lock()
			revokedErr = revokedNodeErr(m, who == self)
			wasRevoked.Store(true)
			for sec := range open {
				sec.Close(wire.CodeNotAdmitted)
			}
			mu.Unlock()
			cancel()
		case <-ctx.Done():
		}
		ln.Close()
	}()
	fmt.Fprintf(stdout, "forwarding %s -> %s:%d (Ctrl-C stops)\n", ln.Addr(), m.Name, port)
	for n := 1; ; n++ {
		c, err := ln.Accept()
		if err != nil {
			if wasRevoked.Load() {
				mu.Lock()
				fmt.Fprintln(stderr, "goat2-pen forward:", revokedErr)
				mu.Unlock()
				return 255
			}
			if ctx.Err() != nil {
				return 0
			}
			return fail(stderr, err)
		}
		conns.Add(1)
		go func() {
			defer conns.Done()
			if connDone != nil {
				defer connDone()
			}
			tc := c.(*net.TCPConn)
			defer tc.Close()
			tr := newOpenTrace(stderr, fmt.Sprintf(" conn=%d", n))
			dialCtx := relay.WithEntitlement(tr.context(ctx), daemon.LoadEntitlementToken(st))
			sec, used, err := daemon.OpenTCPVia(dialCtx, p.relays, p.id, m, port)
			if err != nil {
				if ctx.Err() == nil {
					fmt.Fprintln(stderr, "goat2-pen forward:", openErr(err, m, port, false))
				}
				return
			}
			mu.Lock()
			if wasRevoked.Load() {
				mu.Unlock()
				sec.Close(wire.CodeNotAdmitted)
				return
			}
			open[sec] = true
			mu.Unlock()
			defer func() {
				mu.Lock()
				delete(open, sec)
				mu.Unlock()
			}()
			lc := localConn{tc}
			counted := startTraffic(st, m.NodeID, used)
			if err := stream.Splice(ctx, counted.link(tr.link(sec)), lc, lc, lc.CloseWrite); err != nil {
				if !stream.Delivered(err) {
					// The peer's stream stopped short of its FIN: the client reads a reset, not a clean end.
					tc.SetLinger(0)
				}
				if !wasRevoked.Load() && !clientGone(err) && ctx.Err() == nil {
					fmt.Fprintln(stderr, "goat2-pen forward:", onPath(used, err, openErr(err, m, port, true)))
				}
			}
			// The local client sees its end before the last report goes out.
			tc.Close()
			counted.finish()
		}()
	}
}

// forwardDrain bounds how long a stopping forward waits for its connections' last reports.
const forwardDrain = 3 * time.Second

func waitConns(conns *sync.WaitGroup) {
	done := make(chan struct{})
	go func() {
		conns.Wait()
		close(done)
	}()
	t := time.NewTimer(forwardDrain)
	defer t.Stop()
	select {
	case <-done:
	case <-t.C:
	}
}
