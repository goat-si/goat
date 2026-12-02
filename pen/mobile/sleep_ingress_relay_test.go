package mobile

import (
	"bytes"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

type fakeSleepRelay struct {
	mu          sync.Mutex
	srv         *httptest.Server
	items       []sleepRelayEnvelopeWire
	acked       []string
	nextID      int
	failAck     bool
	pullStarted chan struct{}
	pullRelease chan struct{}
	extraItems  int
}

func newFakeSleepRelay(t *testing.T) *fakeSleepRelay {
	t.Helper()
	fr := &fakeSleepRelay{}
	fr.srv = httptest.NewServer(http.HandlerFunc(fr.serveHTTP))
	t.Cleanup(fr.srv.Close)
	return fr
}

func (f *fakeSleepRelay) serveHTTP(w http.ResponseWriter, r *http.Request) {
	const prefix = "/v1/sleep-ingress/"
	if !strings.HasPrefix(r.URL.Path, prefix) {
		http.NotFound(w, r)
		return
	}
	rest := strings.TrimPrefix(r.URL.Path, prefix)
	acct := r.Header.Get("X-Pen-Account-Id")
	tsStr := r.Header.Get("X-Pen-Timestamp")
	sigB64 := r.Header.Get("X-Pen-Signature")
	pubB64 := r.Header.Get("X-Pen-Sign-Pub")
	tsMs, err := strconv.ParseInt(tsStr, 10, 64)
	if err != nil {
		http.Error(w, "bad timestamp", http.StatusBadRequest)
		return
	}
	sig, err1 := ident.B64.DecodeString(sigB64)
	pub, err2 := ident.DecodeKey(pubB64)
	if err1 != nil || err2 != nil {
		http.Error(w, "bad auth headers", http.StatusUnauthorized)
		return
	}

	if strings.HasSuffix(rest, "/ack") && r.Method == http.MethodPost {
		devID := strings.TrimSuffix(rest, "/ack")
		var req sleepAckRequest
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			http.Error(w, "bad json", http.StatusBadRequest)
			return
		}
		msg := SleepIngressAckMessage(devID, req.AccountID, strings.Join(req.AckIDs, ","), tsMs)
		if !ed25519.Verify(pub, msg, sig) || req.Proof != sigB64 || req.TS != tsMs || req.SignPub != pubB64 || req.AccountID != acct || req.DeviceID != devID {
			http.Error(w, "bad ack signature", http.StatusUnauthorized)
			return
		}
		f.mu.Lock()
		failAck := f.failAck
		if !failAck {
			ackSet := map[string]struct{}{}
			for _, id := range req.AckIDs {
				ackSet[id] = struct{}{}
				f.acked = append(f.acked, id)
			}
			kept := f.items[:0]
			for _, item := range f.items {
				if _, ok := ackSet[item.ID]; !ok {
					kept = append(kept, item)
				}
			}
			f.items = kept
		}
		f.mu.Unlock()
		if failAck {
			http.Error(w, "ack unavailable", http.StatusServiceUnavailable)
			return
		}
		w.WriteHeader(http.StatusNoContent)
		return
	}

	devID := rest
	switch r.Method {
	case http.MethodPost:
		var req sleepPostRequest
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			http.Error(w, "bad json", http.StatusBadRequest)
			return
		}
		rawEnv, err := ident.B64.DecodeString(req.Envelope)
		if err != nil {
			http.Error(w, "bad envelope b64", http.StatusBadRequest)
			return
		}
		digest := sha256.Sum256(rawEnv)
		msg := SleepIngressPostMessage(devID, req.AccountID, ident.B64.EncodeToString(digest[:]), tsMs)
		if !ed25519.Verify(pub, msg, sig) || req.Proof != sigB64 || req.TS != tsMs || req.SignPub != pubB64 || req.AccountID != acct || req.DeviceID != devID {
			http.Error(w, "bad post signature", http.StatusUnauthorized)
			return
		}
		f.mu.Lock()
		f.nextID++
		id := fmt.Sprintf("env_%d", f.nextID)
		f.items = append(f.items, sleepRelayEnvelopeWire{
			ID:           id,
			Envelope:     req.Envelope,
			ReceivedAtMs: tsMs,
		})
		f.mu.Unlock()
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusCreated)
		_ = json.NewEncoder(w).Encode(sleepPostResponse{ID: id, QueuedAtMs: tsMs})

	case http.MethodGet:
		cursor := r.URL.Query().Get("cursor")
		limit, err := strconv.Atoi(r.URL.Query().Get("limit"))
		if err != nil || limit <= 0 {
			http.Error(w, "bad limit", http.StatusBadRequest)
			return
		}
		msg := SleepIngressPullMessage(devID, acct, cursor, limit, tsMs)
		if !ed25519.Verify(pub, msg, sig) {
			http.Error(w, "bad pull signature", http.StatusUnauthorized)
			return
		}
		f.mu.Lock()
		started := f.pullStarted
		release := f.pullRelease
		f.mu.Unlock()
		if started != nil {
			select {
			case started <- struct{}{}:
			default:
			}
		}
		if release != nil {
			select {
			case <-release:
			case <-r.Context().Done():
				return
			}
		}

		f.mu.Lock()
		startIdx := 0
		if cursor != "" {
			if n, err := strconv.Atoi(cursor); err == nil && n >= 0 {
				startIdx = n
			}
		}
		if startIdx > len(f.items) {
			startIdx = len(f.items)
		}
		endIdx := startIdx + limit + f.extraItems
		if endIdx > len(f.items) {
			endIdx = len(f.items)
		}
		batch := append([]sleepRelayEnvelopeWire(nil), f.items[startIdx:endIdx]...)
		hasMore := endIdx < len(f.items)
		nextCursor := ""
		if hasMore {
			nextCursor = strconv.Itoa(endIdx)
		}
		f.mu.Unlock()

		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(sleepRelayPullResponse{
			Envelopes:  batch,
			NextCursor: nextCursor,
			HasMore:    hasMore,
		})

	default:
		w.WriteHeader(http.StatusMethodNotAllowed)
	}
}

