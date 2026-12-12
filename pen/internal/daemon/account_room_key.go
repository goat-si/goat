package daemon

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"os"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// The account room key is the 32-byte E2EE key phones use for pen-account-room-v1. Every signed-in
// member of a bound mesh holds the same (epoch, key, revoked phones, revoked members) state: members
// replicate it to each other over member-only Noise_IK sessions (stream "account-room-key"), a phone
// revocation or member revocation mints a fresh key at a higher epoch, and a phone receives the key
// only while it is not revoked mesh-wide and (on a multi-member mesh) right after this node exchanged
// state with every other non-revoked member during the same request.
const (
	accountRoomKeyStream     = "account-room-key"
	accountRoomStateFile     = "account-room-state.json"
	legacyAccountRoomKeyFile = "account-room-key.json"
	accountRoomKeyBytes      = 32
	accountRoomKeyMaxFrame   = 768 << 10
	maxRoomKeyRevokePerCall  = 64
	maxRoomKeyIDLen          = 128
	roomKeyPeerSyncTimeout   = 3 * time.Second
	// Revocations are never pruned (a dropped one would let a phone still listed elsewhere back in).
	// A state past these bounds is refused by every peer, so key issuance fails closed.
	maxRoomKeyRevokedPhones  = 4096
	maxRoomKeyRevokedMembers = 4096

	roomKeySyncType  = "room-key-sync"
	roomKeyReplyType = "room-key-reply"
	roomKeyNoneType  = "room-key-none"
)

// ErrPhoneRevoked: the calling phone's Noise key was revoked mesh-wide after it was paired here.
var ErrPhoneRevoked = errors.New("phone_revoked")

// ErrRevocationSyncRequired: on a multi-member mesh this node could not exchange room-key state with
// every other non-revoked member just now, so the key is not handed out (fail closed).
var ErrRevocationSyncRequired = errors.New("revocation_sync_required")

// AccountRoomKeyResult is returned by local control op account.room.key so the host can deliver
// the key strictly over an already-admitted listed phone Noise_IK session.
type AccountRoomKeyResult struct {
	AccountID string `json:"accountId"`
	MeshID    string `json:"meshId"`
	Epoch     uint64 `json:"epoch"`
	RoomKey   string `json:"roomKey"`
	RelayURL  string `json:"relayUrl,omitempty"`
}

// AccountRoomRotateResult is returned by local control op account.room.rotate. Rotated is false
// when this node holds no account room (signed out or unbound): there is no key to replace.
type AccountRoomRotateResult struct {
	Rotated bool   `json:"rotated"`
	Epoch   uint64 `json:"epoch,omitempty"`
}

// roomKeyState is one replicated account room key generation. Invariant: Key was minted (or
// adopted intact from a peer whose Key was minted) with knowledge of every revocation it carries,
// so a state that covers all known revocations never holds a pre-revocation key.
type roomKeyState struct {
	AccountID string
	MeshID    string
	Epoch     uint64
	UpdatedAt int64
	CreatedBy string
	// RevokedPhones maps a phone Noise key to the latest time (ms) it was revoked anywhere.
	RevokedPhones map[string]int64
	// RevokedMembers holds revoked member sign keys (mesh.View.Revoked).
	RevokedMembers map[string]bool
	Key            []byte
}

func (s *roomKeyState) clone() *roomKeyState {
	if s == nil {
		return nil
	}
	cp := *s
	cp.RevokedPhones = maps.Clone(s.RevokedPhones)
	if cp.RevokedPhones == nil {
		cp.RevokedPhones = map[string]int64{}
	}
	cp.RevokedMembers = maps.Clone(s.RevokedMembers)
	if cp.RevokedMembers == nil {
		cp.RevokedMembers = map[string]bool{}
	}
	cp.Key = slices.Clone(s.Key)
	return &cp
}

func (s *roomKeyState) zero() {
	if s == nil {
		return
	}
	zeroSecretBytes(s.Key)
	s.Key = nil
}

func (s *roomKeyState) valid() bool {
	return s != nil && s.Epoch > 0 && len(s.Key) == accountRoomKeyBytes && s.AccountID != "" && s.MeshID != ""
}

func (s *roomKeyState) matches(accountID, meshID string) bool {
	return s.valid() && s.AccountID == accountID && s.MeshID == meshID
}

