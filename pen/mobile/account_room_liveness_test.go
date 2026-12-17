package mobile

import (
	"crypto/rand"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestAccountRoomSnapshotEvictsRemovedNodesAndCapsPresence(t *testing.T) {
	accountID := "acct_snap_evict"
	roomKey := make([]byte, 32)
	if _, err := rand.Read(roomKey); err != nil {
		t.Fatal(err)
	}
	encKey, err := deriveAccountRoomKey(accountID, roomKey)
	if err != nil {
		t.Fatal(err)
	}
	sub := &AccountRoomSub{
		accountID: accountID,
		encKey:    encKey,
		presence:  map[string]NodePresence{},
	}

	// Seed two nodes via delta.
	seedRaw, _ := json.Marshal(presenceWireMsg{
		Type: "delta",
		Nodes: []NodePresence{
			{NodeID: "node-keep", Name: "keep-new", Online: true, LastSeenMs: 2000},
			{NodeID: "node-stale", Name: "removed", Online: true, LastSeenMs: 1500},
		},
	})
	seedEnv, _ := sealAccountRoomWithKey(accountID, encKey, seedRaw)
	if err := sub.handleEncryptedFrame(seedEnv); err != nil {
		t.Fatal(err)
	}

	cached := sub.aead
	if cached == nil {
		t.Fatal("first presence frame did not cache its cipher")
	}

	// Authoritative snapshot drops node-stale, adds node-added, and carries an older timestamp for node-keep.
	snapRaw, _ := json.Marshal(presenceWireMsg{
		Type: "snapshot",
		Nodes: []NodePresence{
			{NodeID: "node-keep", Name: "keep-old", Online: false, LastSeenMs: 1000},
			{NodeID: "node-added", Name: "added", Online: true, LastSeenMs: 1800},
		},
	})
	snapEnv, _ := sealAccountRoomWithKey(accountID, encKey, snapRaw)
	if err := sub.handleEncryptedFrame(snapEnv); err != nil {
		t.Fatal(err)
	}

	var out presenceSnapshotOut
	if err := json.Unmarshal([]byte(sub.SnapshotJSON()), &out); err != nil {
		t.Fatal(err)
	}
	if len(out.Nodes) != 2 {
		t.Fatalf("snapshot retained stale nodes: got %d (%+v), want 2", len(out.Nodes), out.Nodes)
	}
	byID := map[string]NodePresence{}
	for _, n := range out.Nodes {
		byID[n.NodeID] = n
	}
	if _, ok := byID["node-stale"]; ok {
		t.Fatalf("node-stale was not evicted on snapshot: %+v", out.Nodes)
	}
	if keep := byID["node-keep"]; keep.LastSeenMs != 2000 || !keep.Online || keep.Name != "keep-new" {
		t.Fatalf("snapshot overwrote newer local presence for node-keep: %+v", keep)
	}
	if added := byID["node-added"]; added.LastSeenMs != 1800 || !added.Online {
		t.Fatalf("node-added missing or wrong: %+v", added)
	}

	// Oversized delta/snapshot must be capped at 512 entries.
	many := make([]NodePresence, 0, 600)
	for i := 0; i < 600; i++ {
		many = append(many, NodePresence{
			NodeID:     fmt.Sprintf("node-%04d", i),
			Online:     true,
			LastSeenMs: int64(3000 + i),
		})
	}
	manyRaw, _ := json.Marshal(presenceWireMsg{Type: "delta", Nodes: many})
	manyEnv, _ := sealAccountRoomWithKey(accountID, encKey, manyRaw)
	if err := sub.handleEncryptedFrame(manyEnv); err != nil {
		t.Fatal(err)
	}
	out = presenceSnapshotOut{}
	if err := json.Unmarshal([]byte(sub.SnapshotJSON()), &out); err != nil {
		t.Fatal(err)
	}
	if sub.aead != cached {
		t.Fatal("a later presence frame replaced the subscription cipher")
	}
	if len(out.Nodes) > 512 {
		t.Fatalf("presence map grew past cap: got %d, want <= 512", len(out.Nodes))
	}
}

func TestAccountRoomEarlyFramesBufferCappedBeforePong(t *testing.T) {
	testEarlyReplay(t, 257)
}

func TestAccountRoomEarlyReplayEmitsOnce(t *testing.T) {
	for _, count := range []int{30, 100, 256} {
		t.Run(fmt.Sprint(count), func(t *testing.T) { testEarlyReplay(t, count) })
	}
}

func testEarlyReplay(t *testing.T, count int) {
	t.Helper()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	accountID := "acct_early_cap"
	roomKey := make([]byte, 32)
	roomKey[0] = 7
	encKey, err := deriveAccountRoomKey(accountID, roomKey)
	if err != nil {
		t.Fatal(err)
	}
	frames := make([][]byte, count)
	for i := range frames {
		plain, err := json.Marshal(presenceWireMsg{Type: "delta", Nodes: []NodePresence{{NodeID: fmt.Sprintf("node-%03d", i), Online: true, LastSeenMs: 1}}})
		if err != nil {
			t.Fatal(err)
		}
		frames[i], err = sealAccountRoomWithKey(accountID, encKey, plain)
		if err != nil {
			t.Fatal(err)
		}
	}

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx := r.Context()
		challenge := make([]byte, 32)
		if err := ws.Write(ctx, websocket.MessageBinary, challenge); err != nil {
			return
		}
		// Read auth answer + initial ping.
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		for _, frameEnv := range frames {
			if err := ws.Write(ctx, websocket.MessageBinary, frameEnv); err != nil {
				return
			}
		}
		_ = ws.Write(ctx, websocket.MessageText, []byte("pong"))
		// A bad live frame puts an error after all replay callbacks in the same FIFO.
		_ = ws.Write(ctx, websocket.MessageBinary, []byte{0})
		_, _, _ = ws.Read(ctx)
	}))
	defer srv.Close()

	lis := newTestRoomListener()
	sub, err := SubscribeAccountRoom(phone, accountID, roomKey, srv.URL, lis)
	if err != nil {
		t.Fatal(err)
	}
	defer sub.Stop()

	deadline := time.After(3 * time.Second)
	for {
		select {
		case st := <-lis.states:
			if st == "connected" && count > 256 {
				t.Fatal("account room reached connected after buffering 257 pre-pong earlyFrames (expected fail-closed cap)")
			}
		case msg := <-lis.errs:
			if count > 256 && strings.Contains(msg, "early frame") {
				return
			}
			if count > 256 || !strings.Contains(msg, "malformed account room envelope") {
				t.Fatal(msg)
			}
			if got := len(lis.presence); got != 1 {
				t.Fatalf("got %d replay snapshots, want one", got)
			}
			var snap presenceSnapshotOut
			if err := json.Unmarshal([]byte(<-lis.presence), &snap); err != nil {
				t.Fatal(err)
			}
			if len(snap.Nodes) != count {
				t.Fatalf("got %d peers, want %d", len(snap.Nodes), count)
			}
			t.Logf("%d early frames, 1 snapshot with %d peers", count, len(snap.Nodes))
			return
		case <-deadline:
			t.Fatal("timed out waiting for replay callback fence")
		}
	}
}

