package daemon

import (
	"bufio"
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/mobile"
)

type testPhoneAdmissionListener struct {
	queued   chan string
	admitted chan string
	denied   chan string
	errs     chan string
}

func newTestPhoneAdmissionListener() *testPhoneAdmissionListener {
	return &testPhoneAdmissionListener{
		queued:   make(chan string, 4),
		admitted: make(chan string, 4),
		denied:   make(chan string, 4),
		errs:     make(chan string, 4),
	}
}

func (l *testPhoneAdmissionListener) OnQueued(s string)   { l.queued <- s }
func (l *testPhoneAdmissionListener) OnAdmitted(s string) { l.admitted <- s }
func (l *testPhoneAdmissionListener) OnDenied(s string)   { l.denied <- s }
func (l *testPhoneAdmissionListener) OnError(s string)    { l.errs <- s }

func issuePhoneAssertionJSON(t *testing.T, f *logintest.Server, phone *mobile.Identity, acct login.Account) string {
	t.Helper()
	signPub, err := ident.DecodeKey(phone.SignPub())
	if err != nil {
		t.Fatal(err)
	}
	noisePub, err := ident.DecodeKey(phone.NoisePub())
	if err != nil {
		t.Fatal(err)
	}
	a, err := login.IssueWithAccount(
		f.Signer(),
		f.URL,
		acct.Sub,
		acct.Email,
		acct.AccountID,
		acct.Provider,
		signPub,
		noisePub,
		time.Now(),
	)
	if err != nil {
		t.Fatal(err)
	}
	b, err := json.Marshal(a)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func TestDaemonPhoneAccountAdmissionAlwaysQueuesAndStagesCommit(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_phone_admit_01",
		Sub:       "google-sub-phone-01",
		Email:     "owner@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "desktop-a", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop A login failed: %v", err)
	}
	// Explicitly unlock mesh: Slice 2 governing rule requires 1-click Desktop SAS approval EVEN on unlocked meshes.
	unlockMesh(t, a)

	// Open live phone.account.watch on Desktop A's local control socket.
	watchConn, err := net.Dial("unix", a.d.st.Path("control.sock"))
	if err != nil {
		t.Fatalf("dial control.sock: %v", err)
	}
	defer watchConn.Close()
	if _, err := watchConn.Write([]byte(`{"op":"phone.account.watch"}` + "\n")); err != nil {
		t.Fatalf("write phone.account.watch: %v", err)
	}
	watchReader := bufio.NewReader(watchConn)
	firstLine, err := watchReader.ReadString('\n')
	if err != nil || !strings.Contains(firstLine, `"phone-account-pending"`) {
		t.Fatalf("unexpected initial phone.account.watch line: %q err=%v", firstLine, err)
	}

	// Phone requests admission via real mobile.RequestPhoneAccountAdmission.
	phone, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	assertionJSON := issuePhoneAssertionJSON(t, f, phone, acct)
	targetNode, err := mobile.NewNode(a.d.NodeID(), ident.B64.EncodeToString(a.id.NoisePub), rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	lis := newTestPhoneAdmissionListener()
	adm, err := mobile.RequestPhoneAccountAdmission(phone, targetNode, assertionJSON, "Jun's iPhone", "ios", "2.0.0", 15000, lis)
	if err != nil {
		t.Fatalf("RequestPhoneAccountAdmission: %v", err)
	}
	defer adm.Cancel()

	// Phone receives queued with matching 6-digit SAS.
	var queuedPhone struct {
		RequestID   string `json:"requestId"`
		SAS         string `json:"sas"`
		Fingerprint string `json:"fingerprint"`
	}
	select {
	case raw := <-lis.queued:
		if err := json.Unmarshal([]byte(raw), &queuedPhone); err != nil {
			t.Fatalf("unmarshal queued: %v", err)
		}
	case errCode := <-lis.errs:
		t.Fatalf("unexpected admission error: %s", errCode)
	case denyReason := <-lis.denied:
		t.Fatalf("unexpected admission deny: %s", denyReason)
	case <-time.After(8 * time.Second):
		t.Fatalf("timed out waiting for phone OnQueued")
	}
	if !validPhoneRequestID(queuedPhone.RequestID) {
		t.Fatalf("expected pa_<32hex> requestId, got %q", queuedPhone.RequestID)
	}

	// Desktop's phone.account.watch receives sanitized view with identical SAS and zero raw secrets.
	queuedLine, err := watchReader.ReadString('\n')
	if err != nil {
		t.Fatalf("read watch update: %v", err)
	}
	for _, forbidden := range []string{`"assertion"`, `"card"`, `"sig"`, `"eyJ`, `"signPub"`} {
		if strings.Contains(queuedLine, forbidden) {
			t.Fatalf("phone.account.watch leaked forbidden substring %s in %s", forbidden, queuedLine)
		}
	}
	var watchMsg struct {
		T        string                    `json:"t"`
		Requests []PhoneAccountPendingView `json:"requests"`
	}
	if err := json.Unmarshal([]byte(queuedLine), &watchMsg); err != nil || len(watchMsg.Requests) != 1 {
		t.Fatalf("unexpected watchMsg: %+v err=%v", watchMsg, err)
	}
	if watchMsg.Requests[0].RequestID != queuedPhone.RequestID || watchMsg.Requests[0].SASCode != queuedPhone.SAS {
		t.Fatalf("SAS/requestId mismatch: desktop=%+v phone=%+v", watchMsg.Requests[0], queuedPhone)
	}

	// P0 #2 isolation proof: machine approve & deny MUST reject phone request IDs!
	if _, err := a.d.approve(ctx, queuedPhone.RequestID); err == nil {
		t.Fatalf("machine approve accepted a phone requestId!")
	}
	if _, err := a.d.deny(queuedPhone.RequestID); err == nil {
		t.Fatalf("machine deny accepted a phone requestId!")
	}

	// Step 1: claim stages noisePub into phone_staged_block.json (durable across independent Pen restart!).
	claimRes, err := a.d.claimPhoneAccountAdmit(queuedPhone.RequestID)
	if err != nil {
		t.Fatalf("claimPhoneAccountAdmit: %v", err)
	}
	if !a.d.isStagedPhoneBlocked(phone.NoisePub()) {
		t.Fatalf("expected phone NoisePub to be staged-blocked after claim")
	}
	// Reloading a fresh phoneAdmitBook from the same store MUST reconstruct the staged fence!
	reloadedBook, err := newPhoneAdmitBook(a.d.st)
	if err != nil {
		t.Fatalf("reload phoneAdmitBook: %v", err)
	}
	if !reloadedBook.isStagedBlocked(phone.NoisePub()) {
		t.Fatalf("staged phone fence did not survive independent Pen restart")
	}

	// Step 3: commit atomically clears fence and emits admitted to phone.
	commitRes, err := a.d.commitPhoneAccountAdmit(queuedPhone.RequestID, claimRes.ExpectedAcctGen, "phone_dev_01", a.d.NodeID(), "Desktop A")
	if err != nil || !commitRes.Committed {
		t.Fatalf("commitPhoneAccountAdmit failed: res=%+v err=%v", commitRes, err)
	}
	if a.d.isStagedPhoneBlocked(phone.NoisePub()) {
		t.Fatalf("expected staged block to be cleared after commit")
	}

	select {
	case raw := <-lis.admitted:
		if !strings.Contains(raw, `"deviceId":"phone_dev_01"`) {
			t.Fatalf("unexpected admitted payload: %s", raw)
		}
	case <-time.After(5 * time.Second):
		t.Fatalf("timed out waiting for phone OnAdmitted")
	}

	// Verify phone was NEVER added as a mesh member (still 1 member).
	if len(a.d.view().Members) != 1 {
		t.Fatalf("phone admission corrupted mesh members: count=%d", len(a.d.view().Members))
	}
}

