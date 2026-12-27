package daemon

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"os"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func makeSignedTempWebGrant(
	t *testing.T,
	approverPriv ed25519.PrivateKey,
	approverPhoneID string,
	accountID, meshID, targetNodeID string,
	sessionID, grantID, nonce, origin string,
	web *ident.Identity,
	issuedAtMs, ttlMs, idleMs uint64,
) *login.TempWebGrantV1 {
	t.Helper()
	pub := approverPriv.Public().(ed25519.PublicKey)
	g := &login.TempWebGrantV1{
		V:               1,
		GrantID:         grantID,
		AccountID:       accountID,
		MeshID:          meshID,
		TargetNodeID:    targetNodeID,
		SessionID:       sessionID,
		Nonce:           nonce,
		Origin:          origin,
		WebSignPub:      strictB64.EncodeToString(web.SignPub),
		WebNoisePub:     strictB64.EncodeToString(web.NoisePub),
		Scope:           login.TempWebScope,
		IssuedAtMs:      issuedAtMs,
		ExpiresAtMs:     issuedAtMs + ttlMs,
		IdleTimeoutMs:   idleMs,
		ApproverPhoneID: approverPhoneID,
		ApproverSignPub: strictB64.EncodeToString(pub),
		BrowserLabel:    "Safari on macOS",
		IPRegion:        "Seoul, KR",
	}
	tr, err := login.TempWebGrantV1Transcript(g)
	if err != nil {
		t.Fatalf("TempWebGrantV1Transcript: %v", err)
	}
	g.Sig = strictB64.EncodeToString(ed25519.Sign(approverPriv, tr))
	return g
}

func TestIdentityLineTempWebV2CanonicalFormat(t *testing.T) {
	meshID := "mmmmmmmmmmmmmmmmmmmmmmmmmm"
	selfID := "ssssssssssssssssssssssssss"
	phoneID := "pppppppppppppppppppppppppp"
	noisePub := strictB64.EncodeToString(fill(0x55))

	got, err := tempWebIdentityLine(meshID, selfID, "ses_abc123", noisePub, "https://app.trygoat.ai", 1797007200000, 1800000, phoneID, "goat2")
	if err != nil {
		t.Fatalf("tempWebIdentityLine: %v", err)
	}
	want := `{"v":2,"mesh":"` + meshID + `","self":"` + selfID + `","tempWeb":{"sessionId":"ses_abc123","noisePub":"` + noisePub +
		`","origin":"https://app.trygoat.ai","expiresAtMs":1797007200000,"idleTimeoutMs":1800000,"approverPhoneId":"` + phoneID + `"},"stream":"goat2"}`
	if string(got) != want {
		t.Fatalf("v:2 identity line mismatch\n got: %s\nwant: %s", got, want)
	}
	if strings.Contains(string(got), `"client"`) || strings.Contains(string(got), `"accountVerified"`) {
		t.Fatalf("v:2 line must not contain client/accountVerified keys: %s", got)
	}

	// Reject invalid inputs.
	if _, err := tempWebIdentityLine(meshID, selfID, "bad space", noisePub, "https://app.trygoat.ai", 1000, 1000, phoneID, "goat2"); err == nil {
		t.Fatal("accepted sessionId with space")
	}
	if _, err := tempWebIdentityLine(meshID, selfID, "ses_1", noisePub, "https://evil.example", 1000, 1000, phoneID, "goat2"); err == nil {
		t.Fatal("accepted disallowed origin")
	}
	if _, err := tempWebIdentityLine(meshID, selfID, "ses_1", noisePub, "https://app.trygoat.ai", 1000, 1000, "BAD_PHONE_ID", "goat2"); err == nil {
		t.Fatal("accepted non-base32 approverPhoneId")
	}
}

