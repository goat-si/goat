package relay

import (
	"context"
	"net"
	"net/http/httptrace"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// maxRelayHandshakes is how many client sockets may be connecting to one relay at once. Each one resolves a name,
	// connects and checks the relay's certificate, which on macOS holds a system thread. The limit is per relay, so a
	// relay that hangs delays only its own dials. Uplinks and tunnels are not counted: they are few, and a node is
	// reachable through them.
	maxRelayHandshakes = 16
	// handshakeStraggler bounds how long a handshake whose dial was given up keeps its place, past the transport's own
	// TLS timeout (10 s).
	handshakeStraggler = 15 * time.Second
)

// handshakePlaces hands out the places, by relay origin. A relay is listed only while a dial holds or awaits a place.
type handshakePlaces struct {
	mu     sync.Mutex
	relays map[string]*relayPlaces
}

type relayPlaces struct {
	taken chan struct{}
	users int
}

var relayHandshakes = &handshakePlaces{relays: map[string]*relayPlaces{}}

// take waits for a place at relayURL, or for ctx to end.
func (p *handshakePlaces) take(ctx context.Context, relayURL string) (*handshake, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	key := wire.RelayKey(relayURL)
	p.mu.Lock()
	r := p.relays[key]
	if r == nil {
		r = &relayPlaces{taken: make(chan struct{}, maxRelayHandshakes)}
		p.relays[key] = r
	}
	r.users++
	p.mu.Unlock()
	leave := func() {
		p.mu.Lock()
		defer p.mu.Unlock()
		if r.users--; r.users == 0 {
			delete(p.relays, key)
		}
	}
	select {
	case r.taken <- struct{}{}:
	case <-ctx.Done():
		leave()
		return nil, ctx.Err()
	}
	return &handshake{ctx: ctx, release: sync.OnceFunc(func() {
		<-r.taken
		leave()
	})}, nil
}

// handshake is one place, held from before the name lookup until the upgrade ended. Go's transport goes on with a
// connection whose request was given up, so a dial that failed keeps its place until its connections are gone too: a
// certificate check that runs then cannot be interrupted.
type handshake struct {
	// ctx is the dial's own context, which the transport hides from the connection it makes for the dial.
	ctx     context.Context
	release func()

	mu    sync.Mutex
	conns int
	over  bool
	// sent is set once the transport handed a connection to the request: the upgrade may be on its way to the node.
	sent bool
}

// trace returns ctx for the dial's request, under which h learns when the request gets its connection.
func (h *handshake) trace(ctx context.Context) context.Context {
	ctx = context.WithValue(ctx, handshakeKey{}, h)
	return httptrace.WithClientTrace(ctx, &httptrace.ClientTrace{GotConn: func(httptrace.GotConnInfo) {
		h.mu.Lock()
		h.sent = true
		h.mu.Unlock()
	}})
}

// cut closes c when the dial is given up before its request got a connection. No node has heard of the dial by then.
// Later the transport itself ends the connection of a request that is given up, and an upgraded socket outlives its
// dial's context.
func (h *handshake) cut(c net.Conn) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.sent {
		_ = c.Close()
	}
}

// done ends the dial: upgraded gives the place back at once, a failure once no connection of the dial is left.
func (h *handshake) done(upgraded bool) {
	h.mu.Lock()
	h.over = true
	free := upgraded || h.conns == 0
	h.mu.Unlock()
	if free {
		h.release()
		return
	}
	time.AfterFunc(handshakeStraggler, h.release)
}

func (h *handshake) connStarts() bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.over {
		return false
	}
	h.conns++
	return true
}

func (h *handshake) connEnded() {
	h.mu.Lock()
	h.conns--
	free := h.over && h.conns == 0
	h.mu.Unlock()
	if free {
		h.release()
	}
}

type handshakeKey struct{}

// countHandshakes makes dial report its connections to the handshake its context carries, if any.
func countHandshakes(dial func(ctx context.Context, network, addr string) (net.Conn, error)) func(ctx context.Context, network, addr string) (net.Conn, error) {
	return func(ctx context.Context, network, addr string) (net.Conn, error) {
		h, _ := ctx.Value(handshakeKey{}).(*handshake)
		if h == nil {
			return dial(ctx, network, addr)
		}
		if !h.connStarts() {
			return nil, context.Canceled
		}
		// Nobody can use this connection once the dial was given up, so the connect ends with it.
		cctx, cancel := context.WithCancel(ctx)
		defer cancel()
		defer context.AfterFunc(h.ctx, cancel)()
		c, err := dial(cctx, network, addr)
		if err != nil {
			h.connEnded()
			return nil, err
		}
		// cut closes c itself, not the handshakeConn: the place is free when the transport is done with it.
		unwatch := context.AfterFunc(h.ctx, func() { h.cut(c) })
		return &handshakeConn{Conn: c, ended: sync.OnceFunc(func() { unwatch(); h.connEnded() })}, nil
	}
}

type handshakeConn struct {
	net.Conn
	ended func()
}

func (c *handshakeConn) Close() error {
	defer c.ended()
	return c.Conn.Close()
}