// roomKeyWire is both the 0600 state file and the member-to-member sync frame.
type roomKeyWire struct {
	T              string           `json:"t,omitempty"`
	AccountID      string           `json:"accountId"`
	MeshID         string           `json:"meshId"`
	Epoch          uint64           `json:"epoch,omitempty"`
	UpdatedAt      int64            `json:"updatedAt,omitempty"`
	CreatedBy      string           `json:"createdBy,omitempty"`
	RevokedPhones  map[string]int64 `json:"revokedPhones,omitempty"`
	RevokedMembers map[string]bool  `json:"revokedMembers,omitempty"`
	Key            string           `json:"key,omitempty"`
}

func (s *roomKeyState) toWire(t string) roomKeyWire {
	return roomKeyWire{
		T:              t,
		AccountID:      s.AccountID,
		MeshID:         s.MeshID,
		Epoch:          s.Epoch,
		UpdatedAt:      s.UpdatedAt,
		CreatedBy:      s.CreatedBy,
		RevokedPhones:  maps.Clone(s.RevokedPhones),
		RevokedMembers: maps.Clone(s.RevokedMembers),
		Key:            ident.B64.EncodeToString(s.Key),
	}
}

// toState validates a peer's wire record; (nil, nil) means it carries no key.
func (w roomKeyWire) toState() (*roomKeyState, error) { return w.parse(true) }

// parse validates a record; bounded applies the revocation set bounds, which hold for what a peer
// sends but never for this node's own state file (its tombstones are never dropped on a restart).
func (w roomKeyWire) parse(bounded bool) (*roomKeyState, error) {
	if w.Key == "" {
		return nil, nil
	}
	if w.Epoch == 0 || w.AccountID == "" || w.MeshID == "" || len(w.AccountID) > maxRoomKeyIDLen ||
		len(w.MeshID) > maxRoomKeyIDLen || len(w.CreatedBy) > maxRoomKeyIDLen {
		return nil, errors.New("invalid room key record")
	}
	if bounded && (len(w.RevokedPhones) > maxRoomKeyRevokedPhones || len(w.RevokedMembers) > maxRoomKeyRevokedMembers) {
		return nil, errors.New("room key record past the revocation bounds")
	}
	for k := range w.RevokedPhones {
		if _, err := ident.DecodeKey(k); err != nil {
			return nil, errors.New("invalid revoked phone key")
		}
	}
	for k, on := range w.RevokedMembers {
		if !on || k == "" || len(k) > maxRoomKeyIDLen {
			return nil, errors.New("invalid revoked member key")
		}
	}
	raw, err := ident.B64.DecodeString(w.Key)
	if err != nil || len(raw) != accountRoomKeyBytes {
		zeroSecretBytes(raw)
		return nil, errors.New("invalid room key")
	}
	return (&roomKeyState{
		AccountID:      w.AccountID,
		MeshID:         w.MeshID,
		Epoch:          w.Epoch,
		UpdatedAt:      w.UpdatedAt,
		CreatedBy:      w.CreatedBy,
		RevokedPhones:  w.RevokedPhones,
		RevokedMembers: w.RevokedMembers,
		Key:            raw,
	}).clone(), nil
}

// roomKeyPeerSync is the newest successful exchange with one member: the sequence the exchange started with and the
// account generation (roomKeyScope.gen) it ran under.
type roomKeyPeerSync struct {
	seq uint64
	gen uint64
}

// roomKeyBook holds this node's replicated room key state. Lock order: acctSave -> roomKeyBook.mu.
type roomKeyBook struct {
	mu  sync.Mutex
	st  *state.Store
	cur *roomKeyState
	// syncSeq numbers the room-key exchanges this node starts; it is never reset. peerSync holds each member's newest
	// successful exchange by the sequence it started with, so an issuance counts a member only for an exchange that
	// started after the issuance began, whatever the clock says (#5578: equal time.Now() samples on Windows).
	syncSeq  uint64
	peerSync map[string]roomKeyPeerSync
	// broken: the state file exists but cannot be read. Its tombstones may matter, so nothing is
	// minted, merged or served until sign-out, deletion or a mesh change clears it.
	broken bool
}

var errRoomKeyStateUnreadable = errors.New("this machine's account room state is unreadable; sign out and in again")

