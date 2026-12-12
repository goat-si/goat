package daemon

import (
	"bytes"
	"context"
	"crypto/rand"
	"errors"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func testRoomKey(t *testing.T, tag byte) []byte {
	t.Helper()
	k := make([]byte, accountRoomKeyBytes)
	if _, err := rand.Read(k); err != nil {
		t.Fatal(err)
	}
	k[0] = tag
	return k
}

func testPhonePub(t *testing.T) string {
	t.Helper()
	return ident.B64.EncodeToString(testRoomKey(t, 0x50))
}

func testRoomState(epoch uint64, by string, phones map[string]int64, members map[string]bool, key []byte) *roomKeyState {
	if phones == nil {
		phones = map[string]int64{}
	}
	if members == nil {
		members = map[string]bool{}
	}
	return &roomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: epoch, CreatedBy: by, RevokedPhones: phones, RevokedMembers: members, Key: key}
}

func TestAccountRoomKeyMergeNeverKeepsAPreRevocationKey(t *testing.T) {
	kA, kB := testRoomKey(t, 0xAA), testRoomKey(t, 0xBB)

	// Equal revocations and epoch: the lower CreatedBy wins on both sides.
	got, changed, err := mergeRoomKeyState(testRoomState(1, "node_b", nil, nil, kA), testRoomState(1, "node_a", nil, nil, kB), "node_b", 1000)
	if err != nil || !changed || !bytes.Equal(got.Key, kB) {
		t.Fatalf("tie-break on CreatedBy: changed=%v err=%v", changed, err)
	}
	got, changed, err = mergeRoomKeyState(testRoomState(1, "node_a", nil, nil, kB), testRoomState(1, "node_b", nil, nil, kA), "node_a", 1000)
	if err != nil || changed || !bytes.Equal(got.Key, kB) {
		t.Fatalf("tie-break must keep the lower CreatedBy locally: changed=%v err=%v", changed, err)
	}
	// Same epoch and CreatedBy with different keys (a node that lost its state and minted again): the lower key wins.
	lo, hi := kA, kB
	if bytes.Compare(lo, hi) > 0 {
		lo, hi = hi, lo
	}
	got, _, _ = mergeRoomKeyState(testRoomState(3, "node_a", nil, nil, hi), testRoomState(3, "node_a", nil, nil, lo), "node_b", 1000)
	if !bytes.Equal(got.Key, lo) {
		t.Fatal("equal epoch and CreatedBy did not converge on the lower key")
	}

	// Partitioned revocations on both sides: neither key survives, a fresh one carries the union at max+1.
	got, changed, err = mergeRoomKeyState(
		testRoomState(2, "node_a", map[string]int64{"p1": 100}, nil, kA),
		testRoomState(2, "node_b", map[string]int64{"p2": 200}, map[string]bool{"m1": true}, kB),
		"node_a", 2000)
	if err != nil || !changed || got.Epoch != 3 || bytes.Equal(got.Key, kA) || bytes.Equal(got.Key, kB) {
		t.Fatalf("divergent revocations: epoch=%d changed=%v err=%v", got.Epoch, changed, err)
	}
	if got.RevokedPhones["p1"] != 100 || got.RevokedPhones["p2"] != 200 || !got.RevokedMembers["m1"] || got.CreatedBy != "node_a" {
		t.Fatalf("merged revocations = %+v %+v", got.RevokedPhones, got.RevokedMembers)
	}

	// The side holding every revocation but at a lower epoch never hands its key over a higher stale epoch,
	// and the higher stale epoch never wins either: a fresh key at max+1.
	got, changed, _ = mergeRoomKeyState(testRoomState(9, "node_a", nil, nil, kA), testRoomState(4, "node_b", map[string]int64{"p1": 5}, nil, kB), "node_a", 3000)
	if !changed || got.Epoch != 10 || bytes.Equal(got.Key, kA) || bytes.Equal(got.Key, kB) || got.RevokedPhones["p1"] != 5 {
		t.Fatalf("lower-epoch superset: epoch=%d changed=%v", got.Epoch, changed)
	}
	// A superset at a higher-or-equal epoch is adopted intact.
	got, changed, _ = mergeRoomKeyState(testRoomState(4, "node_a", nil, nil, kA), testRoomState(5, "node_b", map[string]int64{"p1": 5}, nil, kB), "node_a", 3000)
	if !changed || got.Epoch != 5 || !bytes.Equal(got.Key, kB) {
		t.Fatalf("higher-epoch superset not adopted: epoch=%d", got.Epoch)
	}

	// A later revocation of the same phone (re-paired, then removed again) is newer knowledge: max time wins.
	got, changed, _ = mergeRoomKeyState(testRoomState(6, "node_a", map[string]int64{"p1": 100}, nil, kA), testRoomState(6, "node_b", map[string]int64{"p1": 900}, nil, kB), "node_a", 4000)
	if !changed || !bytes.Equal(got.Key, kB) || got.RevokedPhones["p1"] != 900 {
		t.Fatalf("re-revocation: key from B=%v time=%d", bytes.Equal(got.Key, kB), got.RevokedPhones["p1"])
	}

	// A record for another account or mesh, or without a key, never changes local state.
	other := testRoomState(50, "node_z", nil, nil, kB)
	other.MeshID = "m2"
	if w, err := other.toWire(roomKeyReplyType).toState(); err != nil || w.MeshID != "m2" {
		t.Fatalf("wire round trip: %v", err)
	}
	if got, changed, _ := mergeRoomKeyState(testRoomState(1, "node_a", nil, nil, kA), &roomKeyState{AccountID: "acct1", MeshID: "m1", Epoch: 7}, "node_a", 1); changed || !bytes.Equal(got.Key, kA) {
		t.Fatal("keyless remote changed local state")
	}
}

