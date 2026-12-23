package relay

import (
	"context"
	"net"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// TunnelRetryAfter is when t probes relayURL again (zero when never refused).
func TunnelRetryAfter(t *Tunnels, relayURL string) time.Time {
	t.mu.Lock()
	defer t.mu.Unlock()
	if st := t.relays[wire.RelayKey(relayURL)]; st != nil {
		return st.retryAfter
	}
	return time.Time{}
}

// SetTunnelWriteTimeout changes the tunnel write bound and returns the restore (tests).
func SetTunnelWriteTimeout(d time.Duration) func() {
	old := tunnelWriteTimeout
	tunnelWriteTimeout = d
	return func() { tunnelWriteTimeout = old }
}

// SetRelayDial makes relay sockets (uplinks, client sockets, tunnels) connect through dial and returns the restore (tests).
func SetRelayDial(dial func(ctx context.Context, network, addr string) (net.Conn, error)) func() {
	old, oldTunnel := relayHTTP, tunnelDial
	relayHTTP = newRelayClient(dial)
	tunnelDial = dial
	return func() { relayHTTP, tunnelDial = old, oldTunnel }
}

// RelaysWithHandshakes is how many relays a dial holds or awaits a handshake place at (tests).
func RelaysWithHandshakes() int {
	relayHandshakes.mu.Lock()
	defer relayHandshakes.mu.Unlock()
	return len(relayHandshakes.relays)
}