func TestTempWebAdmissionV2IdentityLineReconnectAndRevoke(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a := founder(t, ctx, rs, "a", clk)
	lf := loginFake(t)
	lf.SetNow(clk.now)
	bindTo(t, a, lf, lf.Key())

	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)

	trustedPhone := phone(t)
	otherPhone := phone(t)
	trustedPhoneID := clientID(1)
	otherPhoneID := clientID(2)
	setClients := func(gen int, entries ...string) {
		t.Helper()
		if _, err := h.c.Write([]byte(listOp(gen, entries...) + "\n")); err != nil {
			t.Fatal(err)
		}
		if m, ok := h.next(t); !ok || m["t"] != "clients" {
			t.Fatalf("service.clients(%d): %v (%v)", gen, m, ok)
		}
	}
	setClients(1,
		entryWithSignPub(trustedPhoneID, noiseText(trustedPhone), ident.B64.EncodeToString(trustedPhone.SignPub)),
		entryWithSignPub(otherPhoneID, noiseText(otherPhone), ident.B64.EncodeToString(otherPhone.SignPub)),
	)

	web := phone(t)
	meshID := a.ls(t).MeshID
	issuedAt := uint64(clk.ms.Load())
	ttl := uint64((2 * time.Hour) / time.Millisecond)
	idle := uint64((30 * time.Minute) / time.Millisecond)

	grant := makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a.d.NodeID(),
		"ses_live_001", "grt_live_001", "non_live_001", "https://app.trygoat.ai", web, issuedAt, ttl, idle)

	payload := goatService()
	payload.TempWebGrant = grant
	if _, err := session.EncodePayload(payload); err != nil {
		t.Fatalf("EncodePayload(TempWebGrant): %v", err)
	}

	sec, err := dialAs(ctx, rs, web, a, payload)
	if err != nil {
		t.Fatalf("temp web dial failed: %v", err)
	}
	if err := echo(ctx, sec, "read-only-ping"); err != nil {
		t.Fatalf("echo over temp web stream: %v", err)
	}

	// Verify exact v:2 HMAC identity line delivered to host.
	wantLine := `{"v":2,"mesh":"` + meshID + `","self":"` + a.d.NodeID() + `","tempWeb":{"sessionId":"ses_live_001","noisePub":"` +
		noiseText(web) + `","origin":"https://app.trygoat.ai","expiresAtMs":` +
		strings.TrimSpace(string(mustJSON(grant.ExpiresAtMs))) + `,"idleTimeoutMs":` +
		strings.TrimSpace(string(mustJSON(grant.IdleTimeoutMs))) + `,"approverPhoneId":"` + trustedPhoneID + `"},"stream":"goat2"}`
	if j := <-prog.identities; string(j) != wantLine {
		t.Fatalf("v:2 identity line\n got: %s\nwant: %s", j, wantLine)
	}

	// temp_web.list reports the active session.
	var listRes TempWebListResult
	if err := Call(a.st, Request{Op: "temp_web.list"}, &listRes); err != nil {
		t.Fatalf("temp_web.list: %v", err)
	}
	if len(listRes.Sessions) != 1 || listRes.Sessions[0].SessionID != "ses_live_001" || listRes.Sessions[0].ApproverPhoneID != trustedPhoneID {
		t.Fatalf("unexpected temp_web.list: %+v", listRes)
	}

	// Updating service.clients keeping trustedPhone (dropping otherPhone) MUST keep temp web session alive.
	setClients(2, entryWithSignPub(trustedPhoneID, noiseText(trustedPhone), ident.B64.EncodeToString(trustedPhone.SignPub)))
	if err := echo(ctx, sec, "still-alive"); err != nil {
		t.Fatalf("temp web session dropped when unrelated phone removed: %v", err)
	}

	// Advance clock past initial 120s window (5 min later, still within 30m idle and 2h TTL):
	// same-session reconnect MUST succeed!
	var closeWaits []chan struct{}
	a.d.mu.Lock()
	for _, l := range a.d.sessions {
		if l.client && l.tempWeb != nil {
			closeWaits = append(closeWaits, l.closed)
		}
	}
	a.d.mu.Unlock()
	sec.Close(wire.CodeNormal)
	for _, ch := range closeWaits {
		select {
		case <-ch:
		case <-ctx.Done():
			t.Fatalf("timed out waiting for closed temp web session cleanup")
		}
	}
	clk.ms.Add(5 * 60 * 1000)
	sec2, err := dialAs(ctx, rs, web, a, payload)
	if err != nil {
		t.Fatalf("same-session reconnect after 5m failed: %v", err)
	}
	if err := echo(ctx, sec2, "reconnected"); err != nil {
		t.Fatalf("echo after reconnect: %v", err)
	}
	<-prog.identities

	// temp_web.revoke by sessionId synchronously drops the live tunnel 4401 and blocks reconnect!
	var revRes TempWebRevokeResult
	if err := Call(a.st, Request{Op: "temp_web.revoke", SessionID: "ses_live_001"}, &revRes); err != nil {
		t.Fatalf("temp_web.revoke: %v", err)
	}
	if !revRes.OK || revRes.Closed != 1 {
		t.Fatalf("temp_web.revoke = %+v, want ok=true closed=1", revRes)
	}
	if code := closedWith(ctx, sec2); code != wire.CodeNotAdmitted {
		t.Fatalf("after temp_web.revoke, tunnel closed with %d, want 4401", code)
	}
	if _, err := dialAs(ctx, rs, web, a, payload); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("reconnect after revoke: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}
	if err := Call(a.st, Request{Op: "temp_web.list"}, &listRes); err != nil || len(listRes.Sessions) != 0 {
		t.Fatalf("temp_web.list after revoke = %+v, err=%v", listRes, err)
	}

	// Revoke all=true drops multiple active sessions synchronously (4401).
	now2 := uint64(clk.ms.Load())
	webA, webB := phone(t), phone(t)
	pA := goatService()
	pA.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a.d.NodeID(),
		"ses_all_1", "grt_all_1", "non_all_1", "https://app.trygoat.ai", webA, now2, ttl, idle)
	pB := goatService()
	pB.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a.d.NodeID(),
		"ses_all_2", "grt_all_2", "non_all_2", "https://app.trygoat.ai", webB, now2, ttl, idle)
	secA, err := dialAs(ctx, rs, webA, a, pA)
	if err != nil {
		t.Fatalf("dial all_1: %v", err)
	}
	<-prog.identities
	secB, err := dialAs(ctx, rs, webB, a, pB)
	if err != nil {
		t.Fatalf("dial all_2: %v", err)
	}
	<-prog.identities
	if err := Call(a.st, Request{Op: "temp_web.revoke", All: true}, &revRes); err != nil || !revRes.OK || revRes.Closed != 2 {
		t.Fatalf("temp_web.revoke all=true = %+v, err=%v", revRes, err)
	}
	if code := closedWith(ctx, secA); code != wire.CodeNotAdmitted {
		t.Fatalf("secA closed with %d, want 4401", code)
	}
	if code := closedWith(ctx, secB); code != wire.CodeNotAdmitted {
		t.Fatalf("secB closed with %d, want 4401", code)
	}

	// Removing approverPhone from service.clients drops its active temp web session (4401).
	webC := phone(t)
	pC := goatService()
	pC.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a.d.NodeID(),
		"ses_drop_phone", "grt_drop_phone", "non_drop_phone", "https://app.trygoat.ai", webC, now2, ttl, idle)
	secC, err := dialAs(ctx, rs, webC, a, pC)
	if err != nil {
		t.Fatalf("dial drop_phone: %v", err)
	}
	<-prog.identities
	setClients(3, entryWithSignPub(otherPhoneID, noiseText(otherPhone), ident.B64.EncodeToString(otherPhone.SignPub)))
	if code := closedWith(ctx, secC); code != wire.CodeNotAdmitted {
		t.Fatalf("after removing approverPhone, secC closed with %d, want 4401", code)
	}
}