// loadRoomKeyBook reads account-room-state.json, migrating a single-node account-room-key.json key
// as epoch 1. An unreadable state file leaves the book broken (fail closed) and stays in place.
func loadRoomKeyBook(st *state.Store, selfNodeID string, logf func(string, ...any)) *roomKeyBook {
	b := &roomKeyBook{st: st, peerSync: map[string]roomKeyPeerSync{}}
	if st == nil {
		return b
	}
	var disk roomKeyWire
	ok, err := st.ReadJSON(accountRoomStateFile, &disk)
	if err == nil && ok {
		cur, verr := disk.parse(false)
		if verr == nil && cur != nil {
			b.cur = cur
			_ = os.Remove(st.Path(legacyAccountRoomKeyFile))
			return b
		}
		err = errors.Join(verr, errors.New("no key"))
	}
	if err != nil {
		logf("%s: unreadable, account room key refused until sign-out: %v", accountRoomStateFile, err)
		b.broken = true
		return b
	}
	var legacy struct {
		AccountID string `json:"accountId"`
		MeshID    string `json:"meshId"`
		Key       string `json:"key"`
	}
	if ok, lerr := st.ReadJSON(legacyAccountRoomKeyFile, &legacy); lerr == nil && ok {
		if cur, verr := (roomKeyWire{AccountID: legacy.AccountID, MeshID: legacy.MeshID, Epoch: 1, CreatedBy: selfNodeID, Key: legacy.Key}).toState(); verr == nil && cur != nil {
			b.cur = cur
			if serr := b.saveLocked(); serr != nil {
				logf("%s: migrate: %v", accountRoomStateFile, serr)
			}
			return b
		}
	}
	_ = os.Remove(st.Path(legacyAccountRoomKeyFile))
	return b
}

// saveLocked persists cur (or removes the files when cur is nil) as one atomic 0600 record, so a
// crash never pairs a new key with an old epoch or revocation set.
func (b *roomKeyBook) saveLocked() error {
	if b.st == nil {
		return nil
	}
	if b.cur == nil {
		return errors.Join(removeIfExists(b.st.Path(accountRoomStateFile)), removeIfExists(b.st.Path(legacyAccountRoomKeyFile)))
	}
	if err := b.st.WriteJSON(accountRoomStateFile, b.cur.toWire(""), 0o600); err != nil {
		return err
	}
	_ = os.Remove(b.st.Path(legacyAccountRoomKeyFile))
	return nil
}

func removeIfExists(path string) error {
	if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return nil
}

// clear zeroes and forgets the key and the per-peer sync times (sign-out, deletion, mesh change).
func (b *roomKeyBook) clear() error {
	if b == nil {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.cur.zero()
	b.cur = nil
	clear(b.peerSync)
	if err := b.saveLocked(); err != nil {
		return err
	}
	b.broken = false
	return nil
}

// swapLocked installs next, persisting it first; on a save error cur is kept and next is zeroed.
func (b *roomKeyBook) swapLocked(next *roomKeyState) error {
	prev := b.cur
	if next == prev {
		return nil
	}
	b.cur = next
	if err := b.saveLocked(); err != nil {
		b.cur = prev
		next.zero()
		return err
	}
	prev.zero()
	return nil
}

// memberRevokedLocked: the member's sign key is revoked in the mesh view or in the replicated state
// (a peer may learn a member revocation through the room key before its mesh view catches up).
func (b *roomKeyBook) memberRevokedLocked(v *mesh.View, m mesh.Member) bool {
	if v != nil {
		if _, ok := v.Revoked[m.SignPub]; ok {
			return true
		}
	}
	return b.cur != nil && b.cur.RevokedMembers[m.SignPub]
}

// beginExchange numbers a room-key exchange this node starts now.
func (b *roomKeyBook) beginExchange() uint64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.syncSeq++
	return b.syncSeq
}

// exchangeBoundary is the sequence of the newest exchange started so far: an exchange started from now on has a
// greater one.
func (b *roomKeyBook) exchangeBoundary() uint64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.syncSeq
}

// markSynced records a successful exchange with nodeID that started with seq under account generation gen. The
// newest exchange wins whatever order they finish in; generations only grow, so an older one never replaces a newer.
func (b *roomKeyBook) markSynced(nodeID string, seq, gen uint64) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if cur, ok := b.peerSync[nodeID]; ok && (cur.gen > gen || (cur.gen == gen && cur.seq >= seq)) {
		return
	}
	b.peerSync[nodeID] = roomKeyPeerSync{seq: seq, gen: gen}
}

// allPeersSyncedAfterLocked: every other non-revoked member answered an exchange this node started after boundary
// since (exchangeBoundary), under account generation gen.
func (b *roomKeyBook) allPeersSyncedAfterLocked(v *mesh.View, selfNodeID string, since, gen uint64) bool {
	if v == nil {
		return false
	}
	for _, m := range v.Members {
		if m.NodeID == selfNodeID || b.memberRevokedLocked(v, m) {
			continue
		}
		got, ok := b.peerSync[m.NodeID]
		if !ok || got.gen != gen || got.seq <= since {
			return false
		}
	}
	return true
}