func TestSleepIngressDirectOpenSealedEnvelope(t *testing.T) {
	q, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()

	// PrivateKey round-trip restore.
	privCopy := q.PrivateKey()
	if len(privCopy) != 32 {
		t.Fatalf("PrivateKey len = %d, want 32", len(privCopy))
	}
	restored, err := SleepIngressQueueFromPrivateKey(privCopy, 8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer restored.Stop()
	if !bytes.Equal(restored.PublicKey(), q.PublicKey()) {
		t.Fatal("restored keypair public key mismatch")
	}

	// Direct v1 open (raw + base64url).
	env, err := SealSleepEnvelope(q.PublicKey(), []byte(`{"event":"wake"}`))
	if err != nil {
		t.Fatal(err)
	}
	pt, err := q.OpenSealedEnvelope(env)
	if err != nil || string(pt) != `{"event":"wake"}` {
		t.Fatalf("OpenSealedEnvelope = %q, err=%v", pt, err)
	}
	ptB64, err := q.OpenSealedEnvelopeBase64(ident.B64.EncodeToString(env))
	if err != nil || string(ptB64) != `{"event":"wake"}` {
		t.Fatalf("OpenSealedEnvelopeBase64 = %q, err=%v", ptB64, err)
	}

	// Enable trusted sender authentication -> unsigned rejected, trusted signed accepted.
	trusted, _ := NewIdentity()
	stranger, _ := NewIdentity()
	if err := q.AddTrustedSender(trusted.id.SignPub); err != nil {
		t.Fatal(err)
	}
	q.RequireAuthenticatedSender(true)

	if _, err := q.OpenSealedEnvelope(env); !errors.Is(err, ErrSleepEnvelopeUntrusted) {
		t.Fatalf("unsigned direct open = %v, want ErrSleepEnvelopeUntrusted", err)
	}
	strangerEnv, _ := SealSleepEnvelopeSigned(q.PublicKey(), stranger, []byte("no"))
	if _, err := q.OpenSealedEnvelope(strangerEnv); !errors.Is(err, ErrSleepEnvelopeUntrusted) {
		t.Fatalf("untrusted direct open = %v, want ErrSleepEnvelopeUntrusted", err)
	}
	signedEnv, err := SealSleepEnvelopeSigned(q.PublicKey(), trusted, []byte("trusted-direct"))
	if err != nil {
		t.Fatal(err)
	}
	ptSigned, err := q.OpenSealedEnvelopeBase64(ident.B64.EncodeToString(signedEnv))
	if err != nil || string(ptSigned) != "trusted-direct" {
		t.Fatalf("signed direct open = %q, err=%v", ptSigned, err)
	}
	if _, err := q.OpenSealedEnvelopeBase64("!!!not-base64!!!"); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("bad b64 = %v, want ErrSleepEnvelopeInvalid", err)
	}
	if _, err := q.OpenSealedEnvelopeBase64(strings.Repeat("A", 4096)); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("oversized b64 = %v, want ErrSleepEnvelopeInvalid", err)
	}

	q.Stop()
	if q.PrivateKey() != nil {
		t.Fatal("PrivateKey non-nil after Stop")
	}
	if _, err := q.OpenSealedEnvelope(signedEnv); !errors.Is(err, ErrSleepQueueStopped) {
		t.Fatalf("OpenSealedEnvelope after Stop = %v, want ErrSleepQueueStopped", err)
	}
}