func TestAccountRoomKeyWireRejectsOversizedOrMalformedRecords(t *testing.T) {
	base := testRoomState(1, "node_a", nil, nil, testRoomKey(t, 1)).toWire(roomKeySyncType)
	bad := []func(w *roomKeyWire){
		func(w *roomKeyWire) { w.Key = ident.B64.EncodeToString(make([]byte, 16)) },
		func(w *roomKeyWire) { w.Epoch = 0 },
		func(w *roomKeyWire) { w.MeshID = "" },
		func(w *roomKeyWire) { w.CreatedBy = strings.Repeat("n", maxRoomKeyIDLen+1) },
		func(w *roomKeyWire) { w.RevokedPhones = map[string]int64{"not-a-key": 1} },
		func(w *roomKeyWire) { w.RevokedMembers = map[string]bool{"m": false} },
		func(w *roomKeyWire) {
			w.RevokedPhones = map[string]int64{}
			for range maxRoomKeyRevokedPhones + 1 {
				w.RevokedPhones[testPhonePub(t)] = 1
			}
		},
	}
	for i, mutate := range bad {
		w := base
		mutate(&w)
		if st, err := w.toState(); err == nil {
			t.Fatalf("case %d: malformed record accepted (epoch %d)", i, st.Epoch)
		}
	}
}