func TestDaemonPhoneAccountCommitAbortsOnLogoutRaceAndDenyBlocks24h(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_phone_race_01",
		Sub:       "google-sub-phone-race-01",
		Email:     "owner@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "desktop-race", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("login failed: %v", err)
	}

	phone1, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	targetNode, err := mobile.NewNode(a.d.NodeID(), ident.B64.EncodeToString(a.id.NoisePub), rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	lis1 := newTestPhoneAdmissionListener()
	adm1, err := mobile.RequestPhoneAccountAdmission(phone1, targetNode, issuePhoneAssertionJSON(t, f, phone1, acct), "Phone 1", "ios", "2.0.0", 15000, lis1)
	if err != nil {
		t.Fatal(err)
	}
	defer adm1.Cancel()

	var q1 struct {
		RequestID string `json:"requestId"`
	}
	select {
	case raw := <-lis1.queued:
		_ = json.Unmarshal([]byte(raw), &q1)
	case <-time.After(8 * time.Second):
		t.Fatalf("timed out waiting for phone1 queued")
	}

	// Deny phone1 -> receives admission_denied and 24h cooldown blocks immediate retry.
	if _, err := a.d.denyPhoneAccountAdmit(q1.RequestID); err != nil {
		t.Fatalf("denyPhoneAccountAdmit: %v", err)
	}
	select {
	case reason := <-lis1.denied:
		if reason != mobile.ErrCodeAdmissionDenied {
			t.Fatalf("expected admission_denied, got %q", reason)
		}
	case <-time.After(5 * time.Second):
		t.Fatalf("timed out waiting for phone1 denied")
	}
	if !a.d.pending.isDenied(phone1.SignPub(), a.d.now()) {
		t.Fatalf("expected denied phone signing key to be blocked for 24h")
	}

	// Phone 2: claim, then simulate concurrent logout BEFORE commit -> commit MUST abort and keep fence!
	phone2, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	lis2 := newTestPhoneAdmissionListener()
	adm2, err := mobile.RequestPhoneAccountAdmission(phone2, targetNode, issuePhoneAssertionJSON(t, f, phone2, acct), "Phone 2", "android", "2.0.0", 15000, lis2)
	if err != nil {
		t.Fatal(err)
	}
	defer adm2.Cancel()

	var q2 struct {
		RequestID string `json:"requestId"`
	}
	select {
	case raw := <-lis2.queued:
		_ = json.Unmarshal([]byte(raw), &q2)
	case <-time.After(8 * time.Second):
		t.Fatalf("timed out waiting for phone2 queued")
	}

	claim2, err := a.d.claimPhoneAccountAdmit(q2.RequestID)
	if err != nil {
		t.Fatalf("claim2: %v", err)
	}
	// Logout races before commit!
	if _, err := a.d.AccountLogoutContext(ctx); err != nil {
		t.Fatalf("AccountLogoutContext: %v", err)
	}
	commit2, err := a.d.commitPhoneAccountAdmit(q2.RequestID, claim2.ExpectedAcctGen, "phone_dev_02", a.d.NodeID(), "Desktop Race")
	if err != nil {
		t.Fatalf("commit2 error: %v", err)
	}
	if commit2.Committed || !commit2.Aborted {
		t.Fatalf("expected commit2 to abort after logout race, got %+v", commit2)
	}
	// Staged fence remains active until host explicitly rolls back and calls abort!
	if !a.d.isStagedPhoneBlocked(phone2.NoisePub()) {
		t.Fatalf("expected phone2 to remain staged-blocked until rollback abort")
	}
	if err := a.d.abortPhoneAccountAdmit(q2.RequestID, phone2.NoisePub(), "signed_out"); err != nil {
		t.Fatalf("abort2: %v", err)
	}
	if a.d.isStagedPhoneBlocked(phone2.NoisePub()) {
		t.Fatalf("expected phone2 fence cleared after explicit rollback abort")
	}
}