func TestSleepIngressRelayPullMixedBatchAckAndPagination(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	trustedNode, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	untrustedNode, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}

	q, err := NewSleepIngressQueue(16, 128)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()
	if err := q.AddTrustedSender(trustedNode.id.SignPub); err != nil {
		t.Fatal(err)
	}
	q.RequireAuthenticatedSender(true)

	accountID := "acct_sleep_01"
	deviceID := "iphone-16-sleep"
	client, err := NewSleepIngressClient(fr.srv.URL, accountID, deviceID, 5000)
	if err != nil {
		t.Fatal(err)
	}

	// Post 2 valid signed envelopes, 1 tampered ciphertext, 1 untrusted sender, 1 oversized payload.
	valid1, err := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, []byte("job-1"))
	if err != nil {
		t.Fatal(err)
	}
	tampered := append([]byte(nil), valid1...)
	tampered[len(tampered)-1] ^= 0xff

	untrusted, err := SealSleepEnvelopeSigned(q.PublicKey(), untrustedNode, []byte("spoof"))
	if err != nil {
		t.Fatal(err)
	}
	oversized, err := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, bytes.Repeat([]byte("z"), 129))
	if err != nil {
		t.Fatal(err)
	}
	valid2, err := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, []byte("job-2"))
	if err != nil {
		t.Fatal(err)
	}

	var postedIDs []string
	for _, env := range [][]byte{valid1, tampered, untrusted, oversized, valid2} {
		postRes, err := client.PostEnvelope(trustedNode, env)
		if err != nil {
			t.Fatalf("PostEnvelope: %v", err)
		}
		if postRes.StatusCode != http.StatusCreated || postRes.EnvelopeID == "" {
			t.Fatalf("unexpected postRes: %+v", postRes)
		}
		postedIDs = append(postedIDs, postRes.EnvelopeID)
	}

	// Pull first page of 3 with autoAck=false to verify pagination, SenderPub, and EnvelopeDigest.
	page1, err := client.Pull(phone, q, "", 3, false)
	if err != nil {
		t.Fatalf("Pull page1: %v", err)
	}
	wantSum1 := sha256.Sum256(valid1)
	wantDigest1 := ident.B64.EncodeToString(wantSum1[:])
	if page1.Count() != 1 || string(page1.Item(0)) != "job-1" || page1.EnvelopeID(0) != postedIDs[0] {
		t.Fatalf("page1 valid mismatch: count=%d item0=%q id0=%q", page1.Count(), page1.Item(0), page1.EnvelopeID(0))
	}
	if page1.SenderPub(0) != trustedNode.SignPub() {
		t.Fatalf("page1 SenderPub = %q, want %q", page1.SenderPub(0), trustedNode.SignPub())
	}
	if page1.EnvelopeDigest(0) != wantDigest1 {
		t.Fatalf("page1 EnvelopeDigest = %q, want %q", page1.EnvelopeDigest(0), wantDigest1)
	}
	if page1.RejectedCount() != 2 || page1.RejectedID(0) != postedIDs[1] || page1.RejectedID(1) != postedIDs[2] || page1.LastError() == "" {
		t.Fatalf("page1 rejected mismatch: count=%d ids=[%q,%q] lastErr=%q", page1.RejectedCount(), page1.RejectedID(0), page1.RejectedID(1), page1.LastError())
	}
	if !page1.HasMore() || page1.NextCursor() != "3" || page1.AckedCount() != 0 {
		t.Fatalf("page1 pagination/ack mismatch: hasMore=%v cursor=%q acked=%d", page1.HasMore(), page1.NextCursor(), page1.AckedCount())
	}

	// Pull second page using cursor with autoAck=true: only valid2 is acked; oversized is rejected & unacked.
	page2, err := client.Pull(phone, q, page1.NextCursor(), 3, true)
	if err != nil {
		t.Fatalf("Pull page2: %v", err)
	}
	if page2.Count() != 1 || string(page2.Item(0)) != "job-2" || page2.EnvelopeID(0) != postedIDs[4] {
		t.Fatalf("page2 valid mismatch: count=%d item0=%q id0=%q", page2.Count(), page2.Item(0), page2.EnvelopeID(0))
	}
	if page2.RejectedCount() != 1 || page2.RejectedID(0) != postedIDs[3] {
		t.Fatalf("page2 rejected mismatch: count=%d id0=%q", page2.RejectedCount(), page2.RejectedID(0))
	}
	if page2.HasMore() || page2.AckedCount() != 1 || page2.AckError() != "" {
		t.Fatalf("page2 ack mismatch: hasMore=%v acked=%d ackErr=%q", page2.HasMore(), page2.AckedCount(), page2.AckError())
	}

	// Verify only postedIDs[4] was acked on the relay so far.
	fr.mu.Lock()
	ackedNow := append([]string(nil), fr.acked...)
	fr.mu.Unlock()
	if len(ackedNow) != 1 || ackedNow[0] != postedIDs[4] {
		t.Fatalf("acked = %v, want [%s]", ackedNow, postedIDs[4])
	}

	// Explicit Ack of page1's valid ID removes it from the relay.
	if err := q.AckRelay(phone, fr.srv.URL, accountID, deviceID, page1.EnvelopeDigest(0), 5000); err != nil {
		t.Fatalf("explicit Ack: %v", err)
	}

	// If autoAck fails, decrypted payloads are STILL returned with AckError populated.
	valid3, _ := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, []byte("job-3"))
	if _, err := client.PostEnvelope(trustedNode, valid3); err != nil {
		t.Fatal(err)
	}
	fr.mu.Lock()
	fr.failAck = true
	fr.mu.Unlock()

	resFailAck, err := client.Pull(phone, q, "", 16, true)
	if err != nil {
		t.Fatalf("Pull when ack fails should still return decrypted items, got err: %v", err)
	}
	if resFailAck.Count() != 1 || string(resFailAck.Item(0)) != "job-3" || resFailAck.AckedCount() != 0 || resFailAck.AckError() == "" {
		t.Fatalf("unexpected ack-fail pull result: count=%d acked=%d ackErr=%q", resFailAck.Count(), resFailAck.AckedCount(), resFailAck.AckError())
	}
}

