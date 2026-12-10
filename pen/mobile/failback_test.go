package mobile

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// The phone's fail-back probe asks a relay whether it carries the node right now, without a session: a relay where the
// node's uplink is up answers the probe's ping, one without it closes 4404, and nothing reaches the node's phone slots.
func TestProbeRelayAnswersWhetherTheRelayCarriesTheNode(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	primary, other := relaytest.New(), relaytest.New()
	defer primary.Close()
	defer other.Close()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, primary, phone)
	node, err := NewNode(mac.nodeID, mac.noisePub, primary.URL+"\n"+other.URL)
	if err != nil {
		t.Fatal(err)
	}
	if got := node.PrimaryRelay(); got != primary.URL {
		t.Fatalf("PrimaryRelay() = %q, want the first relay %q", got, primary.URL)
	}
	if err := ProbeRelay(node, primary.URL, 3000); err != nil {
		t.Fatalf("probe of the relay that carries the node: %v", err)
	}
	err = ProbeRelay(node, other.URL, 3000)
	if err == nil {
		t.Fatal("probe of a relay without the node's uplink succeeded")
	}
	if code := RelayCloseCode(err); code != int(wire.CodeOffline) {
		t.Fatalf("probe error %v (code %d), want 4404", err, code)
	}
}
