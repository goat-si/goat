package relayserver

import (
	"crypto/rand"
	"fmt"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestPendingMaxDefaultAndOverride(t *testing.T) {
	if PendingMax != 128 {
		t.Fatalf("PendingMax = %d, want 128", PendingMax)
	}
	lv := newLive(t, DefaultLimits())
	lv.s.MaxPendingPerNode = 3
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	n := lv.uplink(id, true)
	if n == nil {
		t.Fatal("uplink refused")
	}
	var ids []uint32
	for range 4 {
		if lv.dial("/v1/client/"+id.NodeID()) == nil {
			t.Fatal("client refused")
		}
		ids = append(ids, <-n.opened)
	}
	lv.s.mu.Lock()
	rm := lv.s.rooms[id.NodeID()]
	lv.s.mu.Unlock()
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if got := len(rm.pendingClients); got != 3 {
		t.Fatalf("pendingClients = %d, want 3 (MaxPendingPerNode override)", got)
	}
	if _, ok := rm.clients[ids[0]]; ok {
		t.Fatalf("oldest pending session %d was not evicted past MaxPendingPerNode=3", ids[0])
	}
}

func TestAccountRoomCapAdmits256PeersAndRefuses257th(t *testing.T) {
	if maxAccountRoomPeers != 256 || maxAccountRoomSnapshots != 256 || accountRoomPeerQueue != 512 {
		t.Fatalf("account room caps = (%d, %d, %d), want (256, 256, 512)",
			maxAccountRoomPeers, maxAccountRoomSnapshots, accountRoomPeerQueue)
	}
	if accountRoomPeerQueue <= maxAccountRoomSnapshots {
		t.Fatalf("invariant violated: accountRoomPeerQueue (%d) <= maxAccountRoomSnapshots (%d)",
			accountRoomPeerQueue, maxAccountRoomSnapshots)
	}
	s := New(DefaultLimits())
	key := acctRoomKey{accountID: "acct_scale_256"}
	peers := make([]*acctPeer, 0, maxAccountRoomPeers)
	for i := range maxAccountRoomPeers {
		p := &acctPeer{
			pubKey: fmt.Sprintf("peer-%03d", i),
			out:    make(chan acctOutMsg, accountRoomPeerQueue),
		}
		rm, _, ok, code := s.joinAccountRoom(key, p)
		if !ok || code != 0 {
			t.Fatalf("peer %d rejected: ok=%v code=%d", i+1, ok, code)
		}
		peers = append(peers, p)
		defer s.leaveAccountRoom(rm, p)
	}
	extra := &acctPeer{
		pubKey: "peer-overflow",
		out:    make(chan acctOutMsg, accountRoomPeerQueue),
	}
	if _, _, ok, code := s.joinAccountRoom(key, extra); ok || code != wire.CodeCaps {
		t.Fatalf("peer %d got ok=%v code=%d, want false / %d", maxAccountRoomPeers+1, ok, code, wire.CodeCaps)
	}
}