func TestSleepIngressManualAckRedeliversAfterConsumerFailure(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	sender, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	q, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()
	if err := q.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	sealed, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte("retry-me"))
	if err != nil {
		t.Fatal(err)
	}
	client, err := NewSleepIngressClient(fr.srv.URL, "acct_retry", "dev_retry", 5000)
	if err != nil {
		t.Fatal(err)
	}
	posted, err := client.PostEnvelope(sender, sealed)
	if err != nil {
		t.Fatal(err)
	}
	first, err := client.Pull(phone, q, "", 8, false)
	if err != nil || first.Count() != 1 || first.EnvelopeID(0) != posted.EnvelopeID || string(first.Item(0)) != "retry-me" {
		t.Fatalf("first pull: result=%+v err=%v", first, err)
	}
	// The consumer failed before persistence, so it does not send an ACK.
	if err := q.ReleaseRelayLease(first.EnvelopeDigest(0)); err != nil {
		t.Fatal(err)
	}
	redelivered, err := client.Pull(phone, q, "", 8, false)
	if err != nil {
		t.Fatal(err)
	}
	if redelivered.Count() != 1 || redelivered.EnvelopeID(0) != posted.EnvelopeID || string(redelivered.Item(0)) != "retry-me" {
		t.Fatalf("unacknowledged message was not redelivered: count=%d rejected=%d lastError=%q", redelivered.Count(), redelivered.RejectedCount(), redelivered.LastError())
	}
}

func TestSleepIngressAutoAckFailureRedelivers(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	sender, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	q, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()
	if err := q.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	sealed, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte("one-time"))
	if err != nil {
		t.Fatal(err)
	}
	client, err := NewSleepIngressClient(fr.srv.URL, "acct_restart", "dev_restart", 5000)
	if err != nil {
		t.Fatal(err)
	}
	posted, err := client.PostEnvelope(sender, sealed)
	if err != nil {
		t.Fatal(err)
	}
	fr.mu.Lock()
	fr.failAck = true
	fr.mu.Unlock()
	first, err := client.Pull(phone, q, "", 8, true)
	if err != nil || first.Count() != 1 || first.AckedCount() != 0 || first.AckError() == "" {
		t.Fatalf("initial failed ACK: result=%+v err=%v", first, err)
	}
	redelivered, err := client.Pull(phone, q, "", 8, false)
	if err != nil {
		t.Fatal(err)
	}
	if redelivered.Count() != 1 || redelivered.EnvelopeID(0) != posted.EnvelopeID || string(redelivered.Item(0)) != "one-time" {
		t.Fatalf("message lost after failed auto ACK: count=%d rejected=%d lastError=%q", redelivered.Count(), redelivered.RejectedCount(), redelivered.LastError())
	}
	fr.mu.Lock()
	fr.failAck = false
	fr.mu.Unlock()
	if err := q.AckRelay(phone, fr.srv.URL, "acct_restart", "dev_restart", redelivered.EnvelopeDigest(0), 5000); err != nil {
		t.Fatalf("retry ACK after auto ACK failure: %v", err)
	}
}

