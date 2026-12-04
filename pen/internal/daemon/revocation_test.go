package daemon

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestRevocationCacheTTLEvictionMatchingAndRace(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	clk := &clock{}
	clk.ms.Store(base.UnixMilli())

	cache := NewRevocationCache(3, time.Hour, clk.now)

	if _, err := cache.Add(RevocationEvent{}); !errors.Is(err, ErrEmptyRevocationTarget) {
		t.Fatalf("empty target err = %v, want ErrEmptyRevocationTarget", err)
	}
	if _, err := cache.Add(RevocationEvent{JTI: "expired", ExpiresAt: base}); !errors.Is(err, ErrRevocationExpired) {
		t.Fatalf("expired err = %v, want ErrRevocationExpired", err)
	}

	if _, err := cache.Add(RevocationEvent{JTI: "jti-long", ExpiresAt: base.Add(2 * time.Hour)}); err != nil {
		t.Fatal(err)
	}
	// Future RevokedAt is capped at now (P3-1).
	subEv, err := cache.Add(RevocationEvent{Subject: "sub-1", RevokedAt: base.Add(time.Hour), ExpiresAt: base.Add(10 * time.Minute)})
	if err != nil {
		t.Fatal(err)
	}
	if !subEv.RevokedAt.Equal(base) {
		t.Fatalf("future RevokedAt = %v, want capped at %v", subEv.RevokedAt, base)
	}
	if _, err := cache.Add(RevocationEvent{NodeID: "node-short", ExpiresAt: base.Add(5 * time.Minute)}); err != nil {
		t.Fatal(err)
	}

	// Exact JTI, subject IAT semantics, and nodeID.
	if !cache.IsRevoked("jti-long", "", "", time.Time{}) {
		t.Fatal("jti-long should be revoked")
	}
	if !cache.IsRevoked("", "sub-1", "", time.Time{}) {
		t.Fatal("sub-1 with unknown iat must fail closed")
	}
	if !cache.IsRevoked("", "sub-1", "", base) {
		t.Fatal("sub-1 at RevokedAt must be revoked")
	}
	if cache.IsRevoked("", "sub-1", "", base.Add(time.Second)) {
		t.Fatal("sub-1 strictly after RevokedAt must be allowed")
	}
	if !cache.IsRevoked("", "", "node-short", time.Time{}) {
		t.Fatal("node-short should be revoked")
	}

	// Capacity cap (3): inserting 4th new entry MUST fail closed with ErrRevocationStoreFull without evicting unexpired entries.
	if _, err := cache.Add(RevocationEvent{JTI: "jti-4", ExpiresAt: base.Add(30 * time.Minute)}); !errors.Is(err, ErrRevocationStoreFull) {
		t.Fatalf("full cache err = %v, want ErrRevocationStoreFull", err)
	}
	if cache.Len() != 3 {
		t.Fatalf("Len() = %d, want 3", cache.Len())
	}
	if st := cache.Stats(); st.TotalEvicted != 0 || st.TotalRejectedFull != 1 {
		t.Fatalf("Stats = %+v, want TotalEvicted=0 TotalRejectedFull=1", st)
	}
	if !cache.IsRevoked("", "", "node-short", time.Time{}) || !cache.IsRevoked("jti-long", "", "", time.Time{}) || !cache.IsRevoked("", "sub-1", "", time.Time{}) {
		t.Fatal("all 3 unexpired revocations must remain active when full")
	}

	// Updating an existing entry in-place at capacity succeeds.
	if _, err := cache.Add(RevocationEvent{JTI: "jti-long", ExpiresAt: base.Add(3 * time.Hour)}); err != nil {
		t.Fatalf("in-place update at capacity failed: %v", err)
	}

	// Advance clock past node-short (+5m): pruning frees a slot and jti-4 inserts cleanly.
	clk.advance(5 * time.Minute)
	if _, err := cache.Add(RevocationEvent{JTI: "jti-4", ExpiresAt: base.Add(30 * time.Minute)}); err != nil {
		t.Fatalf("insert after expiry failed: %v", err)
	}
	if cache.IsRevoked("", "", "node-short", time.Time{}) {
		t.Fatal("node-short should be expired at +5m")
	}

	// Advance clock past sub-1 (+10m total) and verify expiration.
	clk.advance(5 * time.Minute)
	if cache.IsRevoked("", "sub-1", "", time.Time{}) {
		t.Fatal("sub-1 should be expired after 10m")
	}
	if !cache.IsRevoked("jti-4", "", "", time.Time{}) {
		t.Fatal("jti-4 should still be live at +10m")
	}

	// Concurrent race check.
	raceCache := NewRevocationCache(32, time.Hour, clk.now)
	var wg sync.WaitGroup
	for g := range 8 {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := range 150 {
				jti := "j-" + string(rune('a'+id)) + "-" + string(rune('0'+(i%10)))
				_, _ = raceCache.Add(RevocationEvent{JTI: jti, ExpiresAt: clk.now().Add(time.Minute)})
				_ = raceCache.IsRevoked(jti, "sub-race", "", clk.now())
				if i%20 == 0 {
					_ = raceCache.Prune(clk.now())
				}
				if got := raceCache.Len(); got > 32 {
					t.Errorf("cache exceeded cap: %d > 32", got)
				}
			}
		}(g)
	}
	wg.Wait()
}