func TestAccountRoomKeyMergePartitionRevocationsAndTieBreak(t *testing.T) {
	kA := make([]byte, 32)
	kB := make([]byte, 32)
	_, _ = rand.Read(kA)
	_, _ = rand.Read(kB)
	kA[0] = 0xAA
	kB[0] = 0xBB

	// 1. Equal epoch & equal revocations -> deterministic tie-break by lowest CreatedBy.
	sA := &AccountRoomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 1, CreatedBy: "node_b", RevokedPhones: map[string]int64{}, RevokedMembers: map[string]bool{}, Key: kA}
	sB := &AccountRoomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 1, CreatedBy: "node_a", RevokedPhones: map[string]int64{}, RevokedMembers: map[string]bool{}, Key: kB}
	merged, changed, _, err := mergeRoomKeyState(sA, sB, "node_b", 1000)
	if err != nil || !changed || !bytes.Equal(merged.Key, kB) {
		t.Fatalf("tie-break failed: changed=%v err=%v", changed, err)
	}

	// 2. Partitioned concurrent phone revocations (same epoch, disjoint revokedPhones):
	// MUST reject BOTH kA and kB and mint fresh epoch+1 key carrying union!
	pA := &AccountRoomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 2, CreatedBy: "node_a", RevokedPhones: map[string]int64{"phone_1": 100}, RevokedMembers: map[string]bool{}, Key: kA}
	pB := &AccountRoomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 2, CreatedBy: "node_b", RevokedPhones: map[string]int64{"phone_2": 200}, RevokedMembers: map[string]bool{}, Key: kB}
	mergedP, changedP, pushP, err := mergeRoomKeyState(pA, pB, "node_a", 2000)
	if err != nil || !changedP || !pushP {
		t.Fatalf("expected fresh epoch+1 merge on divergent phone revocations: changed=%v push=%v err=%v", changedP, pushP, err)
	}
	if mergedP.Epoch != 3 || bytes.Equal(mergedP.Key, kA) || bytes.Equal(mergedP.Key, kB) {
		t.Fatalf("expected brand-new key at epoch 3, got epoch=%d", mergedP.Epoch)
	}
	if _, ok1 := mergedP.RevokedPhones["phone_1"]; !ok1 {
		t.Fatalf("missing phone_1 in merged revocations")
	}
	if _, ok2 := mergedP.RevokedPhones["phone_2"]; !ok2 {
		t.Fatalf("missing phone_2 in merged revocations")
	}

	// 3. Partitioned member revocation (divergent RevokedMembers): MUST force fresh epoch+1 key!
	mA := &AccountRoomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 3, CreatedBy: "node_a", RevokedPhones: map[string]int64{}, RevokedMembers: map[string]bool{"member_c": true}, Key: kA}
	mB := &AccountRoomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 3, CreatedBy: "node_b", RevokedPhones: map[string]int64{}, RevokedMembers: map[string]bool{"member_d": true}, Key: kB}
	mergedM, changedM, pushM, err := mergeRoomKeyState(mA, mB, "node_a", 3000)
	if err != nil || !changedM || !pushM || mergedM.Epoch != 4 || bytes.Equal(mergedM.Key, kA) || bytes.Equal(mergedM.Key, kB) {
		t.Fatalf("expected fresh epoch 4 key on divergent member revocations: epoch=%d changed=%v push=%v err=%v", mergedM.Epoch, changedM, pushM, err)
	}
	if !mergedM.RevokedMembers["member_c"] || !mergedM.RevokedMembers["member_d"] {
		t.Fatalf("missing member revocations in merged set: %+v", mergedM.RevokedMembers)
	}
}