func TestSleepIngressRelayAuthByDefaultReplayProtectionRedirectsAndErrorTruncation(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, _ := NewIdentity()
	trustedNode, _ := NewIdentity()

	// 1. Auth-by-default: PullFromRelay MUST fail when no trusted sender is configured.
	unauthQ, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer unauthQ.Stop()
	if _, err := unauthQ.PullFromRelay(phone, fr.srv.URL, "acct_auth", "dev_auth", "", 4, false, 5000); !errors.Is(err, ErrSleepAuthNotConfigured) || !errors.Is(err, ErrSleepEnvelopeUntrusted) {
		t.Fatalf("PullFromRelay without trusted sender = %v, want ErrSleepAuthNotConfigured / ErrSleepEnvelopeUntrusted", err)
	}
	unauthQ.RequireAuthenticatedSender(true)
	if _, err := unauthQ.PullFromRelay(phone, fr.srv.URL, "acct_auth", "dev_auth", "", 4, false, 5000); !errors.Is(err, ErrSleepAuthNotConfigured) {
		t.Fatalf("PullFromRelay with requireAuth=true but 0 senders = %v, want ErrSleepAuthNotConfigured", err)
	}

	// 2. Replay protection: relay re-serving an already-decrypted envelope under a new relay message ID is rejected.
	q, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()
	if err := q.AddTrustedSender(trustedNode.id.SignPub); err != nil {
		t.Fatal(err)
	}
	sealedOnce, err := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, []byte("one-time-command"))
	if err != nil {
		t.Fatal(err)
	}
	client, err := NewSleepIngressClient(fr.srv.URL, "acct_replay", "dev_replay", 5000)
	if err != nil {
		t.Fatal(err)
	}
	post1, err := client.PostEnvelope(trustedNode, sealedOnce)
	if err != nil {
		t.Fatal(err)
	}
	firstPull, err := client.Pull(phone, q, "", 8, true)
	if err != nil || firstPull.Count() != 1 || string(firstPull.Item(0)) != "one-time-command" || firstPull.EnvelopeID(0) != post1.EnvelopeID {
		t.Fatalf("first pull failed: res=%+v err=%v", firstPull, err)
	}
	// Malicious relay re-inserts the exact same sealed envelope bytes under a brand-new message ID.
	postReplay, err := client.PostEnvelope(trustedNode, sealedOnce)
	if err != nil {
		t.Fatal(err)
	}
	if postReplay.EnvelopeID == post1.EnvelopeID {
		t.Fatalf("expected distinct replay message ID, got %q", postReplay.EnvelopeID)
	}
	replayPull, err := client.Pull(phone, q, "", 8, false)
	if err != nil {
		t.Fatalf("replay pull returned transport error: %v", err)
	}
	if replayPull.Count() != 0 || replayPull.RejectedCount() != 1 || replayPull.RejectedID(0) != postReplay.EnvelopeID || !strings.Contains(replayPull.LastError(), ErrSleepEnvelopeReplay.Error()) {
		t.Fatalf("replay not rejected cleanly: count=%d rejected=%d rejID=%q lastErr=%q", replayPull.Count(), replayPull.RejectedCount(), replayPull.RejectedID(0), replayPull.LastError())
	}

	// 3. HTTP redirects are refused on POST, GET, and ACK (never resend X-Pen-* headers to redirect target).
	redirectHits := 0
	redirectTarget := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		redirectHits++
		w.WriteHeader(http.StatusOK)
	}))
	defer redirectTarget.Close()
	redirectSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, redirectTarget.URL+"/steal", http.StatusTemporaryRedirect)
	}))
	defer redirectSrv.Close()

	if _, err := PostSealedSleepEnvelope(trustedNode, redirectSrv.URL, "acct_1", "dev_1", sealedOnce, 5000); err == nil || !strings.Contains(err.Error(), "redirects are refused") {
		t.Fatalf("POST redirect err = %v, want redirect refusal", err)
	}
	if _, err := q.PullFromRelay(phone, redirectSrv.URL, "acct_1", "dev_1", "", 4, false, 5000); err == nil || !strings.Contains(err.Error(), "redirects are refused") {
		t.Fatalf("GET redirect err = %v, want redirect refusal", err)
	}
	if err := ackRelaySleepEnvelopesCtx(q.ctx, phone, redirectSrv.URL, "acct_1", "dev_1", []string{"env_1"}, 5000); err == nil || !strings.Contains(err.Error(), "redirects are refused") {
		t.Fatalf("ACK redirect err = %v, want redirect refusal", err)
	}
	if redirectHits != 0 {
		t.Fatalf("redirect target was contacted %d times, want 0", redirectHits)
	}

	// 4. Huge relay error bodies are truncated in Go error strings.
	hugeErrSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
		_, _ = w.Write(bytes.Repeat([]byte("E"), 8192))
	}))
	defer hugeErrSrv.Close()
	_, err = q.PullFromRelay(phone, hugeErrSrv.URL, "acct_1", "dev_1", "", 4, false, 5000)
	if err == nil || len(err.Error()) > 640 || !strings.Contains(err.Error(), "...(truncated)") {
		t.Fatalf("expected truncated error body (<=640 chars), got len=%d err=%q", len(err.Error()), err)
	}
}