func TestAccountRoomEarlyFramesByteLimitCappedBeforePong(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	accountID := "acct_early_bytes_cap"
	roomKey := make([]byte, 32)
	roomKey[0] = 9
	bigFrame := make([]byte, 60<<10) // 60 KiB each -> 10 frames = 600 KiB > 512 KiB (under 64 frame count cap)

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx := r.Context()
		challenge := make([]byte, 32)
		if err := ws.Write(ctx, websocket.MessageBinary, challenge); err != nil {
			return
		}
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		for i := 0; i < 10; i++ {
			if err := ws.Write(ctx, websocket.MessageBinary, bigFrame); err != nil {
				return
			}
		}
		_ = ws.Write(ctx, websocket.MessageText, []byte("pong"))
		<-ctx.Done()
	}))
	defer srv.Close()

	lis := newTestRoomListener()
	sub, err := SubscribeAccountRoom(phone, accountID, roomKey, srv.URL, lis)
	if err != nil {
		t.Fatal(err)
	}
	defer sub.Stop()

	deadline := time.After(3 * time.Second)
	for {
		select {
		case st := <-lis.states:
			if st == "connected" {
				t.Fatal("account room reached connected after exceeding 512 KiB earlyFrames byte cap")
			}
		case msg := <-lis.errs:
			if strings.Contains(msg, "early frame") {
				return
			}
		case <-deadline:
			t.Fatal("timed out waiting for early frame byte limit error")
		}
	}
}

func TestAccountRoomPongTimeoutDetectsHalfOpenSocket(t *testing.T) {
	oldPingEvery := accountRoomPingEvery
	oldPongTimeout := accountRoomPongTimeout
	accountRoomPingEvery = 50 * time.Millisecond
	accountRoomPongTimeout = 80 * time.Millisecond
	t.Cleanup(func() {
		accountRoomPingEvery = oldPingEvery
		accountRoomPongTimeout = oldPongTimeout
	})

	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	accountID := "acct_pong_timeout"
	roomKey := make([]byte, 32)
	roomKey[0] = 11

	var connCount atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx := r.Context()
		n := connCount.Add(1)
		challenge := make([]byte, 32)
		if err := ws.Write(ctx, websocket.MessageBinary, challenge); err != nil {
			return
		}
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		// Answer initial ready ping with pong so subscription enters "connected".
		if _, _, err := ws.Read(ctx); err != nil {
			return
		}
		if err := ws.Write(ctx, websocket.MessageText, []byte("pong")); err != nil {
			return
		}
		// On first connection, swallow subsequent keepalive pings without replying "pong" (half-open dead socket).
		// On reconnect (n >= 2), reply "pong" normally.
		for {
			mtyp, data, err := ws.Read(ctx)
			if err != nil {
				return
			}
			if n >= 2 && mtyp == websocket.MessageText && string(data) == "ping" {
				if err := ws.Write(ctx, websocket.MessageText, []byte("pong")); err != nil {
					return
				}
			}
		}
	}))
	defer srv.Close()

	lis := newTestRoomListener()
	sub, err := SubscribeAccountRoom(phone, accountID, roomKey, srv.URL, lis)
	if err != nil {
		t.Fatal(err)
	}
	defer sub.Stop()

	lis.waitState(t, "connected")

	// Must detect missing pong, emit pong timeout error, disconnect, and reconnect cleanly.
	deadline := time.After(3 * time.Second)
	sawPongTimeout := false
	for !sawPongTimeout {
		select {
		case msg := <-lis.errs:
			if strings.Contains(msg, "pong timeout") {
				sawPongTimeout = true
			}
		case <-deadline:
			t.Fatal("half-open account room socket hung without pong timeout")
		}
	}
	lis.waitState(t, "connected")
	if got := connCount.Load(); got < 2 {
		t.Fatalf("expected reconnect after pong timeout, connCount=%d", got)
	}
}