func TestAccountRoomKeyTwoDesktopReplicationAndMeshWidePhoneRevocation(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_roomkey_mesh_01",
		Sub:       "google-sub-roomkey-01",
		Email:     "owner@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "desktop-a", nil)
	b := founder(t, ctx, rs, "desktop-b", nil)

	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop A login: %v", err)
	}
	unlockMesh(t, a)
	if _, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("desktop B login: %v", err)
	}
	waitUntil(t, 8*time.Second, "desktop B joins desktop A mesh", func() bool {
		return len(a.d.view().Members) == 2 && len(b.d.view().Members) == 2 && a.d.view().MeshID == b.d.view().MeshID
	})

	phone1Pub := "phone1_noise_pub_key_for_test_0000000000001"
	phone2Pub := "phone2_noise_pub_key_for_test_0000000000002"

	// Desktop A initializes & provisions epoch 1 to phone 1, replicating to Desktop B.
	provA1, err := a.d.AccountRoomKeyForPhone(ctx, phone1Pub)
	if err != nil {
		t.Fatalf("A AccountRoomKeyForPhone(phone1): %v", err)
	}
	provB1, err := b.d.AccountRoomKeyForPhone(ctx, phone2Pub)
	if err != nil {
		t.Fatalf("B AccountRoomKeyForPhone(phone2): %v", err)
	}
	if provA1.Epoch != 1 || provB1.Epoch != 1 || provA1.RoomKey != provB1.RoomKey {
		t.Fatalf("desktop A and B diverged on room key: A=%+v B=%+v", provA1, provB1)
	}

	// Desktop A revokes phone1 -> rotates to epoch 2 and replicates mesh-wide to Desktop B.
	rotA, err := a.d.RotateAccountRoomKey(ctx, []string{phone1Pub})
	if err != nil {
		t.Fatalf("A RotateAccountRoomKey: %v", err)
	}
	if rotA.Epoch != 2 || rotA.RoomKey == provA1.RoomKey {
		t.Fatalf("expected rotated epoch 2 key, got %+v", rotA)
	}

	// Desktop B MUST immediately refuse phone1 with ErrPhoneRevoked!
	if _, err := b.d.AccountRoomKeyForPhone(ctx, phone1Pub); !errors.Is(err, ErrPhoneRevoked) {
		t.Fatalf("expected Desktop B to refuse mesh-wide revoked phone1 with ErrPhoneRevoked, got %v", err)
	}
	// Authorized phone2 receives epoch 2 key and desktop-authenticated member roster from Desktop B!
	provB2, err := b.d.AccountRoomKeyForPhone(ctx, phone2Pub)
	if err != nil || provB2.Epoch != 2 || provB2.RoomKey != rotA.RoomKey || len(provB2.Members) != 2 {
		t.Fatalf("expected phone2 to receive epoch 2 key + 2 verified members from Desktop B, got prov=%+v err=%v", provB2, err)
	}

	// Hard partition test: stop Desktop B and expire Desktop A's peerSyncAt -> fails closed with ErrRevocationSyncRequired!
	b.d.Stop()
	a.d.roomKeys.mu.Lock()
	a.d.roomKeys.peerSyncAt[b.d.nodeID] = a.d.now().Add(-10 * time.Minute)
	a.d.roomKeys.mu.Unlock()
	if _, err := a.d.AccountRoomKeyForPhone(ctx, phone2Pub); !errors.Is(err, ErrRevocationSyncRequired) {
		t.Fatalf("expected partitioned multi-member Desktop A to fail closed with ErrRevocationSyncRequired, got %v", err)
	}
}