func TestSleepIngressRelayErrorsURLValidationAndConcurrentStop(t *testing.T) {
	phone, _ := NewIdentity()
	trustedNode, _ := NewIdentity()
	q, err := NewSleepIngressQueue(4, 128)
	if err != nil {
		t.Fatal(err)
	}
	if err := q.AddTrustedSender(trustedNode.id.SignPub); err != nil {
		t.Fatal(err)
	}

	// URL & input validation: plain http non-loopback rejected, credentials/query rejected.
	if _, err := NewSleepIngressClient("http://relay.example.com", "acct_1", "dev_1", 5000); err == nil {
		t.Fatal("accepted plain http non-loopback sleep ingress URL")
	}
	if _, err := NewSleepIngressClient("https://user:pass@relay.example.com", "acct_1", "dev_1", 5000); err == nil {
		t.Fatal("accepted sleep ingress URL with userinfo")
	}
	if _, err := NewSleepIngressClient("https://relay.example.com?x=1", "acct_1", "dev_1", 5000); err == nil {
		t.Fatal("accepted sleep ingress URL with query")
	}
	if _, err := NewSleepIngressClient("https://relay.example.com", "acct_1", "dev_1", 5000); err != nil {
		t.Fatalf("valid https sleep ingress URL rejected: %v", err)
	}

	// Relay returning more envelopes than limit is rejected.
	fr := newFakeSleepRelay(t)
	env1, _ := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, []byte("a"))
	env2, _ := SealSleepEnvelopeSigned(q.PublicKey(), trustedNode, []byte("b"))
	_, _ = PostSealedSleepEnvelope(trustedNode, fr.srv.URL, "acct_1", "dev_1", env1, 5000)
	_, _ = PostSealedSleepEnvelope(trustedNode, fr.srv.URL, "acct_1", "dev_1", env2, 5000)
	fr.mu.Lock()
	fr.extraItems = 1
	fr.mu.Unlock()
	if _, err := q.PullFromRelay(phone, fr.srv.URL, "acct_1", "dev_1", "", 1, false, 5000); err == nil || !strings.Contains(err.Error(), "exceeding requested limit") {
		t.Fatalf("oversized relay batch err = %v, want limit error", err)
	}
	fr.mu.Lock()
	fr.extraItems = 0
	fr.mu.Unlock()

	// Strict JSON rejection on malformed / unknown field relay response.
	badSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"envelopes":[],"unknownField":true}`))
	}))
	defer badSrv.Close()
	if _, err := q.PullFromRelay(phone, badSrv.URL, "acct_1", "dev_1", "", 4, false, 5000); err == nil {
		t.Fatal("accepted relay response with unknown JSON field")
	}

	// Timeout handling.
	slowRelease := make(chan struct{})
	defer close(slowRelease)
	slowSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		select {
		case <-slowRelease:
		case <-r.Context().Done():
		}
	}))
	defer slowSrv.Close()
	if _, err := q.PullFromRelay(phone, slowSrv.URL, "acct_1", "dev_1", "", 4, false, 80); err == nil {
		t.Fatal("expected timeout error from slow relay")
	}

	// Concurrent PullFromRelay + Stop() race test: Stop cancels in-flight HTTP, zeroes keys, never acks.
	fr.mu.Lock()
	fr.pullStarted = make(chan struct{}, 1)
	fr.pullRelease = make(chan struct{})
	fr.mu.Unlock()
	defer close(fr.pullRelease)

	privAlias := q.privBytes
	errCh := make(chan error, 1)
	go func() {
		_, pullErr := q.PullFromRelay(phone, fr.srv.URL, "acct_1", "dev_1", "", 4, true, 5000)
		errCh <- pullErr
	}()

	select {
	case <-fr.pullStarted:
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for PullFromRelay to reach relay")
	}
	q.Stop()

	select {
	case pullErr := <-errCh:
		if !errors.Is(pullErr, ErrSleepQueueStopped) {
			t.Fatalf("concurrent pull after Stop = %v, want ErrSleepQueueStopped", pullErr)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("PullFromRelay did not unblock after Stop()")
	}
	assertAllZero(t, "stopped sleepQueue privBytes", privAlias)
	fr.mu.Lock()
	if len(fr.acked) != 0 {
		fr.mu.Unlock()
		t.Fatalf("stopped pull unexpectedly acked envelopes: %v", fr.acked)
	}
	fr.mu.Unlock()
}

func TestSleepIngressLeaseAckAndRestore(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, _ := NewIdentity()
	otherPhone, _ := NewIdentity()
	sender, _ := NewIdentity()
	q, _ := NewSleepIngressQueue(8, 256)
	defer q.Stop()
	otherQueue, _ := NewSleepIngressQueue(8, 256)
	defer otherQueue.Stop()
	if err := q.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	sealed, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte("persisted"))
	if err != nil {
		t.Fatal(err)
	}
	client, _ := NewSleepIngressClient(fr.srv.URL, "acct_lease", "dev_lease", 5000)
	posted, err := client.PostEnvelope(sender, sealed)
	if err != nil {
		t.Fatal(err)
	}
	first, err := client.Pull(phone, q, "", 8, false)
	if err != nil || first.Count() != 1 {
		t.Fatalf("first pull: %+v %v", first, err)
	}
	digest := first.EnvelopeDigest(0)
	if err := otherQueue.AckRelay(phone, fr.srv.URL, "acct_lease", "dev_lease", digest, 5000); err == nil {
		t.Fatal("wrong queue ACK succeeded")
	}
	if err := q.AckRelay(otherPhone, fr.srv.URL, "acct_lease", "dev_lease", digest, 5000); err == nil {
		t.Fatal("wrong identity ACK succeeded")
	}
	if err := q.AckRelay(phone, fr.srv.URL, "acct_lease", "wrong_device", digest, 5000); err == nil {
		t.Fatal("wrong device ACK succeeded")
	}
	leased, err := client.Pull(phone, q, "", 8, false)
	if err != nil || leased.Count() != 0 {
		t.Fatalf("leased item returned: %+v %v", leased, err)
	}
	// Expire the lease deterministically without a wall-clock sleep.
	q.mu.Lock()
	for d, l := range q.leases {
		l.until = time.Time{}
		q.leases[d] = l
	}
	q.mu.Unlock()
	wrongIdentity, err := client.Pull(otherPhone, q, "", 8, false)
	if err != nil || wrongIdentity.Count() != 0 || wrongIdentity.RejectedCount() != 1 {
		t.Fatalf("expired lease transferred to another identity: %+v %v", wrongIdentity, err)
	}
	retry, err := client.Pull(phone, q, "", 8, false)
	if err != nil || retry.Count() != 1 || retry.EnvelopeID(0) != posted.EnvelopeID || retry.EnvelopeDigest(0) != digest || string(retry.Item(0)) != "persisted" {
		t.Fatalf("retry: %+v %v", retry, err)
	}
	fr.mu.Lock()
	fr.failAck = true
	fr.mu.Unlock()
	if err := q.AckRelay(phone, fr.srv.URL, "acct_lease", "dev_lease", digest, 5000); err == nil {
		t.Fatal("expected ACK failure")
	}
	failed, err := client.Pull(phone, q, "", 8, false)
	if err != nil || failed.Count() != 1 || failed.EnvelopeDigest(0) != digest {
		t.Fatalf("failed ACK lost item: %+v %v", failed, err)
	}
	fr.mu.Lock()
	fr.failAck = false
	fr.mu.Unlock()
	if err := q.AckRelay(phone, fr.srv.URL, "acct_lease", "dev_lease", digest, 5000); err != nil {
		t.Fatal(err)
	}
	state, err := q.ExportState()
	if err != nil {
		t.Fatal(err)
	}
	restored, err := SleepIngressQueueFromState(state, 8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer restored.Stop()
	if err := restored.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	if _, err := client.PostEnvelope(sender, sealed); err != nil {
		t.Fatal(err)
	}
	replay, err := client.Pull(phone, restored, "", 8, false)
	if err != nil || replay.Count() != 0 || replay.RejectedCount() != 1 || !strings.Contains(replay.LastError(), ErrSleepEnvelopeReplay.Error()) {
		t.Fatalf("restored replay: %+v %v", replay, err)
	}
}

func TestSleepIngressAckAfterLeaseRedelivery(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, _ := NewIdentity()
	otherPhone, _ := NewIdentity()
	sender, _ := NewIdentity()
	q, _ := NewSleepIngressQueue(8, 256)
	defer q.Stop()
	if err := q.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	client, _ := NewSleepIngressClient(fr.srv.URL, "acct_lease", "dev_lease", 5000)
	post := func(payload string) {
		t.Helper()
		sealed, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte(payload))
		if err != nil {
			t.Fatal(err)
		}
		if _, err := client.PostEnvelope(sender, sealed); err != nil {
			t.Fatal(err)
		}
	}
	post("first")
	first, err := client.Pull(phone, q, "", 8, false)
	if err != nil || first.Count() != 1 {
		t.Fatalf("consumer A pull: %+v %v", first, err)
	}
	digest := first.EnvelopeDigest(0)
	if err := q.ReleaseRelayLease(digest); err != nil {
		t.Fatal(err)
	}
	second, err := client.Pull(phone, q, "", 8, false)
	if err != nil || second.Count() != 1 || second.EnvelopeDigest(0) != digest {
		t.Fatalf("consumer B redelivery: %+v %v", second, err)
	}
	if err := q.AckRelay(phone, fr.srv.URL, "acct_lease", "dev_lease", digest, 5000); err != nil {
		t.Fatalf("consumer A ACK: %v", err)
	}
	if err := q.AckRelay(phone, fr.srv.URL, "acct_lease", "dev_lease", second.EnvelopeDigest(0), 5000); err != nil {
		t.Fatalf("consumer B ACK: %v", err)
	}
	fr.mu.Lock()
	acked := len(fr.acked)
	fr.mu.Unlock()
	if acked != 1 {
		t.Fatalf("repeated ACK sent to relay: got %d acknowledgements", acked)
	}
	post("second")
	pending, err := client.Pull(phone, q, "", 8, false)
	if err != nil || pending.Count() != 1 {
		t.Fatalf("pending pull: %+v %v", pending, err)
	}
	mixed := digest + "," + pending.EnvelopeDigest(0)
	if err := q.AckRelay(otherPhone, fr.srv.URL, "acct_lease", "dev_lease", mixed, 5000); err == nil {
		t.Fatal("wrong identity ACK of unconsumed digest succeeded")
	}
	if err := q.AckRelay(phone, fr.srv.URL, "acct_lease", "dev_lease", mixed, 5000); err != nil {
		t.Fatalf("mixed consumed and pending ACK: %v", err)
	}
}

func TestSleepIngressStateClampsFutureTimestamp(t *testing.T) {
	q, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()
	var digest [sha256.Size]byte
	digest[0] = 1
	state := sleepIngressState{Version: 2, PrivateKey: q.PrivateKey(), Consumed: []sleepIngressConsumed{{
		Digest: ident.B64.EncodeToString(digest[:]), At: time.Now().Add(24 * time.Hour).UnixMilli(),
	}}}
	raw, err := json.Marshal(state)
	if err != nil {
		t.Fatal(err)
	}
	before := time.Now().UnixMilli()
	restored, err := SleepIngressQueueFromState(raw, 8, 256)
	if err != nil {
		t.Fatalf("restore future timestamp: %v", err)
	}
	defer restored.Stop()
	after := time.Now().UnixMilli()
	if !bytes.Equal(restored.PublicKey(), q.PublicKey()) || !restored.isDigestSeenLocked(digest) {
		t.Fatal("restore lost key or consumed digest")
	}
	if at := restored.seenAt[digest]; at < before || at > after {
		t.Fatalf("timestamp not clamped to restore time: %d outside [%d, %d]", at, before, after)
	}
}

func TestSleepIngressConcurrentPullLeasesOnce(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, _ := NewIdentity()
	sender, _ := NewIdentity()
	q, _ := NewSleepIngressQueue(8, 256)
	defer q.Stop()
	if err := q.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	sealed, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte("concurrent"))
	if err != nil {
		t.Fatal(err)
	}
	client, _ := NewSleepIngressClient(fr.srv.URL, "acct_concurrent", "dev_concurrent", 5000)
	if _, err := client.PostEnvelope(sender, sealed); err != nil {
		t.Fatal(err)
	}
	start := make(chan struct{})
	type outcome struct {
		count int
		err   error
	}
	out := make(chan outcome, 2)
	for i := 0; i < 2; i++ {
		go func() {
			<-start
			res, err := client.Pull(phone, q, "", 8, false)
			if err != nil {
				out <- outcome{err: err}
				return
			}
			out <- outcome{count: res.Count()}
		}()
	}
	close(start)
	a, b := <-out, <-out
	if a.err != nil || b.err != nil || a.count+b.count != 1 {
		t.Fatalf("concurrent results: %+v %+v", a, b)
	}
}

func TestSleepIngressRestartBeforeAckRedelivers(t *testing.T) {
	fr := newFakeSleepRelay(t)
	phone, _ := NewIdentity()
	sender, _ := NewIdentity()
	q, _ := NewSleepIngressQueue(8, 256)
	defer q.Stop()
	if err := q.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	sealed, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte("restart"))
	if err != nil {
		t.Fatal(err)
	}
	client, _ := NewSleepIngressClient(fr.srv.URL, "acct_restart", "dev_restart", 5000)
	if _, err := client.PostEnvelope(sender, sealed); err != nil {
		t.Fatal(err)
	}
	first, err := client.Pull(phone, q, "", 8, false)
	if err != nil || first.Count() != 1 {
		t.Fatalf("first: %+v %v", first, err)
	}
	state, err := q.ExportState()
	if err != nil {
		t.Fatal(err)
	}
	restored, err := SleepIngressQueueFromState(state, 8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer restored.Stop()
	if err := restored.AddTrustedSender(sender.id.SignPub); err != nil {
		t.Fatal(err)
	}
	retry, err := client.Pull(phone, restored, "", 8, false)
	if err != nil || retry.Count() != 1 || retry.EnvelopeDigest(0) != first.EnvelopeDigest(0) {
		t.Fatalf("restart retry: %+v %v", retry, err)
	}
}

func TestSleepIngressStateBoundsAndExpiry(t *testing.T) {
	q, err := NewSleepIngressQueue(8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer q.Stop()
	var old, recent [sha256.Size]byte
	old[0], recent[0] = 1, 2
	state := sleepIngressState{Version: 2, PrivateKey: q.PrivateKey(), Consumed: []sleepIngressConsumed{
		{Digest: ident.B64.EncodeToString(old[:]), At: time.Now().Add(-sleepIngressConsumedTTL - time.Hour).UnixMilli()},
		{Digest: ident.B64.EncodeToString(recent[:]), At: time.Now().UnixMilli()},
	}}
	raw, err := json.Marshal(state)
	if err != nil {
		t.Fatal(err)
	}
	restored, err := SleepIngressQueueFromState(raw, 8, 256)
	if err != nil {
		t.Fatal(err)
	}
	defer restored.Stop()
	if restored.isDigestSeenLocked(old) || !restored.isDigestSeenLocked(recent) {
		t.Fatal("expired digest retained or recent digest lost")
	}
	state.Consumed = make([]sleepIngressConsumed, maxSleepSeenDigests+1)
	raw, err = json.Marshal(state)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := SleepIngressQueueFromState(raw, 8, 256); err == nil {
		t.Fatal("oversized digest set accepted")
	}
	if _, err := SleepIngressQueueFromState(bytes.Repeat([]byte("x"), maxSleepIngressStateBytes+1), 8, 256); err == nil {
		t.Fatal("oversized state accepted")
	}
}
