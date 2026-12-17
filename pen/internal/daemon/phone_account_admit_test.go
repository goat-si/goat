package daemon

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"net"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func issuePhoneAssertionJSON(t *testing.T, f *logintest.Server, acct login.Account, phoneID *ident.Identity) string {
	t.Helper()
	a, err := login.IssueWithAccount(f.Signer(), f.URL, acct.Sub, acct.Email, acct.AccountID, acct.Provider, phoneID.SignPub, phoneID.NoisePub, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	raw, err := json.Marshal(a)
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

func TestPhoneAccountAdmitSecurityAndLifecycle(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_phone_admit_01",
		Sub:       "google-sub-phone-01",
		Email:     "mobile@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	// Desktop Machine A signs into account (locked by default; even if unlocked, T6 requires Desktop approval + listed client).
	a := founder(t, ctx, rs, "desktop-a", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop A login: %v", err)
	}
	unlockMesh(t, a)

	// Register goat2 service on Desktop A with zero clients initially.
	svcKey := newKey(t)
	prog := newProgram(t, "goat2", svcKey)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), svcKey)
	if m := h.op(t, listOp(1)); m["t"] != "clients" {
		t.Fatalf("initial service.clients failed: %v", m)
	}

	// Open phone.account.watch on Desktop A.
	watchConn, err := net.Dial("unix", SocketPath(a.st))
	if err != nil {
		t.Fatalf("dial phone.account.watch: %v", err)
	}
	defer watchConn.Close()
	if _, err := watchConn.Write([]byte(`{"op":"phone.account.watch"}` + "\n")); err != nil {
		t.Fatal(err)
	}
	watchReader := bufio.NewReader(watchConn)
	_ = watchConn.SetReadDeadline(time.Now().Add(5 * time.Second))
	initLine, err := watchReader.ReadString('\n')
	if err != nil {
		t.Fatalf("read initial phone.account.watch: %v", err)
	}
	if !strings.Contains(initLine, `"t":"phone-account-admits"`) || !strings.Contains(initLine, `"requests":[]`) {
		t.Fatalf("unexpected initial watch line: %s", initLine)
	}

	phoneID, err := phoneoracle.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	desktopNode := phoneoracle.Node{ID: a.d.NodeID(), NoisePub: a.d.id.NoisePub, Relays: []string{rs.URL}}

	// 1. Negative T6 check: Before Desktop approval, dialing goat2 service as listed client MUST fail with 4401!
	if _, err := phoneDial(phoneID, desktopNode, "goat2", 3000*time.Millisecond); err == nil {
		t.Fatal("unapproved phone was allowed to dial goat2 service before Desktop approval")
	}

	// 2. Negative T6 check: Stolen assertion (bound to another NoisePub) MUST fail closed!
	otherPhone, err := phoneoracle.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	stolenAssertion := issuePhoneAssertionJSON(t, f, acct, otherPhone)
	if _, err := phoneAdmit(phoneID, desktopNode, stolenAssertion, "Attacker iPhone", "ios", 3000*time.Millisecond); err == nil {
		t.Fatal("stolen assertion with mismatched NoisePub succeeded")
	}

	// 3. Valid phone OAuth admission request queues 6-digit SAS card, NEVER commits accountVerified!
	validAssertion := issuePhoneAssertionJSON(t, f, acct, phoneID)
	admitRes, err := phoneAdmit(phoneID, desktopNode, validAssertion, "Jun's iPhone", "ios", 5000*time.Millisecond)
	if err != nil {
		t.Fatalf("RequestAccountPhoneAdmit failed: %v", err)
	}
	if admitRes.RequestID == "" || len(admitRes.Code) != 6 || admitRes.NodeID != a.d.NodeID() {
		t.Fatalf("unexpected admitRes: %+v", admitRes)
	}

	// Watch stream receives sanitized view (ZERO assertion/sig/signPub/card bytes).
	_ = watchConn.SetReadDeadline(time.Now().Add(5 * time.Second))
	queuedLine, err := watchReader.ReadString('\n')
	if err != nil {
		t.Fatalf("read queued phone.account.watch: %v", err)
	}
	for _, forbidden := range []string{`"assertion"`, `"sig"`, `"signPub"`, `"card"`, `"eyJ"`} {
		if strings.Contains(queuedLine, forbidden) {
			t.Fatalf("phone.account.watch leaked forbidden field %s: %s", forbidden, queuedLine)
		}
	}
	if !strings.Contains(queuedLine, admitRes.RequestID) || !strings.Contains(queuedLine, admitRes.Code) {
		t.Fatalf("watch line missing requestID/code: %s", queuedLine)
	}

	// Still NOT admitted before Desktop approves (T6: never committed as accountVerified even on unlocked mesh!).
	if _, err := phoneDial(phoneID, desktopNode, "goat2", 2000*time.Millisecond); err == nil {
		t.Fatal("queued phone bypassed Desktop approval and dialed goat2 service")
	}

	// 4. Desktop approves via phone.account.answer -> returns NoisePub -> host lists phone in service.clients.
	var ans PhoneAccountAdmitAnswer
	if err := Call(a.st, Request{Op: "phone.account.answer", ID: admitRes.RequestID, Accept: true}, &ans); err != nil {
		t.Fatalf("phone.account.answer approve: %v", err)
	}
	if ans.State != "approved" || ans.NoisePub != ident.B64.EncodeToString(phoneID.NoisePub) || ans.DeviceName != "Jun's iPhone" || ans.Platform != "ios" {
		t.Fatalf("unexpected approve answer: %+v", ans)
	}
	if m := h.op(t, listOp(2, entry(clientID(0), ans.NoisePub))); m["t"] != "clients" {
		t.Fatalf("add approved phone to service.clients failed: %v", m)
	}

	// Now phone dials as an ordinary listed client and connects cleanly!
	st, err := phoneDial(phoneID, desktopNode, "goat2", 5000*time.Millisecond)
	if err != nil {
		t.Fatalf("approved listed phone Dial failed: %v", err)
	}
	if _, err := st.Write([]byte("hello-from-oauth-phone\n")); err != nil {
		t.Fatalf("listed phone send: %v", err)
	}
	_ = st.SetReadDeadline(time.Now().Add(5 * time.Second))
	buf := make([]byte, 256)
	n, err := st.Read(buf)
	got := buf[:n]
	if err != nil || !strings.Contains(string(got), "hello-from-oauth-phone") {
		t.Fatalf("listed phone recv = %q err=%v", string(got), err)
	}

	// 5. Instant 1-tap Revoke (T6): removing phone from service.clients immediately closes live session and blocks re-dial!
	if m := h.op(t, listOp(3)); m["t"] != "clients" {
		t.Fatalf("revoke phone from service.clients failed: %v", m)
	}
	if _, err := phoneDial(phoneID, desktopNode, "goat2", 2000*time.Millisecond); err == nil {
		t.Fatal("revoked phone was still able to dial goat2 service")
	}
	st.Close()

	// 6. Deny cooldown (T1): denying a phone blocks its key for 24 hours.
	phone2, err := phoneoracle.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	a2 := issuePhoneAssertionJSON(t, f, acct, phone2)
	admit2, err := phoneAdmit(phone2, desktopNode, a2, "Unknown iPhone", "ios", 5000*time.Millisecond)
	if err != nil {
		t.Fatalf("phone2 admit request: %v", err)
	}
	var denyAns PhoneAccountAdmitAnswer
	if err := Call(a.st, Request{Op: "phone.account.answer", ID: admit2.RequestID, Accept: false}, &denyAns); err != nil {
		t.Fatalf("phone.account.answer deny: %v", err)
	}
	if denyAns.State != "denied" {
		t.Fatalf("deny answer = %+v, want denied", denyAns)
	}
	if _, err := phoneAdmit(phone2, desktopNode, a2, "Unknown iPhone", "ios", 2000*time.Millisecond); err == nil {
		t.Fatal("denied phone was allowed to re-request admission within 24h cooldown")
	}

	// 7. E2EE Account Room Key (T4/T5): minted when signed in, stable across calls, rotated on a phone
	// revocation (refused to that pairing, served again after a later re-pairing), zeroed and deleted on logout.
	pairedAt := time.Now().Add(-time.Hour).UTC().Format(time.RFC3339Nano)
	keyReq := Request{Op: "account.room.key", CallerNoisePub: ident.B64.EncodeToString(phoneID.NoisePub), CallerPairedAt: pairedAt}
	var rk1, rk2 AccountRoomKeyResult
	if err := Call(a.st, keyReq, &rk1); err != nil {
		t.Fatalf("account.room.key 1: %v", err)
	}
	if err := Call(a.st, keyReq, &rk2); err != nil {
		t.Fatalf("account.room.key 2: %v", err)
	}
	if rk1.AccountID != acct.AccountID || rk1.Epoch != 1 || rk1.RoomKey == "" || rk1.RoomKey != rk2.RoomKey {
		t.Fatalf("unexpected roomKey results: epoch1=%d epoch2=%d same=%v", rk1.Epoch, rk2.Epoch, rk1.RoomKey == rk2.RoomKey)
	}
	if dec, err := ident.B64.DecodeString(rk1.RoomKey); err != nil || len(dec) != 32 {
		t.Fatalf("roomKey decoded len=%d err=%v, want 32", len(dec), err)
	}
	if err := Call(a.st, Request{Op: "account.room.key"}, &rk2); err == nil {
		t.Fatal("account.room.key without the caller phone key succeeded")
	}
	var rot AccountRoomRotateResult
	// The host replays the removal with the time it happened (30 minutes ago), which still covers the
	// pairing made an hour ago but never a re-pairing made after the removal.
	removedAt := time.Now().Add(-30 * time.Minute).UnixMilli()
	if err := Call(a.st, Request{Op: "account.room.rotate", RevokePhones: map[string]int64{ident.B64.EncodeToString(phoneID.NoisePub): removedAt}}, &rot); err != nil || !rot.Rotated || rot.Epoch != 2 {
		t.Fatalf("account.room.rotate = %+v err=%v, want rotated epoch 2", rot, err)
	}
	if err := Call(a.st, keyReq, &rk2); err == nil || !strings.Contains(err.Error(), ErrPhoneRevoked.Error()) {
		t.Fatalf("revoked pairing got the room key: err=%v", err)
	}
	repaired := Request{Op: "account.room.key", CallerNoisePub: ident.B64.EncodeToString(phoneID.NoisePub), CallerPairedAt: time.Now().Add(-10 * time.Minute).UTC().Format(time.RFC3339Nano)}
	var rk3 AccountRoomKeyResult
	if err := Call(a.st, repaired, &rk3); err != nil || rk3.Epoch != 2 || rk3.RoomKey == rk1.RoomKey {
		t.Fatalf("re-paired phone: epoch=%d sameAsOld=%v err=%v, want the epoch 2 key", rk3.Epoch, rk3.RoomKey == rk1.RoomKey, err)
	}

	// Logout clears the room key file and refuses subsequent account.room.key calls; rotate has nothing to do.
	if _, err := a.d.AccountLogoutContext(ctx); err != nil {
		t.Fatalf("desktop A logout: %v", err)
	}
	var rkAfter AccountRoomKeyResult
	if err := Call(a.st, repaired, &rkAfter); err == nil {
		t.Fatalf("account.room.key succeeded after logout: epoch=%d", rkAfter.Epoch)
	}
	if _, err := os.Stat(a.st.Path(accountRoomStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("%s survived logout: %v", accountRoomStateFile, err)
	}
	if err := Call(a.st, Request{Op: "account.room.rotate", RevokePhones: map[string]int64{ident.B64.EncodeToString(phoneID.NoisePub): removedAt}}, &rot); err != nil || rot.Rotated {
		t.Fatalf("signed-out account.room.rotate = %+v err=%v, want rotated=false", rot, err)
	}
}

func TestMobileSignedDeviceLoginAndReplaceMeshRoomKeyFencing(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_mobile_signed_01",
		Sub:       "google-sub-mobile-signed-01",
		Email:     "signed@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "desktop-signed", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop login: %v", err)
	}

	// 1. Mobile completes canonical Ed25519-signed device start + poll against logintest.Server (P1 #1).
	phoneID, err := phoneoracle.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	started, err := phoneoracle.StartDeviceLogin(ctx, phoneID, f.URL, "google", "Jun's iPhone")
	if err != nil {
		t.Fatalf("StartDeviceLogin: %v", err)
	}
	if started.DeviceCode == "" || started.UserCode == "" {
		t.Fatalf("unexpected started: %+v", started)
	}
	var polled *phoneoracle.SignIn
	waitUntil(t, 5*time.Second, "signed mobile poll returns verified token", func() bool {
		res, err := phoneoracle.PollDeviceLogin(ctx, phoneID, f.URL, started.DeviceCode, relays.List())
		if err != nil {
			t.Fatalf("PollDeviceLogin: %v", err)
		}
		polled = res
		return res != nil
	})
	members := polled.Members
	if polled.AccountID != acct.AccountID || polled.AssertionJSON == "" || len(members) != 1 || len(members[0].Relays) == 0 {
		t.Fatalf("unexpected polled token: %+v members=%+v", polled, members)
	}

	// 2. Mint roomKey, queue phone admit, then simulate replaceMesh -> MUST zero RoomKey & clear pending admits (P1 #4 & #5).
	var rkBefore AccountRoomKeyResult
	if err := Call(a.st, Request{Op: "account.room.key", CallerNoisePub: ident.B64.EncodeToString(phoneID.NoisePub), CallerPairedAt: time.Now().UTC().Format(time.RFC3339Nano)}, &rkBefore); err != nil {
		t.Fatalf("account.room.key before replaceMesh: %v", err)
	}
	desktopNode := phoneoracle.Node{ID: a.d.NodeID(), NoisePub: a.d.id.NoisePub, Relays: []string{rs.URL}}
	admitRes, err := phoneAdmit(phoneID, desktopNode, polled.AssertionJSON, "Jun's iPhone", "ios", 5000*time.Millisecond)
	if err != nil {
		t.Fatalf("RequestAccountPhoneAdmit with signed poll assertion: %v", err)
	}

	// Replace mesh on Desktop A -> MUST zero in-memory RoomKey AND drop queued phone admit!
	stNew := shortDir(t)
	newMesh, err := mesh.Found(stNew, a.d.id, "desktop-signed-new", 1)
	if err != nil {
		t.Fatal(err)
	}
	if err := a.d.replaceMesh(newMesh, nil, "desktop-signed-new"); err != nil {
		t.Fatalf("replaceMesh: %v", err)
	}
	a.d.roomKeys.mu.Lock()
	roomKeyAfterReplace := a.d.roomKeys.cur
	a.d.roomKeys.mu.Unlock()
	if roomKeyAfterReplace != nil {
		t.Fatalf("replaceMesh left the room key in memory (epoch %d)", roomKeyAfterReplace.Epoch)
	}
	if _, err := os.Stat(a.st.Path(accountRoomStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("replaceMesh left %s on disk: %v", accountRoomStateFile, err)
	}
	var ans PhoneAccountAdmitAnswer
	if err := Call(a.st, Request{Op: "phone.account.answer", ID: admitRes.RequestID, Accept: true}, &ans); err != nil {
		t.Fatalf("answer after replaceMesh returned err: %v", err)
	}
	if ans.State != "absent" {
		t.Fatalf("stale phone admit survived replaceMesh: %+v", ans)
	}
}

// phoneDial dials service on node as the reference phone (pen/internal/phoneoracle) within timeout and returns the
// session's stream as a conn.
func phoneDial(phone *ident.Identity, node phoneoracle.Node, service string, timeout time.Duration) (net.Conn, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	sec, _, err := phoneoracle.Dial(ctx, phone, node, service)
	if err != nil {
		return nil, err
	}
	return phoneoracle.StreamConn(context.Background(), sec), nil
}

// phoneAdmit asks node to admit phone for an account with the reference phone (pen/internal/phoneoracle).
func phoneAdmit(phone *ident.Identity, node phoneoracle.Node, assertion, deviceName, platform string, timeout time.Duration) (*phoneoracle.AdmitReply, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	return phoneoracle.RequestAccountPhoneAdmit(ctx, phone, node, assertion, deviceName, platform)
}