func TestTempWebSecurityNegativeCases(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a := founder(t, ctx, rs, "host-a", clk)
	b := founder(t, ctx, rs, "host-b", clk)
	lf := loginFake(t)
	lf.SetNow(clk.now)
	bindTo(t, a, lf, lf.Key())
	bindTo(t, b, lf, lf.Key())

	keyA := newKey(t)
	progA := newProgram(t, "goat2", keyA)
	progA.serve()
	hA := register(t, a, "goat2", progA.port(), keyA)
	keyB := newKey(t)
	progB := newProgram(t, "goat2", keyB)
	progB.serve()
	hB := register(t, b, "goat2", progB.port(), keyB)

	trustedPhone := phone(t)
	trustedPhoneID := clientID(1)
	setServiceClientsWithSignPub(t, hA, 1, trustedPhoneID, trustedPhone, true)
	setServiceClientsWithSignPub(t, hB, 1, trustedPhoneID, trustedPhone, true)

	web := phone(t)
	meshA := a.ls(t).MeshID
	nowMs := uint64(clk.ms.Load())
	ttl := uint64((2 * time.Hour) / time.Millisecond)
	idle := uint64((30 * time.Minute) / time.Millisecond)

	validGrant := func(sid, gid, nonce string) *login.TempWebGrantV1 {
		return makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
			sid, gid, nonce, "https://app.trygoat.ai", web, nowMs, ttl, idle)
	}

	// 1. Mixed Assertion + TempWebGrant MUST be refused 4401 (C4 T6).
	mixed := goatService()
	mixed.Assertion = lf.Issue(testSub, "owner@trygoat.ai", web.SignPub, web.NoisePub, clk.now())
	mixed.TempWebGrant = validGrant("ses_mix", "grt_mix", "non_mix")
	if _, err := dialAs(ctx, rs, web, a, mixed); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("mixed Assertion+TempWebGrant: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 2. Cross-host targetNodeId replay (grant signed for host A replayed on host B) -> refused 4401!
	crossHost := goatService()
	crossHost.TempWebGrant = validGrant("ses_cross", "grt_cross", "non_cross")
	if _, err := dialAs(ctx, rs, web, b, crossHost); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("cross-host targetNodeId replay: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 3. Substituted approverSignPub (rogue Ed25519 key signs grant claiming trustedPhoneID) -> refused 4401!
	_, roguePriv, _ := ed25519.GenerateKey(rand.Reader)
	subSigner := goatService()
	subSigner.TempWebGrant = makeSignedTempWebGrant(t, roguePriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_rogue", "grt_rogue", "non_rogue", "https://app.trygoat.ai", web, nowMs, ttl, idle)
	if _, err := dialAs(ctx, rs, web, a, subSigner); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("substituted signer: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 4. Spoofed origin -> refused 4401!
	spoofOrigin := goatService()
	spoofOrigin.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_spoof", "grt_spoof", "non_spoof", "https://app.trygoat.ai.evil.com", web, nowMs, ttl, idle)
	if _, err := dialAs(ctx, rs, web, a, spoofOrigin); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("spoofed origin: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 5. Out-of-range TTL (5h > 4h max) and out-of-range idle (60m > 30m max) -> refused 4401!
	longTTL := goatService()
	longTTL.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_ttl", "grt_ttl", "non_ttl", "https://app.trygoat.ai", web, nowMs, uint64((5*time.Hour)/time.Millisecond), idle)
	if _, err := dialAs(ctx, rs, web, a, longTTL); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("oversized TTL: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}
	longIdle := goatService()
	longIdle.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_idle", "grt_idle", "non_idle", "https://app.trygoat.ai", web, nowMs, ttl, uint64((60*time.Minute)/time.Millisecond))
	if _, err := dialAs(ctx, rs, web, a, longIdle); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("oversized idle timeout: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 6. Stale initial use (> 120s after issuedAtMs) -> refused 4401!
	staleInit := goatService()
	staleInit.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_stale", "grt_stale", "non_stale", "https://app.trygoat.ai", web, nowMs-180_000, ttl, idle)
	if _, err := dialAs(ctx, rs, web, a, staleInit); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("stale initial grant: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 7. First admission consumes nonce + grantId; reusing nonce or grantId on another sessionId/key fails 4401!
	okPayload := goatService()
	okPayload.TempWebGrant = validGrant("ses_ok_1", "grt_ok_1", "non_ok_1")
	sec, err := dialAs(ctx, rs, web, a, okPayload)
	if err != nil {
		t.Fatalf("valid temp web dial: %v", err)
	}
	<-progA.identities

	reuseNonce := goatService()
	reuseNonce.TempWebGrant = validGrant("ses_ok_2", "grt_ok_2", "non_ok_1")
	if _, err := dialAs(ctx, rs, web, a, reuseNonce); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("reused nonce on new session: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}
	otherWeb := phone(t)
	reuseOtherKey := goatService()
	reuseOtherKey.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_ok_1", "grt_ok_1", "non_ok_1", "https://app.trygoat.ai", otherWeb, nowMs, ttl, idle)
	if _, err := dialAs(ctx, rs, otherWeb, a, reuseOtherKey); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("reconnect with different webNoisePub: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 8. Idle timeout drops the live tunnel 4401 and blocks reconnect!
	clk.ms.Add(31 * 60 * 1000) // > 30m idle
	a.d.expireTempWebSessions()
	if code := closedWith(ctx, sec); code != wire.CodeNotAdmitted {
		t.Fatalf("after idle timeout, tunnel closed with %d, want 4401", code)
	}
	if _, err := dialAs(ctx, rs, web, a, okPayload); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("reconnect after idle timeout: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 9. Phone revoked in roomKeys (account-room-state.json) cannot mint new temp web sessions (4401).
	nowAfter := uint64(clk.ms.Load())
	if _, err := a.d.AccountRoomKeyForPhone(ctx, noiseText(trustedPhone), time.UnixMilli(int64(nowAfter-5000)).UTC().Format(time.RFC3339)); err != nil {
		t.Fatalf("mint room key: %v", err)
	}
	if _, err := a.d.RotateAccountRoomKey(ctx, map[string]int64{noiseText(trustedPhone): int64(nowAfter)}); err != nil {
		t.Fatalf("rotate room key: %v", err)
	}
	revPhoneGrant := goatService()
	revPhoneGrant.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshA, a.d.NodeID(),
		"ses_rev_phone", "grt_rev_phone", "non_rev_phone", "https://app.trygoat.ai", web, nowAfter, ttl, idle)
	if _, err := dialAs(ctx, rs, web, a, revPhoneGrant); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("revoked phone temp web grant: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}
}

func TestTempWebRestartPersistenceRefusesReplayAndRevoked(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a := founder(t, ctx, rs, "restart-a", clk)
	lf := loginFake(t)
	lf.SetNow(clk.now)
	bindTo(t, a, lf, lf.Key())

	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)
	trustedPhone := phone(t)
	trustedPhoneID := clientID(1)
	setServiceClientsWithSignPub(t, h, 1, trustedPhoneID, trustedPhone, true)

	web := phone(t)
	meshID := a.ls(t).MeshID
	nowMs := uint64(clk.ms.Load())
	ttl := uint64((2 * time.Hour) / time.Millisecond)
	idle := uint64((30 * time.Minute) / time.Millisecond)

	// Admit session 1 (persists consumed nonce1 & grant1).
	g1 := makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a.d.NodeID(),
		"ses_persist_1", "grt_persist_1", "non_persist_1", "https://app.trygoat.ai", web, nowMs, ttl, idle)
	p1 := goatService()
	p1.TempWebGrant = g1
	sec1, err := dialAs(ctx, rs, web, a, p1)
	if err != nil {
		t.Fatalf("dial session 1: %v", err)
	}
	<-prog.identities

	// Revoke session 2 proactively (persists durable tombstone).
	var revRes TempWebRevokeResult
	if err := Call(a.st, Request{Op: "temp_web.revoke", SessionID: "ses_persist_2", GrantID: "grt_persist_2"}, &revRes); err != nil {
		t.Fatalf("revoke session 2: %v", err)
	}

	// Verify 0600 file permissions on temp-web-revocations.json.
	info, err := os.Stat(a.st.Path(tempWebRevocationsFile))
	if err != nil {
		t.Fatalf("stat %s: %v", tempWebRevocationsFile, err)
	}
	if runtime.GOOS != "windows" && info.Mode().Perm() != 0o600 {
		t.Fatalf("%s perm = %o, want 0600", tempWebRevocationsFile, info.Mode().Perm())
	}

	// Restart daemon from the same state directory!
	sec1.Close(wire.CodeNormal)
	h.c.Close()
	a.d.Stop()
	stopErr := <-a.done
	a.done <- stopErr // preserve result for startWith's t.Cleanup(<-n.done)
	// The daemon has stopped, but relaytest may still be draining its old uplink.
	// Wait for that socket before startWith's Online check, so it cannot accept the
	// stale old uplink as proof that the restarted daemon is reachable.
	if err := rs.WaitUplinkSocketsDone(ctx, a.d.NodeID()); err != nil {
		t.Fatalf("old uplink did not drain after restart: %v", err)
	}

	a2 := startWith(t, ctx, rs, a.st, func(o *Options) { o.Now = clk.now })
	h2 := register(t, a2, "goat2", prog.port(), key)
	setServiceClientsWithSignPub(t, h2, 1, trustedPhoneID, trustedPhone, true)

	// 1. Same-session reconnect of session 1 MUST fail 4401 after Pen restart (ephemeral active table wiped + consumed persisted).
	if _, err := dialAs(ctx, rs, web, a2, p1); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("replay session 1 after restart: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 2. Replaying consumed nonce1 with a brand new sessionId MUST fail 4401 after restart.
	p1NonceReplay := goatService()
	p1NonceReplay.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a2.d.NodeID(),
		"ses_persist_new", "grt_persist_new", "non_persist_1", "https://app.trygoat.ai", web, nowMs, ttl, idle)
	if _, err := dialAs(ctx, rs, web, a2, p1NonceReplay); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("consumed nonce replay after restart: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}

	// 3. Presenting revoked session 2 MUST fail 4401 after restart.
	p2 := goatService()
	p2.TempWebGrant = makeSignedTempWebGrant(t, trustedPhone.SignPriv, trustedPhoneID, testSub, meshID, a2.d.NodeID(),
		"ses_persist_2", "grt_persist_2", "non_persist_2", "https://app.trygoat.ai", web, nowMs, ttl, idle)
	if _, err := dialAs(ctx, rs, web, a2, p2); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("revoked session 2 after restart: err=%v (code=%d), want 4401", err, relay.CodeOf(err))
	}
}

func TestTempWebRevokedOnLogoutUnbindReplaceMeshAndDelete(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	lf := loginFake(t)
	lf.Interval = 1

	newActiveTempWeb := func(t *testing.T, n *node, prog *program, h *holder, gen int, trustedPhone *ident.Identity, phoneID, sid string) *session.Secure {
		t.Helper()
		setServiceClientsWithSignPub(t, h, gen, phoneID, trustedPhone, true)
		web := phone(t)
		nowMs := uint64(time.Now().UnixMilli())
		ttl := uint64((2 * time.Hour) / time.Millisecond)
		idle := uint64((30 * time.Minute) / time.Millisecond)
		acctID := boundAccountIDFromView(n.d.view())
		g := makeSignedTempWebGrant(t, trustedPhone.SignPriv, phoneID, acctID, n.ls(t).MeshID, n.d.NodeID(),
			sid, "grt_"+sid, "non_"+sid, "https://app.trygoat.ai", web, nowMs, ttl, idle)
		p := goatService()
		p.TempWebGrant = g
		sec, err := dialAs(ctx, rs, web, n, p)
		if err != nil {
			t.Fatalf("dial %s: %v", sid, err)
		}
		<-prog.identities
		return sec
	}

	// 1. AccountLogout revokes active temp web sessions (4401).
	t.Run("logout", func(t *testing.T) {
		a := founder(t, ctx, rs, "logout-a", nil)
		bindTo(t, a, lf, lf.Key())
		key := newKey(t)
		prog := newProgram(t, "goat2", key)
		prog.serve()
		h := register(t, a, "goat2", prog.port(), key)
		sec := newActiveTempWeb(t, a, prog, h, 1, phone(t), clientID(1), "ses_logout")
		if _, err := a.d.AccountLogoutContext(ctx); err != nil {
			t.Fatalf("logout: %v", err)
		}
		if code := closedWith(ctx, sec); code != wire.CodeNotAdmitted {
			t.Fatalf("after logout, code=%d, want 4401", code)
		}
		if len(a.d.ListTempWebSessions().Sessions) != 0 {
			t.Fatal("expected 0 active temp web sessions after logout")
		}
	})

	// 2. Account unbind revokes active temp web sessions (4401).
	t.Run("unbind", func(t *testing.T) {
		a := founder(t, ctx, rs, "unbind-a", nil)
		bindTo(t, a, lf, lf.Key())
		key := newKey(t)
		prog := newProgram(t, "goat2", key)
		prog.serve()
		h := register(t, a, "goat2", prog.port(), key)
		sec := newActiveTempWeb(t, a, prog, h, 1, phone(t), clientID(1), "ses_unbind")
		var r map[string]any
		if err := Call(a.st, Request{Op: "account-unbind"}, &r); err != nil {
			t.Fatalf("unbind: %v", err)
		}
		if code := closedWith(ctx, sec); code != wire.CodeNotAdmitted {
			t.Fatalf("after unbind, code=%d, want 4401", code)
		}
	})

	// 3. replaceMesh revokes active temp web sessions (4401).
	t.Run("replaceMesh", func(t *testing.T) {
		a := founder(t, ctx, rs, "rep-a", nil)
		bindTo(t, a, lf, lf.Key())
		key := newKey(t)
		prog := newProgram(t, "goat2", key)
		prog.serve()
		h := register(t, a, "goat2", prog.port(), key)
		sec := newActiveTempWeb(t, a, prog, h, 1, phone(t), clientID(1), "ses_replace")
		memStore, err := mesh.Found(nil, a.id, "rep-a-new", time.Now().UnixMilli())
		if err != nil {
			t.Fatal(err)
		}
		freshStore, err := mesh.CheckJoined(a.st, a.id, memStore.MeshID, memStore.Records())
		if err != nil {
			t.Fatal(err)
		}
		a.d.admitMu.Lock()
		err = a.d.replaceMesh(freshStore, nil, "rep-a-new")
		a.d.admitMu.Unlock()
		if err != nil {
			t.Fatalf("replaceMesh: %v", err)
		}
		if code := closedWith(ctx, sec); code != wire.CodeNotAdmitted {
			t.Fatalf("after replaceMesh, code=%d, want 4401", code)
		}
	})

	// 4. account.delete revokes active temp web sessions (4401).
	t.Run("delete", func(t *testing.T) {
		a := founder(t, ctx, rs, "del-a", nil)
		bindTo(t, a, lf, lf.Key())
		lf.RegisterNode(testSub, a.ls(t).MeshID, a.id, "del-a")
		key := newKey(t)
		prog := newProgram(t, "goat2", key)
		prog.serve()
		h := register(t, a, "goat2", prog.port(), key)
		sec := newActiveTempWeb(t, a, prog, h, 1, phone(t), clientID(1), "ses_delete")
		res, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{
			AccountID:     testSub,
			LoginURL:      lf.URL,
			Confirm:       true,
			ConfirmPhrase: DeleteAccountConfirmPhrase,
		})
		if err != nil || !res.Completed {
			t.Fatalf("DeleteAccountCascade = %+v, err=%v", res, err)
		}
		if code := closedWith(ctx, sec); code != wire.CodeNotAdmitted {
			t.Fatalf("after account.delete, code=%d, want 4401", code)
		}
	})
}

func mustJSON(v any) []byte {
	b, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return b
}