func TestAccountRoomKeyThreeMemberPartialSyncFailsClosedAndSingleAtomicFile(t *testing.T) {
	now := time.Unix(1_770_000_000, 0)
	v := &mesh.View{
		Members: map[string]mesh.Member{
			"nodeA": {NodeID: "nodeA"},
			"nodeB": {NodeID: "nodeB"},
			"nodeC": {NodeID: "nodeC"},
		},
	}
	b := &accountRoomKeyBook{
		peerSyncAt: map[string]time.Time{
			"nodeB": now, // nodeB just synced, but nodeC is partitioned!
		},
	}
	if b.allPeersFreshLocked(v, "nodeA", now) {
		t.Fatal("expected partial 2-of-3 peer sync to fail closed (nodeC is missing)")
	}
	b.peerSyncAt["nodeC"] = now.Add(-roomKeyFreshnessWindow - time.Second)
	if b.allPeersFreshLocked(v, "nodeA", now) {
		t.Fatal("expected stale nodeC in 3-member mesh to fail closed")
	}
	b.peerSyncAt["nodeC"] = now
	if !b.allPeersFreshLocked(v, "nodeA", now) {
		t.Fatal("expected fresh sync with all other members (nodeB and nodeC) to pass")
	}

	// Verify single atomic file round-trip persists key + epoch + revocations together.
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatalf("OpenDir: %v", err)
	}
	book, err := loadAccountRoomKeyBook(st)
	if err != nil {
		t.Fatalf("load empty book: %v", err)
	}
	key := make([]byte, accountRoomKeyLen)
	for i := range key {
		key[i] = byte(i + 1)
	}
	book.cur = &AccountRoomKeyState{
		AccountID:      "acct_1",
		MeshID:         "mesh_1",
		Epoch:          7,
		UpdatedAt:      now.UnixMilli(),
		CreatedBy:      "nodeA",
		RevokedPhones:  map[string]int64{"phone_rev": 123},
		RevokedMembers: map[string]bool{"mem_rev": true},
		Key:            key,
	}
	if err := book.saveLocked(); err != nil {
		t.Fatalf("saveLocked: %v", err)
	}
	reloaded, err := loadAccountRoomKeyBook(st)
	if err != nil || reloaded.cur == nil {
		t.Fatalf("reload book: cur=%v err=%v", reloaded, err)
	}
	if reloaded.cur.Epoch != 7 || !reloaded.cur.RevokedMembers["mem_rev"] || reloaded.cur.RevokedPhones["phone_rev"] != 123 {
		t.Fatalf("reloaded state mismatch: %+v", reloaded.cur)
	}
}
