package mobile

import (
	"context"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// PrimaryRelay is the relay a dial to the node races first: the node's own first relay when it told this phone its
// relays, else the first saved one. "" for a node without relays.
func (n *Node) PrimaryRelay() string {
	n.mu.RLock()
	defer n.mu.RUnlock()
	if len(n.relays) == 0 {
		return ""
	}
	return n.relays[0]
}

// SameRelay reports whether two relay URLs name one relay: the same origin, whatever the spelling (a pairing QR's
// wss://host and a node's https://host, a trailing slash, :443).
func SameRelay(a, b string) bool { return wire.RelayKey(a) == wire.RelayKey(b) }

// ProbeRelay asks relayURL whether it carries the node right now: nil once the relay answers a ping on a client socket
// for the node (the node's uplink is up there), else the error, a 4404 close when the node has no uplink there. It
// costs what a losing path of a race costs: the relay admits the socket as a pending session and sends the node an
// OPEN, and the socket is closed 1000 before any handshake message, so the node only sees an OPEN and its CLOSE and no
// phone slot is taken. A phone sends no relay entitlement (as for its sessions), so a relay that requires one for
// client sockets refuses the probe and the socket stays where it is. A socket that runs on another relay uses it to
// learn when it can move back to the node's primary relay.
func ProbeRelay(node *Node, relayURL string, timeoutMs int) error {
	if timeoutMs <= 0 {
		timeoutMs = 5000
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	conn, _, err := relay.Racer{Timeout: time.Duration(timeoutMs) * time.Millisecond}.Dial(relay.WithControl(ctx), []string{relayURL}, node.nodeID)
	if err != nil {
		return explain(err)
	}
	return conn.Close(wire.CodeNormal)
}