// phoneRevokedLocked: the phone was revoked anywhere in the mesh at or after it was paired here. A
// phone removed and later paired again (pairedAtMs after the revocation) is not refused.
func (b *roomKeyBook) phoneRevokedLocked(noisePub string, pairedAtMs int64) bool {
	if b.cur == nil {
		return false
	}
	at, ok := b.cur.RevokedPhones[noisePub]
	return ok && at >= pairedAtMs
}

// isPhoneRevoked reports whether noisePub is recorded as revoked in the current mesh/account room
// key state (fail-closed if the persisted state file is unreadable).
func (b *roomKeyBook) isPhoneRevoked(accountID, meshID, noisePub string) bool {
	if b == nil {
		return false
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.broken {
		return true
	}
	if b.cur == nil || !b.cur.matches(accountID, meshID) {
		return false
	}
	_, revoked := b.cur.RevokedPhones[noisePub]
	return revoked
}

func randomRoomKey() ([]byte, error) {
	k := make([]byte, accountRoomKeyBytes)
	if _, err := rand.Read(k); err != nil {
		return nil, err
	}
	return k, nil
}

func revokedMemberSet(v *mesh.View) map[string]bool {
	out := map[string]bool{}
	if v != nil {
		for k := range v.Revoked {
			out[k] = true
		}
	}
	return out
}

func unionRevocations(a, b *roomKeyState) (map[string]int64, map[string]bool) {
	phones := maps.Clone(a.RevokedPhones)
	if phones == nil {
		phones = map[string]int64{}
	}
	for k, at := range b.RevokedPhones {
		if prev, ok := phones[k]; !ok || at > prev {
			phones[k] = at
		}
	}
	members := map[string]bool{}
	for k, on := range a.RevokedMembers {
		if on {
			members[k] = true
		}
	}
	for k, on := range b.RevokedMembers {
		if on {
			members[k] = true
		}
	}
	return phones, members
}

// coversRevocations: s already holds every revocation (at its latest time) in the union.
func coversRevocations(s *roomKeyState, phones map[string]int64, members map[string]bool) bool {
	if len(s.RevokedPhones) != len(phones) || len(s.RevokedMembers) != len(members) {
		return false
	}
	for k, at := range phones {
		if got, ok := s.RevokedPhones[k]; !ok || got != at {
			return false
		}
	}
	for k := range members {
		if !s.RevokedMembers[k] {
			return false
		}
	}
	return true
}

// mergeRoomKeyState merges a peer's state into local for the same (accountId, meshId) and returns the
// state to keep (local itself when unchanged). Revocations are unioned (latest time per phone). A key
// that does not cover the union never wins: when neither side covers it, or the covering side has the
// lower epoch, a fresh key is minted at max(epoch)+1. Equal revocations: higher epoch wins, then the
// lower CreatedBy, then the lower key bytes, so every member converges on one key.
func mergeRoomKeyState(local, remote *roomKeyState, selfNodeID string, nowMs int64) (*roomKeyState, bool, error) {
	if !remote.valid() {
		return local, false, nil
	}
	if !local.matches(remote.AccountID, remote.MeshID) {
		return remote.clone(), true, nil
	}
	phones, members := unionRevocations(local, remote)
	localAll := coversRevocations(local, phones, members)
	remoteAll := coversRevocations(remote, phones, members)
	switch {
	case localAll && remoteAll:
		if remote.Epoch != local.Epoch {
			if remote.Epoch > local.Epoch {
				return remote.clone(), true, nil
			}
			return local, false, nil
		}
		if remote.CreatedBy != local.CreatedBy {
			if remote.CreatedBy < local.CreatedBy {
				return remote.clone(), true, nil
			}
			return local, false, nil
		}
		if bytes.Compare(remote.Key, local.Key) < 0 {
			return remote.clone(), true, nil
		}
		return local, false, nil
	case remoteAll && remote.Epoch >= local.Epoch:
		return remote.clone(), true, nil
	case localAll && local.Epoch >= remote.Epoch:
		return local, false, nil
	}
	key, err := randomRoomKey()
	if err != nil {
		return local, false, err
	}
	return &roomKeyState{
		AccountID:      local.AccountID,
		MeshID:         local.MeshID,
		Epoch:          max(local.Epoch, remote.Epoch) + 1,
		UpdatedAt:      nowMs,
		CreatedBy:      selfNodeID,
		RevokedPhones:  phones,
		RevokedMembers: members,
		Key:            key,
	}, true, nil
}

// roomKeyScope is the signed-in account binding a room key operation started under.
type roomKeyScope struct {
	accountID string
	meshID    string
	gen       uint64
	view      *mesh.View
}

// roomKeyScopeLocked reads the current account binding; the caller holds acctSave.
func (d *Daemon) roomKeyScopeLocked() (roomKeyScope, error) {
	if d.isAccountDeleting() {
		return roomKeyScope{}, errors.New("account deletion is in progress")
	}
	v := d.view()
	if v == nil || v.Account == nil {
		return roomKeyScope{}, errors.New("mesh is not bound to an account")
	}
	accountID := strings.TrimSpace(v.Account.AccountID)
	d.mu.Lock()
	signedIn := d.localAcct != nil
	if signedIn && accountID == "" {
		accountID = strings.TrimSpace(d.localAcct.AccountID)
	}
	d.mu.Unlock()
	if !signedIn {
		return roomKeyScope{}, errors.New("not signed in")
	}
	if accountID == "" || v.MeshID == "" {
		return roomKeyScope{}, errors.New("account or mesh id unavailable")
	}
	return roomKeyScope{accountID: accountID, meshID: v.MeshID, gen: d.acctGen, view: v}, nil
}

func (d *Daemon) roomKeyScope() (roomKeyScope, error) {
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	return d.roomKeyScopeLocked()
}

var errRoomKeyScopeChanged = errors.New("this machine's account or mesh changed; try again")

// commitRoomKey applies change to the book under acctSave, only while the account binding, sign-in
// generation and sign-in are the ones sc was read under, so a sync or rotation finishing after
// sign-out, deletion or a mesh change never brings a key back.
func (d *Daemon) commitRoomKey(sc roomKeyScope, change func(cur *roomKeyState, v *mesh.View) (*roomKeyState, error)) error {
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	now, err := d.roomKeyScopeLocked()
	if err != nil {
		return err
	}
	if now.gen != sc.gen || now.accountID != sc.accountID || now.meshID != sc.meshID {
		return errRoomKeyScopeChanged
	}
	b := d.roomKeys
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.broken {
		return errRoomKeyStateUnreadable
	}
	cur := b.cur
	if !cur.matches(sc.accountID, sc.meshID) {
		cur = nil
	}
	next, err := change(cur, now.view)
	if err != nil {
		return err
	}
	if next == nil || next == cur {
		return nil
	}
	return b.swapLocked(next)
}

// ensureRoomKeyMemberRevocations mints a fresh key when the mesh revoked a member the current key
// predates.
func (d *Daemon) ensureRoomKeyMemberRevocations(sc roomKeyScope) error {
	return d.commitRoomKey(sc, func(cur *roomKeyState, v *mesh.View) (*roomKeyState, error) {
		if cur == nil {
			return nil, nil
		}
		revoked := revokedMemberSet(v)
		missing := false
		for k := range revoked {
			if !cur.RevokedMembers[k] {
				missing = true
				break
			}
		}
		if !missing {
			return nil, nil
		}
		key, err := randomRoomKey()
		if err != nil {
			return nil, fmt.Errorf("rotate room key for member revocation: %w", err)
		}
		next := cur.clone()
		zeroSecretBytes(next.Key)
		for k := range revoked {
			next.RevokedMembers[k] = true
		}
		next.Epoch++
		next.UpdatedAt = d.now().UnixMilli()
		next.CreatedBy = d.nodeID
		next.Key = key
		return next, nil
	})
}

// roomKeyMemberRevoked runs after the mesh view revoked a member.
func (d *Daemon) roomKeyMemberRevoked() {
	sc, err := d.roomKeyScope()
	if err != nil {
		return
	}
	if err := d.ensureRoomKeyMemberRevocations(sc); err != nil {
		d.opt.Logf("account room key: %v", err)
		return
	}
	ctx, cancel := context.WithTimeout(d.runCtx, 2*roomKeyPeerSyncTimeout)
	defer cancel()
	d.syncRoomKeyPeers(ctx, sc)
}

func (d *Daemon) roomKeyEpochSnapshot() (uint64, string) {
	d.roomKeys.mu.Lock()
	defer d.roomKeys.mu.Unlock()
	if d.roomKeys.cur == nil {
		return 0, ""
	}
	return d.roomKeys.cur.Epoch, d.roomKeys.cur.CreatedBy
}

// syncRoomKeyPeers exchanges state with every other member in parallel, and once more when the
// first round changed this node's key (so a revocation learnt from one peer reaches the others).
// It reports whether every other member answered.
func (d *Daemon) syncRoomKeyPeers(ctx context.Context, sc roomKeyScope) bool {
	v := d.view()
	if v == nil {
		return false
	}
	var peers []mesh.Member
	d.roomKeys.mu.Lock()
	for _, m := range v.SortedMembers() {
		if m.NodeID != d.nodeID && !d.roomKeys.memberRevokedLocked(v, m) {
			peers = append(peers, m)
		}
	}
	d.roomKeys.mu.Unlock()
	if len(peers) == 0 {
		return true
	}
	round := func() bool {
		var wg sync.WaitGroup
		ok := make([]bool, len(peers))
		for i, p := range peers {
			wg.Add(1)
			go func() {
				defer wg.Done()
				ok[i] = d.syncRoomKeyWithPeer(ctx, sc, p)
			}()
		}
		wg.Wait()
		return !slices.Contains(ok, false)
	}
	beforeEpoch, beforeBy := d.roomKeyEpochSnapshot()
	all := round()
	if afterEpoch, afterBy := d.roomKeyEpochSnapshot(); len(peers) > 1 && (afterEpoch != beforeEpoch || afterBy != beforeBy) {
		all = round() && all
	}
	return all
}

var errRoomKeyPeerRevoked = errors.New("room key peer is revoked")

// roomKeyFrameFor snapshots the key for peer in the same hold that checks the peer is not revoked,
// so a revocation installed concurrently never lets the rotated key reach the revoked member. has
// reports whether a key for sc went into the frame.
func (d *Daemon) roomKeyFrameFor(t string, sc roomKeyScope, peer mesh.Member) (frame []byte, has bool, err error) {
	b := d.roomKeys
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.memberRevokedLocked(d.view(), peer) {
		return nil, false, errRoomKeyPeerRevoked
	}
	w := roomKeyWire{T: t, AccountID: sc.accountID, MeshID: sc.meshID}
	if !b.broken && b.cur.matches(sc.accountID, sc.meshID) {
		w = b.cur.toWire(t)
		has = true
	}
	frame, err = json.Marshal(w)
	return frame, has, err
}

// mergeRemoteRoomKey merges a peer's frame into the book (fenced by commitRoomKey). The peer is
// checked against both revocation sources in the same hold that installs the merge, so a member
// revoked concurrently never feeds its key in.
func (d *Daemon) mergeRemoteRoomKey(sc roomKeyScope, w roomKeyWire, from mesh.Member) error {
	if w.AccountID != sc.accountID || w.MeshID != sc.meshID {
		return errors.New("room key record for another account or mesh")
	}
	remote, err := w.toState()
	if err != nil {
		return err
	}
	if remote == nil {
		return nil
	}
	defer remote.zero()
	return d.commitRoomKey(sc, func(cur *roomKeyState, v *mesh.View) (*roomKeyState, error) {
		if d.roomKeys.memberRevokedLocked(v, from) {
			return nil, errRoomKeyPeerRevoked
		}
		next, changed, err := mergeRoomKeyState(cur, remote, d.nodeID, d.now().UnixMilli())
		if err != nil || !changed {
			return nil, err
		}
		return next, nil
	})
}

func (d *Daemon) syncRoomKeyWithPeer(ctx context.Context, sc roomKeyScope, peer mesh.Member) bool {
	// Numbered before the dial: only what the peer answers to this exchange can count for an issuance that began
	// before it started.
	seq := d.roomKeys.beginExchange()
	noise, err := ident.DecodeKey(peer.NoisePub)
	if err != nil {
		return false
	}
	pctx, cancel := context.WithTimeout(ctx, roomKeyPeerSyncTimeout)
	defer cancel()
	plan := d.relayPlan()
	sec, _, _, err := openMemberPathsFallback(d.withEntitlement(pctx), d.directURLsForMember(peer), plan.mesh(), plan.fallback, d.id, peer.NodeID, noise, session.Payload{V: 1, Stream: accountRoomKeyStream})
	if err != nil {
		return false
	}
	defer sec.Close(wire.CodeNormal)
	frame, _, err := d.roomKeyFrameFor(roomKeySyncType, sc, peer)
	if err != nil {
		return false
	}
	err = sec.Send(frame)
	zeroSecretBytes(frame)
	if err != nil {
		return false
	}
	raw, err := sec.Recv(pctx)
	if err != nil || len(raw) == 0 || len(raw) > accountRoomKeyMaxFrame {
		return false
	}
	var rep roomKeyWire
	err = json.Unmarshal(raw, &rep)
	zeroSecretBytes(raw)
	if err != nil {
		return false
	}
	switch rep.T {
	case roomKeyNoneType:
		// The peer holds no account room (signed out, or deleting): it has no key to hand out.
	case roomKeyReplyType:
		if err := d.mergeRemoteRoomKey(sc, rep, peer); err != nil {
			return false
		}
	default:
		return false
	}
	d.roomKeys.markSynced(peer.NodeID, seq, sc.gen)
	return true
}

// serveAccountRoomKey answers a member's room-key sync (KindSession, stream account-room-key): only
// current non-revoked members are admitted (admit) and registered (handleOpen).
func (d *Daemon) serveAccountRoomKey(ctx context.Context, sec *session.Secure) {
	defer sec.Close(wire.CodeNormal)
	rctx, cancel := context.WithTimeout(ctx, roomKeyPeerSyncTimeout)
	defer cancel()
	raw, err := sec.Recv(rctx)
	if err != nil || len(raw) == 0 || len(raw) > accountRoomKeyMaxFrame {
		return
	}
	var req roomKeyWire
	err = json.Unmarshal(raw, &req)
	zeroSecretBytes(raw)
	if err != nil || req.T != roomKeySyncType {
		return
	}
	none := func() {
		rep, _ := json.Marshal(roomKeyWire{T: roomKeyNoneType})
		_ = sec.Send(rep)
	}
	sc, err := d.roomKeyScope()
	if err != nil || req.AccountID != sc.accountID || req.MeshID != sc.meshID {
		none()
		return
	}
	d.roomKeys.mu.Lock()
	broken := d.roomKeys.broken
	d.roomKeys.mu.Unlock()
	if broken {
		// it can hand out nothing; the peer's own tombstones keep it safe
		none()
		return
	}
	peer, ok := sc.view.MemberByNoise(sec.RemoteStatic)
	if !ok {
		return
	}
	if err := d.ensureRoomKeyMemberRevocations(sc); err != nil {
		return
	}
	// A member revoked anywhere in the mesh neither feeds a key in (checked in the merge's commit)
	// nor gets one back (checked in the frame's snapshot).
	if err := d.mergeRemoteRoomKey(sc, req, peer); err != nil {
		return
	}
	frame, has, err := d.roomKeyFrameFor(roomKeyReplyType, sc, peer)
	if err != nil {
		return
	}
	// The peer is not marked as synced here: its frame may have been sent before an issuance on this node began, so
	// only exchanges this node starts count for its freshness (#5578). Every issuance starts its own.
	if !has {
		zeroSecretBytes(frame)
		none()
		return
	}
	_ = sec.Send(frame)
	zeroSecretBytes(frame)
}

func parsePairedAtMs(s string) int64 {
	t, err := time.Parse(time.RFC3339Nano, strings.TrimSpace(s))
	if err != nil {
		return 0
	}
	return t.UnixMilli()
}

// AccountRoomKeyForPhone returns the mesh's current room key for a listed owner phone (the host
// checked the pairing): refused when the phone was revoked mesh-wide at or after pairedAt, and on a
// multi-member mesh unless this node exchanged state with every other non-revoked member during this
// request. The first signed-in member mints epoch 1.
func (d *Daemon) AccountRoomKeyForPhone(ctx context.Context, callerNoisePub, callerPairedAt string) (AccountRoomKeyResult, error) {
	caller := strings.TrimSpace(callerNoisePub)
	if _, err := ident.DecodeKey(caller); err != nil {
		return AccountRoomKeyResult{}, errors.New("caller phone key required")
	}
	pairedAtMs := parsePairedAtMs(callerPairedAt)
	sc, err := d.roomKeyScope()
	if err != nil {
		return AccountRoomKeyResult{}, err
	}
	d.roomKeys.mu.Lock()
	broken := d.roomKeys.broken
	d.roomKeys.mu.Unlock()
	if broken {
		return AccountRoomKeyResult{}, errRoomKeyStateUnreadable
	}
	if err := d.ensureRoomKeyMemberRevocations(sc); err != nil {
		return AccountRoomKeyResult{}, err
	}
	b := d.roomKeys
	multi := len(sc.view.Members) > 1
	has := func() bool {
		b.mu.Lock()
		defer b.mu.Unlock()
		return b.cur.matches(sc.accountID, sc.meshID)
	}
	// No cached freshness: a revocation made on another member while this node was cut off must
	// never let it hand out the old key, so every issuance exchanges state with every member first.
	since := b.exchangeBoundary()
	if multi {
		d.syncRoomKeyPeers(ctx, sc)
	}
	if !has() {
		minted := false
		err := d.commitRoomKey(sc, func(cur *roomKeyState, v *mesh.View) (*roomKeyState, error) {
			if cur != nil {
				return nil, nil
			}
			key, err := randomRoomKey()
			if err != nil {
				return nil, err
			}
			minted = true
			return &roomKeyState{
				AccountID:      sc.accountID,
				MeshID:         sc.meshID,
				Epoch:          1,
				UpdatedAt:      d.now().UnixMilli(),
				CreatedBy:      d.nodeID,
				RevokedPhones:  map[string]int64{},
				RevokedMembers: revokedMemberSet(v),
				Key:            key,
			}, nil
		})
		if err != nil {
			return AccountRoomKeyResult{}, err
		}
		if minted && multi {
			since = b.exchangeBoundary()
			d.syncRoomKeyPeers(ctx, sc)
		}
	}
	if multi {
		b.mu.Lock()
		synced := b.allPeersSyncedAfterLocked(d.view(), d.nodeID, since, sc.gen)
		b.mu.Unlock()
		if !synced {
			return AccountRoomKeyResult{}, ErrRevocationSyncRequired
		}
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if !b.cur.matches(sc.accountID, sc.meshID) {
		return AccountRoomKeyResult{}, errRoomKeyScopeChanged
	}
	if b.phoneRevokedLocked(caller, pairedAtMs) {
		return AccountRoomKeyResult{}, ErrPhoneRevoked
	}
	return AccountRoomKeyResult{
		AccountID: sc.accountID,
		MeshID:    sc.meshID,
		Epoch:     b.cur.Epoch,
		RoomKey:   ident.B64.EncodeToString(b.cur.Key),
		RelayURL:  d.relayURL(),
	}, nil
}

// RotateAccountRoomKey records revoked phone Noise keys and mints a fresh key at the next epoch,
// persisting before the old key is zeroed, then pushes the new state to the other members. A node
// with no account room (signed out or unbound) reports Rotated false: the host keeps the revocation
// journaled and hands it over again once this node holds the room.
func (d *Daemon) RotateAccountRoomKey(ctx context.Context, revokePhones map[string]int64) (AccountRoomRotateResult, error) {
	if len(revokePhones) > maxRoomKeyRevokePerCall {
		return AccountRoomRotateResult{}, errors.New("too many phone keys to revoke at once")
	}
	// Each phone carries the time it was removed (ms), so a revocation replayed late never refuses
	// a pairing made after the removal; a missing or future time becomes now.
	nowMs := d.now().UnixMilli()
	pubs := make(map[string]int64, len(revokePhones))
	for raw, at := range revokePhones {
		pub := strings.TrimSpace(raw)
		if _, err := ident.DecodeKey(pub); err != nil {
			return AccountRoomRotateResult{}, errors.New("invalid phone key to revoke")
		}
		if at <= 0 || at > nowMs+time.Minute.Milliseconds() {
			at = nowMs
		}
		pubs[pub] = at
	}
	// A binding that changes mid-rotation (sign-out and sign-in again) is read again, so the
	// revocation lands in whatever account room this node holds now.
	for attempt := 0; attempt < 3; attempt++ {
		sc, err := d.roomKeyScope()
		if err != nil {
			return AccountRoomRotateResult{Rotated: false}, nil
		}
		epoch, err := d.rotateRoomKeyIn(sc, pubs)
		if errors.Is(err, errRoomKeyScopeChanged) {
			continue
		}
		if err != nil {
			return AccountRoomRotateResult{}, err
		}
		d.syncRoomKeyPeers(ctx, sc)
		return AccountRoomRotateResult{Rotated: true, Epoch: epoch}, nil
	}
	return AccountRoomRotateResult{}, errRoomKeyScopeChanged
}

func (d *Daemon) rotateRoomKeyIn(sc roomKeyScope, pubs map[string]int64) (uint64, error) {
	var epoch uint64
	err := d.commitRoomKey(sc, func(cur *roomKeyState, v *mesh.View) (*roomKeyState, error) {
		key, err := randomRoomKey()
		if err != nil {
			return nil, err
		}
		nowMs := d.now().UnixMilli()
		next := &roomKeyState{
			AccountID:      sc.accountID,
			MeshID:         sc.meshID,
			Epoch:          1,
			RevokedPhones:  map[string]int64{},
			RevokedMembers: revokedMemberSet(v),
		}
		if cur != nil {
			next = cur.clone()
			zeroSecretBytes(next.Key)
			next.Epoch = cur.Epoch + 1
			for k := range revokedMemberSet(v) {
				next.RevokedMembers[k] = true
			}
		}
		for pub, at := range pubs {
			if at > next.RevokedPhones[pub] {
				next.RevokedPhones[pub] = at
			}
		}
		next.UpdatedAt = nowMs
		next.CreatedBy = d.nodeID
		next.Key = key
		epoch = next.Epoch
		return next, nil
	})
	return epoch, err
}
