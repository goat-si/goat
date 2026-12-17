package mobile

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func TestSharedDelegateFencesAndRelayOrder(t *testing.T) {
	c := NewDirectAddrCache("")
	now := time.Now()
	c.now = func() time.Time { return now }
	n, key := cacheNode(t)
	id, _ := NewIdentity()
	other, _ := NewIdentity()
	const origin = "https://goat2-pen-relay.pos090001.workers.dev"
	tok := c.DialToken(n.nodeID)
	r := c.ObserveShared(tok, n.nodeID, key, id.NoisePub(), "relay", "", false)
	c.CompleteShared(r, tok, n.nodeID, key, id.NoisePub(), true, "10.0.0.1:9\nwss://10.0.0.2:1", origin)
	node, err := NodeFromSharedHints(c, n.nodeID, key, "10.0.0.2:9", "https://saved.example\nwss://goat2-pen-relay.pos090001.workers.dev")
	if err != nil || node.DirectAddrs() != "ws://10.0.0.2:9\nws://10.0.0.1:9" || node.Relays() != origin+"\nhttps://saved.example" {
		t.Fatalf("merged node %v: %v", node, err)
	}
	denied := &relayOpenError{code: CloseCodeNotAdmitted, sentinel: ErrNotListed}
	ObserveSharedDial(c, tok, id, node, "", &relayOpenError{code: CloseCodeNotAdmitted, sentinel: ErrNotRegistered})
	ObserveSharedDial(c, tok, other, node, "", denied)
	ObserveSharedDial(c, tok, id, node, relay.DirectLabel, nil)
	if c.Hints(n.nodeID, key) == "" {
		t.Fatal("lost fresh hints")
	}
	ObserveSharedDial(c, tok, id, node, origin, nil)
	if c.Hints(n.nodeID, key) != "" || c.RelayHints(n.nodeID, key) != origin {
		t.Fatal("lost race should drop direct only")
	}
	ObserveSharedDial(c, tok, id, node, "", denied)
	if c.Len() != 0 {
		t.Fatal("current refusal did not forget")
	}
	now = now.Add(directRefreshGap)
	learnShared(t, c, n.nodeID, key, "10.0.0.3:1")
	ObserveSharedDial(c, tok, id, node, "", denied)
	if c.Len() != 1 {
		t.Fatal("retired token forgot a new pairing")
	}
}

type completionProbe struct {
	*DirectAddrCache
	done chan bool
}

func (c completionProbe) CompleteShared(reservation, token, node, key, phone string, answered bool, direct, relays string) {
	c.DirectAddrCache.CompleteShared(reservation, token, node, key, phone, answered, direct, relays)
	c.done <- answered
}

func TestSharedDelegateCompletesAuthenticatedAsk(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.ForgetRelayWinners()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	id, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	mac := startMacNode(t, ctx, rs, id)
	c := completionProbe{NewDirectAddrCache(""), make(chan bool, 1)}
	n, err := NodeFromSharedHints(c, mac.nodeID, mac.noisePub, "", rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	token := c.DialToken(mac.nodeID)
	stream, err := Dial(id, n, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	ObserveSharedDial(c, token, id, n, stream.Path(), nil)
	select {
	case answered := <-c.done:
		if !answered || c.Hints(mac.nodeID, mac.noisePub) != "ws://"+mac.direct {
			t.Fatal("authenticated answer lost")
		}
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
}
