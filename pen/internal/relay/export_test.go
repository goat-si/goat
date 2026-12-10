package relay

import (
	"context"
	"net"
	"time"
)

// TunnelRetryAfter is when t probes relayURL again (zero when never refused).
func TunnelRetryAfter(t *Tunnels, relayURL string) time.Time {
	t.mu.Lock()
	defer t.mu.Unlock()
	if st := t.relays[relayURL]; st != nil {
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