func TestAccountRoomKeyPerPeerFreshnessAndDurableState(t *testing.T) {
	v := &mesh.View{Members: map[string]mesh.Member{
		"sA": {NodeID: "nodeA", SignPub: "sA"}, "sB": {NodeID: "nodeB", SignPub: "sB"}, "sC": {NodeID: "nodeC", SignPub: "sC"},
	}}
	const gen = 3
	b := &roomKeyBook{peerSync: map[string]roomKeyPeerSync{}}
	early := b.beginExchange() // an exchange that started before the request below
	since := b.exchangeBoundary()
	b.markSynced("nodeB", b.beginExchange(), gen)
	if b.allPeersSyncedAfterLocked(v, "nodeA", since, gen) {
		t.Fatal("2 of 3 members synced must fail closed (nodeC missing)")
	}
	// #5578: it finishes after the request began, but it started before: not this request's exchange.
	b.markSynced("nodeC", early, gen)
	if b.allPeersSyncedAfterLocked(v, "nodeA", since, gen) {
		t.Fatal("an exchange that started before this request must fail closed")
	}
	// One from an older account generation does not count either, and never replaces a newer one.
	b.markSynced("nodeC", b.beginExchange(), gen-1)
	if b.allPeersSyncedAfterLocked(v, "nodeA", since, gen) {
		t.Fatal("an exchange from another account generation must fail closed")
	}
	first, second := b.beginExchange(), b.beginExchange()
	b.markSynced("nodeC", second, gen)
	b.markSynced("nodeC", early, gen) // an older exchange finishing last keeps the newer one
	b.markSynced("nodeC", first, gen-1)
	if got := b.peerSync["nodeC"]; got.seq != second || got.gen != gen {
		t.Fatalf("newest exchange not kept: %+v", got)
	}
	if !b.allPeersSyncedAfterLocked(v, "nodeA", since, gen) {
		t.Fatal("every other member synced during the request must pass")
	}
	// A member revoked in the replicated state (its mesh view revocation not arrived yet) is neither
	// waited for nor treated as a peer.
	delete(b.peerSync, "nodeC")
	b.cur = testRoomState(2, "nodeA", nil, map[string]bool{"sC": true}, testRoomKey(t, 1))
	if !b.allPeersSyncedAfterLocked(v, "nodeA", since, gen) || !b.memberRevokedLocked(v, v.Members["sC"]) || b.memberRevokedLocked(v, v.Members["sB"]) {
		t.Fatal("replicated member revocation not honoured")
	}
	v.Revoked = map[string]mesh.Member{"sB": v.Members["sB"]}
	if !b.memberRevokedLocked(v, v.Members["sB"]) {
		t.Fatal("mesh view member revocation not honoured")
	}

	// Revocation applies to pairings made at or before it, never to a later re-pairing.
	b.cur = testRoomState(2, "nodeA", map[string]int64{"phone": 1000}, nil, testRoomKey(t, 2))
	if !b.phoneRevokedLocked("phone", 1000) || !b.phoneRevokedLocked("phone", 0) || b.phoneRevokedLocked("phone", 1001) || b.phoneRevokedLocked("other", 0) {
		t.Fatal("phoneRevokedLocked boundaries wrong")
	}

	// One atomic 0600 record round-trips key, epoch and both revocation sets.
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	logf := func(string, ...any) {}
	book := loadRoomKeyBook(st, "nodeA", logf)
	key := testRoomKey(t, 3)
	pub := testPhonePub(t)
	book.cur = testRoomState(7, "nodeA", map[string]int64{pub: 123}, map[string]bool{"mem_rev": true}, key)
	if err := book.saveLocked(); err != nil {
		t.Fatal(err)
	}
	if fi, err := os.Stat(st.Path(accountRoomStateFile)); err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("%s mode: %v %v", accountRoomStateFile, fi, err)
	}
	re := loadRoomKeyBook(st, "nodeA", logf)
	if re.cur == nil || re.cur.Epoch != 7 || !re.cur.RevokedMembers["mem_rev"] || re.cur.RevokedPhones[pub] != 123 || !bytes.Equal(re.cur.Key, key) {
		t.Fatalf("reloaded state mismatch: %+v", re.cur)
	}
	if err := re.clear(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(st.Path(accountRoomStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("clear left %s: %v", accountRoomStateFile, err)
	}

	// A #4929 single-node key migrates as epoch 1 so phones that already hold it keep working.
	legacyKey := ident.B64.EncodeToString(testRoomKey(t, 4))
	if err := st.WriteJSON(legacyAccountRoomKeyFile, map[string]string{"accountId": "acct1", "meshId": "m1", "key": legacyKey}, 0o600); err != nil {
		t.Fatal(err)
	}
	mig := loadRoomKeyBook(st, "nodeA", logf)
	if mig.cur == nil || mig.cur.Epoch != 1 || ident.B64.EncodeToString(mig.cur.Key) != legacyKey || mig.cur.CreatedBy != "nodeA" {
		t.Fatalf("legacy key not migrated: %+v", mig.cur)
	}
	if _, err := os.Stat(st.Path(legacyAccountRoomKeyFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("legacy file left after migration: %v", err)
	}

	// An unreadable state file never stops the daemon from starting, stays in place and leaves the
	// book broken (no key minted, merged or served) until a sign-out clears it.
	if err := os.WriteFile(st.Path(accountRoomStateFile), []byte("{not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	broken := loadRoomKeyBook(st, "nodeA", logf)
	if broken.cur != nil || !broken.broken {
		t.Fatal("corrupt state did not leave the book broken")
	}
	if _, err := os.Stat(st.Path(accountRoomStateFile)); err != nil {
		t.Fatalf("corrupt state removed: %v", err)
	}
	if err := broken.clear(); err != nil || broken.broken {
		t.Fatalf("clear did not recover the broken book: %v", err)
	}

	// The own state file keeps tombstones past the peer bounds across a restart; a peer record past
	// them is refused (so peers fail closed rather than drop revocations).
	many := map[string]int64{}
	for range maxRoomKeyRevokedPhones + 1 {
		many[testPhonePub(t)] = 1
	}
	book.cur = testRoomState(9, "nodeA", many, nil, testRoomKey(t, 5))
	if err := book.saveLocked(); err != nil {
		t.Fatal(err)
	}
	big := loadRoomKeyBook(st, "nodeA", logf)
	if big.broken || big.cur == nil || len(big.cur.RevokedPhones) != maxRoomKeyRevokedPhones+1 {
		t.Fatalf("over-bound own state lost on restart: broken=%v", big.broken)
	}
	if _, err := big.cur.toWire(roomKeySyncType).toState(); err == nil {
		t.Fatal("over-bound peer record accepted")
	}
}

// A sync or rotation that read its scope before a sign-out must not bring the key back afterwards.
func TestAccountRoomKeyCommitIsFencedBySignOut(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{AccountID: "acct_roomkey_fence_01", Sub: "google-sub-fence-01", Email: "fence@trygoat.ai", Provider: login.ProviderGoogle}
	f.AutoApprove = &acct
	a := founder(t, ctx, rs, "desktop-fence", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("login: %v", err)
	}
	sc, err := a.d.roomKeyScope()
	if err != nil {
		t.Fatalf("scope: %v", err)
	}
	if _, err := a.d.AccountLogoutContext(ctx); err != nil {
		t.Fatalf("logout: %v", err)
	}
	remote := testRoomState(5, "node_peer", nil, nil, testRoomKey(t, 9))
	remote.AccountID, remote.MeshID = sc.accountID, sc.meshID
	if err := a.d.mergeRemoteRoomKey(sc, remote.toWire(roomKeyReplyType), mesh.Member{NodeID: "node_peer", SignPub: "sPeer"}); err == nil {
		t.Fatal("merge after sign-out succeeded")
	}
	if _, err := a.d.rotateRoomKeyIn(sc, map[string]int64{testPhonePub(t): time.Now().UnixMilli()}); err == nil {
		t.Fatal("rotation after sign-out succeeded")
	}
	a.d.roomKeys.mu.Lock()
	cur := a.d.roomKeys.cur
	a.d.roomKeys.mu.Unlock()
	if cur != nil {
		t.Fatalf("sign-out fence let epoch %d back in", cur.Epoch)
	}
	if _, err := os.Stat(a.st.Path(accountRoomStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("%s written after sign-out: %v", accountRoomStateFile, err)
	}
}

func TestAccountRoomKeyTwoDesktopReplicationAndMeshWidePhoneRevocation(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{AccountID: "acct_roomkey_mesh_01", Sub: "google-sub-roomkey-01", Email: "owner@trygoat.ai", Provider: login.ProviderGoogle}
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
	waitUntil(t, 10*time.Second, "desktop B joins desktop A's mesh", func() bool {
		return len(a.d.view().Members) == 2 && len(b.d.view().Members) == 2 && a.d.view().MeshID == b.d.view().MeshID
	})

	phone1, phone2 := testPhonePub(t), testPhonePub(t)
	paired := time.Now().Add(-time.Hour).UTC().Format(time.RFC3339Nano)

	// A mints epoch 1 and replicates it; B serves the same key.
	provA1, err := a.d.AccountRoomKeyForPhone(ctx, phone1, paired)
	if err != nil {
		t.Fatalf("A AccountRoomKeyForPhone(phone1): %v", err)
	}
	provB1, err := b.d.AccountRoomKeyForPhone(ctx, phone2, paired)
	if err != nil {
		t.Fatalf("B AccountRoomKeyForPhone(phone2): %v", err)
	}
	if provA1.Epoch != 1 || provB1.Epoch != 1 || provA1.RoomKey != provB1.RoomKey {
		t.Fatalf("desktops diverged: A epoch %d, B epoch %d, same key %v", provA1.Epoch, provB1.Epoch, provA1.RoomKey == provB1.RoomKey)
	}

	// A revokes phone1: epoch 2 reaches B, which refuses phone1 although B's own phone list never changed.
	rot, err := a.d.RotateAccountRoomKey(ctx, map[string]int64{phone1: time.Now().UnixMilli()})
	if err != nil || !rot.Rotated || rot.Epoch != 2 {
		t.Fatalf("A rotate: %+v err=%v", rot, err)
	}
	if _, err := b.d.AccountRoomKeyForPhone(ctx, phone1, paired); !errors.Is(err, ErrPhoneRevoked) {
		t.Fatalf("B served mesh-wide revoked phone1: %v", err)
	}
	provB2, err := b.d.AccountRoomKeyForPhone(ctx, phone2, paired)
	if err != nil || provB2.Epoch != 2 || provB2.RoomKey == provA1.RoomKey {
		t.Fatalf("phone2 on B: epoch=%d old key=%v err=%v", provB2.Epoch, provB2.RoomKey == provA1.RoomKey, err)
	}
	provA2, err := a.d.AccountRoomKeyForPhone(ctx, phone2, paired)
	if err != nil || provA2.RoomKey != provB2.RoomKey {
		t.Fatalf("A and B diverged after rotation: err=%v", err)
	}

	// Partition: B down -> A refuses to hand out the key although it exchanged state with B moments ago.
	stopNode(t, b)
	if _, err := a.d.AccountRoomKeyForPhone(ctx, phone2, paired); !errors.Is(err, ErrRevocationSyncRequired) {
		t.Fatalf("partitioned A did not fail closed: %v", err)
	}
}

// A member revoked in the replicated state (its mesh-view revocation not arrived yet) can neither feed
// its key in nor be handed the current key, on either sync direction.
func TestAccountRoomKeyRevokedMemberNeitherFeedsNorReceivesTheKey(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{AccountID: "acct_roomkey_member_01", Sub: "google-sub-member-01", Email: "member@trygoat.ai", Provider: login.ProviderGoogle}
	f.AutoApprove = &acct
	a := founder(t, ctx, rs, "desktop-member", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("login: %v", err)
	}
	if _, err := a.d.AccountRoomKeyForPhone(ctx, testPhonePub(t), time.Now().UTC().Format(time.RFC3339Nano)); err != nil {
		t.Fatalf("mint: %v", err)
	}
	sc, err := a.d.roomKeyScope()
	if err != nil {
		t.Fatal(err)
	}
	peer := mesh.Member{NodeID: "node_gone", SignPub: "sGone"}
	a.d.roomKeys.mu.Lock()
	a.d.roomKeys.cur.RevokedMembers["sGone"] = true
	before := a.d.roomKeys.cur.Epoch
	a.d.roomKeys.mu.Unlock()

	if _, _, err := a.d.roomKeyFrameFor(roomKeyReplyType, sc, peer); !errors.Is(err, errRoomKeyPeerRevoked) {
		t.Fatalf("revoked member got a key frame: %v", err)
	}
	injected := testRoomState(before+5, "a_lower_node", nil, map[string]bool{"sGone": true}, testRoomKey(t, 7))
	injected.AccountID, injected.MeshID = sc.accountID, sc.meshID
	if err := a.d.mergeRemoteRoomKey(sc, injected.toWire(roomKeyReplyType), peer); !errors.Is(err, errRoomKeyPeerRevoked) {
		t.Fatalf("revoked member fed a key in: %v", err)
	}
	a.d.roomKeys.mu.Lock()
	after := a.d.roomKeys.cur.Epoch
	a.d.roomKeys.mu.Unlock()
	if after != before {
		t.Fatalf("epoch moved from %d to %d on a revoked member's record", before, after)
	}
	// a live member still gets the frame
	if _, has, err := a.d.roomKeyFrameFor(roomKeyReplyType, sc, mesh.Member{NodeID: "node_ok", SignPub: "sOK"}); err != nil || !has {
		t.Fatalf("live member frame: has=%v err=%v", has, err)
	}
}