func TestDaemonWatchRevocationStreamKicksActiveSessionAndRejectsNew(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.RevocationAdminToken = "admin-secret-token"
	rs.Relay.RevocationStreamToken = "stream-secret-token"
	rs.Start()
	defer rs.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "node-a")
	if _, err := mesh.Found(st, id, "node-a", 1); err != nil {
		t.Fatal(err)
	}

	connected := make(chan struct{}, 1)
	n := startWith(t, ctx, rs, st, func(o *Options) {
		o.OnRevocationStreamConnected = func() {
			select {
			case connected <- struct{}{}:
			default:
			}
		}
	})

	// Permanent auth error fails immediately without hanging.
	if err := n.d.WatchRevocationStream(ctx, rs.URL+"/revocations/stream", "wrong-token"); err == nil {
		t.Fatal("expected error for wrong bearer token on revocation stream")
	}

	// Start watching the relay's instant revocation push stream.
	watchCtx, watchCancel := context.WithCancel(ctx)
	watchDone := make(chan error, 1)
	go func() {
		watchDone <- n.d.WatchRevocationStream(watchCtx, rs.URL+"/revocations/stream", "stream-secret-token")
	}()
	select {
	case <-connected:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for daemon to connect to relay revocation stream")
	}

	// Track two active token sessions: one bound to jti-target (will be kicked), one unrelated (must stay open).
	kickedTarget := make(chan uint16, 1)
	var kickedOther atomic.Int32
	now := time.Now().UTC()

	hTarget, err := n.d.TrackTokenSession(TokenSession{
		ID:       "sess-1",
		JTI:      "jti-target-1",
		Subject:  "sub-alice",
		IssuedAt: now,
		Close: func(code uint16, _ string) {
			kickedTarget <- code
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer n.d.UntrackTokenSession(hTarget)

	hOther, err := n.d.TrackTokenSession(TokenSession{
		ID:       "sess-2",
		JTI:      "jti-other-2",
		Subject:  "sub-bob",
		IssuedAt: now,
		Close: func(uint16, string) {
			kickedOther.Add(1)
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer n.d.UntrackTokenSession(hOther)

	subCh, unsub := n.d.SubscribeRevocations(4)
	defer unsub()

	// Relay pushes JWT revocation via POST /revocations/push!
	payload, _ := json.Marshal(relayserver.RevocationEvent{
		JTI:    "jti-target-1",
		Reason: "session-revoked",
	})
	req, _ := http.NewRequest(http.MethodPost, rs.URL+"/revocations/push", bytes.NewReader(payload))
	req.Header.Set("Authorization", "Bearer admin-secret-token")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("POST /revocations/push status = %d, want 200", resp.StatusCode)
	}

	// Daemon must immediately receive the push and kick sess-1 with CodeNotAdmitted (4401).
	select {
	case code := <-kickedTarget:
		if code != wire.CodeNotAdmitted {
			t.Fatalf("kicked code = %d, want %d", code, wire.CodeNotAdmitted)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for active session to be kicked by revocation push")
	}

	select {
	case ev := <-subCh:
		if ev.JTI != "jti-target-1" {
			t.Fatalf("subscriber got JTI %q, want jti-target-1", ev.JTI)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("revocation subscriber did not receive event")
	}

	if kickedOther.Load() != 0 {
		t.Fatal("unrelated session was wrongly kicked")
	}

	// Future admission checks for jti-target-1 must fail closed immediately.
	if err := n.d.CheckTokenRevoked("jti-target-1", "sub-alice", "", now); !errors.Is(err, ErrTokenRevoked) {
		t.Fatalf("CheckTokenRevoked = %v, want ErrTokenRevoked", err)
	}
	if _, err := n.d.TrackTokenSession(TokenSession{JTI: "jti-target-1", Subject: "sub-alice", IssuedAt: now}); !errors.Is(err, ErrTokenRevoked) {
		t.Fatalf("TrackTokenSession with revoked JTI = %v, want ErrTokenRevoked", err)
	}

	// Control socket ops: revoke_jwt kicks sess-2 and revocation_status reports stats.
	var revokeRes struct {
		OK     bool `json:"ok"`
		Kicked int  `json:"kicked"`
	}
	if err := Call(n.st, Request{Op: "revoke_jwt", JTI: "jti-other-2", Reason: "manual"}, &revokeRes); err != nil {
		t.Fatal(err)
	}
	if !revokeRes.OK || revokeRes.Kicked != 1 {
		t.Fatalf("control revoke_jwt = %+v, want ok=true kicked=1", revokeRes)
	}
	if kickedOther.Load() != 1 {
		t.Fatalf("kickedOther = %d, want 1", kickedOther.Load())
	}

	var stats RevocationStats
	if err := Call(n.st, Request{Op: "revocation_status"}, &stats); err != nil {
		t.Fatal(err)
	}
	if stats.Entries != 2 || stats.TotalKicked != 2 {
		t.Fatalf("revocation_status = %+v, want entries=2 totalKicked=2", stats)
	}

	watchCancel()
	select {
	case err := <-watchDone:
		if err != nil {
			t.Fatalf("WatchRevocationStream returned err on cancel: %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("WatchRevocationStream did not exit after cancel")
	}
}

func TestWatchRevocationStreamRejectsInsecureNonLoopbackHTTP(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	n := founder(t, ctx, rs, "node-url-check", nil)

	for _, badURL := range []string{
		"http://example.com/revocations/stream",
		"http://192.168.1.50:8443/revocations/stream",
		"ws://127.0.0.1:8080/revocations/stream",
		"ftp://relay.example/revocations/stream",
		"not-a-url",
	} {
		err := n.d.WatchRevocationStream(ctx, badURL, "secret-stream-token")
		if !errors.Is(err, ErrInsecureRevocationStreamURL) {
			t.Fatalf("WatchRevocationStream(%q) err = %v, want ErrInsecureRevocationStreamURL", badURL, err)
		}
	}
	// Rejected invalid URLs must NOT have left the daemon stuck in fail-closed watched mode.
	if err := n.d.CheckTokenRevoked("jti-ok", "sub-ok", "", time.Now().UTC()); err != nil {
		t.Fatalf("CheckTokenRevoked after rejected URL = %v, want nil", err)
	}
}

func TestDaemonRevocationStreamSnapshotResumeFailClosedIdleTimeoutAndResync(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	// Custom mock relay stream server to deterministically exercise:
	// - Attempt 1: wait before sending synced (verify fail-closed ErrRevocationStreamUnavailable),
	//              then send initial snapshot (EventID 1) + synced, keepalive, resync (EventID 2) + synced,
	//              then stall silently to trigger daemon's RevocationStreamIdleTimeout!
	// - Attempt 2: assert Last-Event-ID == "2", send missed revocation (EventID 3) + synced + keepalives!
	var attempts atomic.Int32
	var gotLastEventID2 atomic.Value
	allowFirstSync := make(chan struct{})
	firstEntered := make(chan struct{})
	firstStalled := make(chan struct{})
	secondSynced := make(chan struct{}, 1)

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get(RevocationAuthorizationHeader) != "Bearer stream-tok" || r.Header.Get("Authorization") != "" {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
		flusher, _ := w.(http.Flusher)
		w.Header().Set("Content-Type", "application/x-ndjson")
		w.WriteHeader(http.StatusOK)
		flusher.Flush()

		attempt := attempts.Add(1)
		exp := time.Now().UTC().Add(time.Hour).Format(time.RFC3339)
		rev := time.Now().UTC().Format(time.RFC3339)

		if attempt == 1 {
			close(firstEntered)
			select {
			case <-allowFirstSync:
			case <-r.Context().Done():
				return
			}
			// Initial snapshot + synced.
			fmt.Fprintf(w, `{"eventId":1,"jti":"jti-init-1","revokedAt":%q,"expiresAt":%q}`+"\n", rev, exp)
			fmt.Fprintln(w, `{"type":"synced","latestEventId":1}`)
			flusher.Flush()

			// Send a keepalive (proves keepalive keeps stream open) followed by a resync + snapshot EventID 2 + synced.
			time.Sleep(60 * time.Millisecond)
			fmt.Fprintln(w, `{"type":"keepalive"}`)
			flusher.Flush()
			time.Sleep(60 * time.Millisecond)
			fmt.Fprintln(w, `{"type":"resync","latestEventId":2}`)
			fmt.Fprintf(w, `{"eventId":2,"jti":"jti-resync-2","revokedAt":%q,"expiresAt":%q}`+"\n", rev, exp)
			fmt.Fprintln(w, `{"type":"synced","latestEventId":2}`)
			flusher.Flush()

			// Now stall silently (half-open stream) until daemon's idle timeout cancels the request!
			close(firstStalled)
			<-r.Context().Done()
			return
		}

		// Attempt 2+: verify Last-Event-ID resume header and send missed EventID 3 + synced + keepalives.
		gotLastEventID2.Store(r.Header.Get("Last-Event-ID"))
		fmt.Fprintf(w, `{"eventId":3,"jti":"jti-missed-3","revokedAt":%q,"expiresAt":%q}`+"\n", rev, exp)
		fmt.Fprintln(w, `{"type":"synced","latestEventId":3}`)
		flusher.Flush()
		select {
		case secondSynced <- struct{}{}:
		default:
		}
		ticker := time.NewTicker(40 * time.Millisecond)
		defer ticker.Stop()
		for {
			select {
			case <-r.Context().Done():
				return
			case <-ticker.C:
				fmt.Fprintln(w, `{"type":"keepalive"}`)
				flusher.Flush()
			}
		}
	}))
	defer srv.Close()

	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "node-stream")
	if _, err := mesh.Found(st, id, "node-stream", 1); err != nil {
		t.Fatal(err)
	}

	syncedCh := make(chan struct{}, 4)
	n := startWith(t, ctx, rs, st, func(o *Options) {
		o.RevocationStreamIdleTimeout = 200 * time.Millisecond
		o.OnRevocationStreamConnected = func() {
			select {
			case syncedCh <- struct{}{}:
			default:
			}
		}
	})

	watchCtx, watchCancel := context.WithCancel(ctx)
	watchDone := make(chan error, 1)
	go func() {
		watchDone <- n.d.WatchRevocationStream(watchCtx, srv.URL+"/revocations/stream", "stream-tok")
	}()

	// Wait until attempt 1 has connected (200 OK) but BEFORE synced arrives.
	select {
	case <-firstEntered:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for attempt 1")
	}

	// While unsynced, CheckTokenRevoked and TrackTokenSession MUST fail closed with ErrRevocationStreamUnavailable!
	if err := n.d.CheckTokenRevoked("jti-clean", "sub-clean", "", time.Now().UTC()); !errors.Is(err, ErrRevocationStreamUnavailable) {
		t.Fatalf("unsynced CheckTokenRevoked = %v, want ErrRevocationStreamUnavailable", err)
	}
	if _, err := n.d.TrackTokenSession(TokenSession{ID: "s1", JTI: "jti-clean"}); !errors.Is(err, ErrRevocationStreamUnavailable) {
		t.Fatalf("unsynced TrackTokenSession = %v, want ErrRevocationStreamUnavailable", err)
	}

	// Release initial snapshot + synced.
	close(allowFirstSync)
	select {
	case <-syncedCh:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for initial sync")
	}

	// Now synced: clean token allowed, initial snapshot jti-init-1 rejected!
	if err := n.d.CheckTokenRevoked("jti-clean", "sub-clean", "", time.Now().UTC()); err != nil {
		t.Fatalf("synced clean CheckTokenRevoked = %v, want nil", err)
	}
	if err := n.d.CheckTokenRevoked("jti-init-1", "", "", time.Now().UTC()); !errors.Is(err, ErrTokenRevoked) {
		t.Fatalf("jti-init-1 CheckTokenRevoked = %v, want ErrTokenRevoked", err)
	}

	// Wait until attempt 1 sent keepalive + resync (EventID 2) and stalled.
	select {
	case <-firstStalled:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for resync and stall")
	}

	// Wait for idle timeout to trip, disconnect, reconnect with Last-Event-ID: 2, and sync attempt 2!
	select {
	case <-secondSynced:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for idle-timeout reconnect attempt 2")
	}
	select {
	case <-syncedCh:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for daemon synced callback on attempt 2")
	}

	if got, _ := gotLastEventID2.Load().(string); got != "2" {
		t.Fatalf("reconnect Last-Event-ID = %q, want %q", got, "2")
	}
	if n.d.RevocationStreamResyncs() < 1 {
		t.Fatalf("RevocationStreamResyncs = %d, want >= 1", n.d.RevocationStreamResyncs())
	}
	if n.d.RevocationStreamLastEventID() != 3 {
		t.Fatalf("RevocationStreamLastEventID = %d, want 3", n.d.RevocationStreamLastEventID())
	}
	// Both resync EventID 2 and missed-during-outage EventID 3 MUST now be revoked!
	if err := n.d.CheckTokenRevoked("jti-resync-2", "", "", time.Now().UTC()); !errors.Is(err, ErrTokenRevoked) {
		t.Fatalf("jti-resync-2 CheckTokenRevoked = %v, want ErrTokenRevoked", err)
	}
	if err := n.d.CheckTokenRevoked("jti-missed-3", "", "", time.Now().UTC()); !errors.Is(err, ErrTokenRevoked) {
		t.Fatalf("jti-missed-3 CheckTokenRevoked = %v, want ErrTokenRevoked", err)
	}

	// Stop watcher -> daemon immediately fails closed again (RevocationStreamSynced == false).
	watchCancel()
	select {
	case err := <-watchDone:
		if err != nil {
			t.Fatalf("WatchRevocationStream err on cancel: %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("WatchRevocationStream did not exit after cancel")
	}
	if err := n.d.CheckTokenRevoked("jti-clean", "sub-clean", "", time.Now().UTC()); !errors.Is(err, ErrRevocationStreamUnavailable) {
		t.Fatalf("after stop CheckTokenRevoked = %v, want ErrRevocationStreamUnavailable", err)
	}
}

func TestDaemonWatchRevocationStreamRecoversAcrossRelayRestart(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	// Fresh relay #2 (simulating post-restart relay with a new epoch starting at EventID 0).
	rs2 := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs2.Relay.RevocationAdminToken = "admin-r2"
	rs2.Relay.RevocationStreamToken = "stream-r2"
	rs2.Relay.RevocationKeepalive = 50 * time.Millisecond
	rs2.Start()
	defer rs2.Close()

	// Proxy server: attempt 1 simulates pre-restart relay at epoch-old EventID 5, then drops;
	// attempt 2 forwards directly to fresh relay #2 (new epoch, EventID starts at 0).
	var attempts atomic.Int32
	var gotCursor2 atomic.Value
	attempt2Ready := make(chan struct{})
	proxy := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n := attempts.Add(1)
		if n == 1 {
			fl, _ := w.(http.Flusher)
			w.Header().Set("Content-Type", "application/x-ndjson")
			w.WriteHeader(http.StatusOK)
			exp := time.Now().UTC().Add(time.Hour).Format(time.RFC3339)
			fmt.Fprintf(w, "{\"epoch\":\"epoch-old\",\"eventId\":5,\"jti\":\"jti-old-5\",\"expiresAt\":%q}\n", exp)
			fmt.Fprintf(w, "{\"type\":\"synced\",\"epoch\":\"epoch-old\",\"latestEventId\":5}\n")
			fl.Flush()
			return // Drop connection to simulate relay restart!
		}
		gotCursor2.Store(r.Header.Get("Last-Event-ID"))
		if n == 2 {
			close(attempt2Ready)
		}
		rs2.Relay.ServeHTTP(w, r)
	}))
	defer proxy.Close()

	rsMesh := relaytest.New()
	defer rsMesh.Close()
	st := shortDir(t)
	id := identity(t, st, rsMesh.URL, "rev-restart")
	if _, err := mesh.Found(st, id, "rev-restart", 1); err != nil {
		t.Fatal(err)
	}
	syncedCh := make(chan struct{}, 8)
	n := startWith(t, ctx, rsMesh, st, func(o *Options) {
		o.RevocationStreamIdleTimeout = 5 * time.Second
		o.OnRevocationStreamConnected = func() {
			select {
			case syncedCh <- struct{}{}:
			default:
			}
		}
	})

	watchCtx, watchCancel := context.WithCancel(ctx)
	watchDone := make(chan error, 1)
	go func() {
		watchDone <- n.d.WatchRevocationStream(watchCtx, proxy.URL+"/revocations/stream", "stream-r2")
	}()
	defer func() {
		watchCancel()
		<-watchDone
	}()

	// Wait for attempt 1 (epoch-old, EventID 5) and then attempt 2 (fresh relay #2).
	select {
	case <-syncedCh:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for attempt 1 sync")
	}
	select {
	case <-attempt2Ready:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for reconnect to restarted relay #2")
	}
	select {
	case <-syncedCh:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for attempt 2 sync on restarted relay #2")
	}

	if got, _ := gotCursor2.Load().(string); got != "epoch-old:5" {
		t.Fatalf("reconnect Last-Event-ID = %q, want %q", got, "epoch-old:5")
	}
	if gotEp := n.d.RevocationStreamEpoch(); gotEp != rs2.Relay.RevocationStore().Epoch() {
		t.Fatalf("daemon epoch = %q, want restarted relay epoch %q", gotEp, rs2.Relay.RevocationStore().Epoch())
	}
	if gotID := n.d.RevocationStreamLastEventID(); gotID != 0 {
		t.Fatalf("daemon lastEventID after restart sync = %d, want 0", gotID)
	}

	// Register an active token session, then push a revocation on restarted relay #2 (EventID 1 < old 5).
	kicked := make(chan uint16, 1)
	if _, err := n.d.TrackTokenSession(TokenSession{
		ID:       "sess-post-restart",
		JTI:      "jti-after-restart",
		IssuedAt: time.Now().UTC(),
		Close:    func(code uint16, _ string) { kicked <- code },
	}); err != nil {
		t.Fatalf("TrackTokenSession: %v", err)
	}

	if _, err := rs2.Relay.RevokeJWTWithErr(relayserver.RevocationEvent{JTI: "jti-after-restart"}); err != nil {
		t.Fatalf("RevokeJWTWithErr on relay #2: %v", err)
	}
	select {
	case code := <-kicked:
		if code != wire.CodeNotAdmitted {
			t.Fatalf("kick code = %d, want %d", code, wire.CodeNotAdmitted)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("active session was NOT kicked by revocation after relay restart")
	}
	if err := n.d.CheckTokenRevoked("jti-after-restart", "", "", time.Now().UTC()); !errors.Is(err, ErrTokenRevoked) {
		t.Fatalf("CheckTokenRevoked(jti-after-restart) = %v, want ErrTokenRevoked", err)
	}
	if gotID := n.d.RevocationStreamLastEventID(); gotID != 1 {
		t.Fatalf("daemon lastEventID after post-restart event = %d, want 1", gotID)
	}
}

func TestDaemonWatchRevocationStreamFailsClosedWhenCacheFull(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()
	n := founder(t, ctx, rs, "rev-full-stream", nil)
	// Replace daemon's cache with a 1-slot cache and pre-fill it with 1 unexpired revocation.
	n.d.revocations = NewRevocationCache(1, time.Hour, time.Now)
	if _, _, err := n.d.ApplyRevocationWithErr(RevocationEvent{JTI: "jti-occupy-1"}); err != nil {
		t.Fatalf("pre-fill cache: %v", err)
	}

	// Simulate an already-watched synced stream ingesting a 2nd revocation while cache is full.
	n.d.revStreamWatched.Store(true)
	n.d.revStreamSynced.Store(true)
	n.d.updateRevStreamCursor("ep-1", 1, true)

	kicked := make(chan uint16, 1)
	if _, err := n.d.TrackTokenSession(TokenSession{
		ID:       "sess-full-kick",
		JTI:      "jti-overflow-2",
		IssuedAt: time.Now().UTC(),
		Close:    func(code uint16, _ string) { kicked <- code },
	}); err != nil {
		t.Fatalf("TrackTokenSession: %v", err)
	}

	exp := time.Now().UTC().Add(time.Hour).Format(time.RFC3339)
	streamBody := fmt.Sprintf("{\"epoch\":\"ep-1\",\"eventId\":2,\"jti\":\"jti-overflow-2\",\"expiresAt\":%q}\n", exp)
	n.d.consumeRevocationStreamBody(strings.NewReader(streamBody), nil, nil)

	// Active session MUST still be kicked, stream MUST flip to unsynced (fail closed),
	// and cursor MUST NOT advance to 2!
	select {
	case code := <-kicked:
		if code != wire.CodeNotAdmitted {
			t.Fatalf("kick code = %d, want %d", code, wire.CodeNotAdmitted)
		}
	case <-time.After(time.Second):
		t.Fatal("active session was not kicked when cache was full")
	}
	if n.d.RevocationStreamSynced() {
		t.Fatal("stream stayed synced after ErrRevocationStoreFull")
	}
	if gotID := n.d.RevocationStreamLastEventID(); gotID != 1 {
		t.Fatalf("lastEventID advanced to %d on store-full error; want 1", gotID)
	}
	if err := n.d.CheckTokenRevoked("jti-overflow-2", "", "", time.Now().UTC()); !errors.Is(err, ErrRevocationStreamUnavailable) {
		t.Fatalf("CheckTokenRevoked after store-full = %v, want ErrRevocationStreamUnavailable", err)
	}
}

func TestRevocationStreamDoesNotFollowCrossOriginRedirect(t *testing.T) {
	var received atomic.Int32
	dst := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { received.Add(1) }))
	defer dst.Close()
	src := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, dst.URL, http.StatusTemporaryRedirect)
	}))
	defer src.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	st := shortDir(t)
	id := identity(t, st, src.URL, "redirect-test")
	if _, err := mesh.Found(st, id, "redirect-test", 1); err != nil {
		t.Fatal(err)
	}
	d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none"})
	if err != nil {
		t.Fatal(err)
	}
	_ = d.WatchRevocationStream(ctx, src.URL, "test-secret")
	if got := received.Load(); got != 0 {
		t.Fatalf("redirected requests: %d", got)
	}
}
