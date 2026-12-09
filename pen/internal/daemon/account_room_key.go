package daemon

import (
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

	"github.com/goat-si/goat/apps/pen/internal/accountroom"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	accountRoomKeyStreamName    = "account-room-key"
	accountRoomStateFile        = "account_room_state.json"
	legacyAccountRoomMetaFile   = "account_room_key.json"
	legacyAccountRoomSecretFile = "account_room.key"
	accountRoomKeyLen           = 32
	accountRoomKeyMaxFrameBytes = 16 << 10
	roomKeyFreshnessWindow      = 2 * time.Minute
	roomKeyPeerSyncTimeout      = 8 * time.Second
)

// ErrPhoneRevoked indicates a phone's Noise key has been revoked mesh-wide and may not receive
// the current E2EE account room key.
var ErrPhoneRevoked = errors.New("phone_revoked")

// ErrRevocationSyncRequired indicates a multi-member mesh has no fresh peer revocation sync within
// roomKeyFreshnessWindow and failed to reach peers, so room key issuance fails closed.
var ErrRevocationSyncRequired = errors.New("revocation_sync_required")

// AccountRoomKeyState holds the mesh's shared E2EE account-room key metadata and mesh-wide
// phone & member revocation sets. Raw key material is persisted separately in account_room.key (0600)
// and zeroed in memory on rotation, logout, unbind, deletion, and daemon stop.
type AccountRoomKeyState struct {
	AccountID      string           `json:"accountId"`
	MeshID         string           `json:"meshId"`
	Epoch          uint64           `json:"epoch"`
	UpdatedAt      int64            `json:"updatedAt"`
	CreatedBy      string           `json:"createdBy"`
	RevokedPhones  map[string]int64 `json:"revokedPhones,omitempty"`
	RevokedMembers map[string]bool  `json:"revokedMembers,omitempty"`
	Key            []byte           `json:"-"`
}

func (s *AccountRoomKeyState) clone() *AccountRoomKeyState {
	if s == nil {
		return nil
	}
	cp := *s
	if s.RevokedPhones != nil {
		cp.RevokedPhones = maps.Clone(s.RevokedPhones)
	}
	if s.RevokedMembers != nil {
		cp.RevokedMembers = maps.Clone(s.RevokedMembers)
	}
	if len(s.Key) > 0 {
		cp.Key = slices.Clone(s.Key)
	}
	return &cp
}

func (s *AccountRoomKeyState) zero() {
	if s == nil {
		return
	}
	zeroSecretBytes(s.Key)
	s.Key = nil
}

// AccountRoomMember is an active member from the desktop's cryptographically verified Pen 2 mesh view.
type AccountRoomMember struct {
	NodeID   string `json:"nodeId"`
	NoisePub string `json:"noisePub"`
	Name     string `json:"name"`
}

// AccountRoomKeyProvision is the response returned by local control op `account.room.key`
// for the Rust host to serve over an authenticated owner-paired Noise_IK phone session.
type AccountRoomKeyProvision struct {
	AccountID string              `json:"accountId"`
	MeshID    string              `json:"meshId"`
	Epoch     uint64              `json:"epoch"`
	RoomKey   string              `json:"roomKey"`
	RelayURLs []string            `json:"relayUrls"`
	Channel   string              `json:"channel"`
	NodeID    string              `json:"nodeId"`
	Members   []AccountRoomMember `json:"members"`
}

// accountRoomStateDisk is the single atomic 0600 persisted transaction record pairing key, epoch,
// and revocation sets so a crash can never leave a new key paired with an old epoch or revocation set.
type accountRoomStateDisk struct {
	AccountID      string           `json:"accountId"`
	MeshID         string           `json:"meshId"`
	Epoch          uint64           `json:"epoch"`
	UpdatedAt      int64            `json:"updatedAt"`
	CreatedBy      string           `json:"createdBy"`
	RevokedPhones  map[string]int64 `json:"revokedPhones,omitempty"`
	RevokedMembers map[string]bool  `json:"revokedMembers,omitempty"`
	KeyB64         string           `json:"keyB64"`
}

// accountRoomKeyBook manages durable storage, partition-safe merge/rotation, and presence publication.
type accountRoomKeyBook struct {
	mu           sync.Mutex
	st           *state.Store
	cur          *AccountRoomKeyState
	peerSyncAt   map[string]time.Time
	pubMu        sync.Mutex
	pubSub       *accountroom.Publisher
	pubAccountID string
	pubEpoch     uint64
	pubRelayURL  string
}

func loadAccountRoomKeyBook(st *state.Store) (*accountRoomKeyBook, error) {
	b := &accountRoomKeyBook{st: st, peerSyncAt: map[string]time.Time{}}
	if st == nil {
		return b, nil
	}
	var disk accountRoomStateDisk
	ok, err := st.ReadJSON(accountRoomStateFile, &disk)
	if err != nil {
		return nil, fmt.Errorf("load %s: %w", accountRoomStateFile, err)
	}
	if !ok {
		_ = os.Remove(st.Path(legacyAccountRoomSecretFile))
		_ = os.Remove(st.Path(legacyAccountRoomMetaFile))
		return b, nil
	}
	rawKey, err := ident.B64.DecodeString(strings.TrimSpace(disk.KeyB64))
	if err != nil || len(rawKey) != accountRoomKeyLen {
		zeroSecretBytes(rawKey)
		return nil, fmt.Errorf("load %s: corrupt key", accountRoomStateFile)
	}
	revPhones := disk.RevokedPhones
	if revPhones == nil {
		revPhones = map[string]int64{}
	}
	revMembers := disk.RevokedMembers
	if revMembers == nil {
		revMembers = map[string]bool{}
	}
	b.cur = &AccountRoomKeyState{
		AccountID:      disk.AccountID,
		MeshID:         disk.MeshID,
		Epoch:          disk.Epoch,
		UpdatedAt:      disk.UpdatedAt,
		CreatedBy:      disk.CreatedBy,
		RevokedPhones:  revPhones,
		RevokedMembers: revMembers,
		Key:            rawKey,
	}
	return b, nil
}

func (b *accountRoomKeyBook) saveLocked() error {
	if b.st == nil {
		return nil
	}
	if b.cur == nil || len(b.cur.Key) != accountRoomKeyLen {
		_ = os.Remove(b.st.Path(accountRoomStateFile))
		_ = os.Remove(b.st.Path(legacyAccountRoomSecretFile))
		_ = os.Remove(b.st.Path(legacyAccountRoomMetaFile))
		return nil
	}
	disk := accountRoomStateDisk{
		AccountID:      b.cur.AccountID,
		MeshID:         b.cur.MeshID,
		Epoch:          b.cur.Epoch,
		UpdatedAt:      b.cur.UpdatedAt,
		CreatedBy:      b.cur.CreatedBy,
		RevokedPhones:  b.cur.RevokedPhones,
		RevokedMembers: b.cur.RevokedMembers,
		KeyB64:         ident.B64.EncodeToString(b.cur.Key),
	}
	if err := b.st.WriteJSON(accountRoomStateFile, disk, 0o600); err != nil {
		return err
	}
	_ = os.Remove(b.st.Path(legacyAccountRoomSecretFile))
	_ = os.Remove(b.st.Path(legacyAccountRoomMetaFile))
	return nil
}

func (b *accountRoomKeyBook) allPeersFreshLocked(v *mesh.View, selfNodeID string, now time.Time) bool {
	if v == nil {
		return false
	}
	for _, m := range v.Members {
		if m.NodeID == selfNodeID {
			continue
		}
		ts, ok := b.peerSyncAt[m.NodeID]
		if !ok || now.Sub(ts) > roomKeyFreshnessWindow {
			return false
		}
	}
	return true
}

func (b *accountRoomKeyBook) isPhoneRevoked(noisePub string) bool {
	if b == nil || noisePub == "" {
		return false
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.cur == nil {
		return false
	}
	_, revoked := b.cur.RevokedPhones[noisePub]
	return revoked
}

func (b *accountRoomKeyBook) stopPublisher() {
	if b == nil {
		return
	}
	b.pubMu.Lock()
	sub := b.pubSub
	b.pubSub = nil
	b.pubAccountID = ""
	b.pubEpoch = 0
	b.pubRelayURL = ""
	b.pubMu.Unlock()
	if sub != nil {
		sub.Stop()
	}
}

func (b *accountRoomKeyBook) clear() {
	if b == nil {
		return
	}
	b.stopPublisher()
	b.mu.Lock()
	if b.cur != nil {
		b.cur.zero()
		b.cur = nil
	}
	clear(b.peerSyncAt)
	_ = b.saveLocked()
	b.mu.Unlock()
}

func randomRoomKeyBytes() ([]byte, error) {
	k := make([]byte, accountRoomKeyLen)
	if _, err := rand.Read(k); err != nil {
		return nil, err
	}
	return k, nil
}

func snapshotRevokedMembers(v *mesh.View) map[string]bool {
	out := map[string]bool{}
	if v == nil {
		return out
	}
	for signPub := range v.Revoked {
		out[signPub] = true
	}
	return out
}

func unionPhoneRevocations(a, b map[string]int64) map[string]int64 {
	out := map[string]int64{}
	for k, ts := range a {
		out[k] = ts
	}
	for k, ts := range b {
		if prev, ok := out[k]; !ok || ts < prev {
			out[k] = ts
		}
	}
	return out
}

func unionMemberRevocations(a, b map[string]bool) map[string]bool {
	out := map[string]bool{}
	for k, v := range a {
		if v {
			out[k] = true
		}
	}
	for k, v := range b {
		if v {
			out[k] = true
		}
	}
	return out
}

func mapsEqualPhones(a, b map[string]int64) bool {
	if len(a) != len(b) {
		return false
	}
	for k := range a {
		if _, ok := b[k]; !ok {
			return false
		}
	}
	return true
}

func mapsEqualMembers(a, b map[string]bool) bool {
	if len(a) != len(b) {
		return false
	}
	for k, v := range a {
		if b[k] != v {
			return false
		}
	}
	return true
}

// mergeRoomKeyState merges local and remote AccountRoomKeyStates for the same (accountId, meshId).
// Returns (merged, changed, needRebroadcast).
// Security invariant:
//   - Both phone revocations (RevokedPhones) AND member revocations (RevokedMembers) are unioned.
//   - If NEITHER key was generated with the full union (divergent partitioned revocations), BOTH old
//     keys are rejected and a fresh CSPRNG key is minted at max(epoch)+1 with the full union.
//   - If one side has a strict superset of revocations but a lower epoch than the other, a fresh key
//     is minted at max(epoch)+1 so no pre-revocation key ever wins.
//   - Only when both revocation sets match: higher epoch wins; equal epoch breaks ties deterministically
//     by lexicographically smallest CreatedBy nodeID.
func mergeRoomKeyState(
	local *AccountRoomKeyState,
	remote *AccountRoomKeyState,
	selfNodeID string,
	nowMs int64,
) (merged *AccountRoomKeyState, changed bool, needPush bool, err error) {
	if remote == nil || len(remote.Key) != accountRoomKeyLen || remote.Epoch == 0 {
		return local, false, false, nil
	}
	if local == nil || len(local.Key) != accountRoomKeyLen || local.AccountID != remote.AccountID || local.MeshID != remote.MeshID {
		cp := remote.clone()
		if cp.RevokedPhones == nil {
			cp.RevokedPhones = map[string]int64{}
		}
		if cp.RevokedMembers == nil {
			cp.RevokedMembers = map[string]bool{}
		}
		return cp, true, false, nil
	}

	uPhones := unionPhoneRevocations(local.RevokedPhones, remote.RevokedPhones)
	uMembers := unionMemberRevocations(local.RevokedMembers, remote.RevokedMembers)
	localHasAll := mapsEqualPhones(local.RevokedPhones, uPhones) && mapsEqualMembers(local.RevokedMembers, uMembers)
	remoteHasAll := mapsEqualPhones(remote.RevokedPhones, uPhones) && mapsEqualMembers(remote.RevokedMembers, uMembers)

	// Divergent histories: neither key covers all revocations -> mint a brand-new epoch+1 key!
	if !localHasAll && !remoteHasAll {
		freshKey, kerr := randomRoomKeyBytes()
		if kerr != nil {
			return local, false, false, kerr
		}
		next := &AccountRoomKeyState{
			AccountID:      local.AccountID,
			MeshID:         local.MeshID,
			Epoch:          max(local.Epoch, remote.Epoch) + 1,
			UpdatedAt:      nowMs,
			CreatedBy:      selfNodeID,
			RevokedPhones:  uPhones,
			RevokedMembers: uMembers,
			Key:            freshKey,
		}
		return next, true, true, nil
	}

	// Remote strictly dominates local's revocation sets.
	if remoteHasAll && !localHasAll {
		if remote.Epoch >= local.Epoch {
			return remote.clone(), true, false, nil
		}
		// Remote had more revocations at a lower epoch -> mint fresh key at max+1 so old key is never reused.
		freshKey, kerr := randomRoomKeyBytes()
		if kerr != nil {
			return local, false, false, kerr
		}
		next := &AccountRoomKeyState{
			AccountID:      local.AccountID,
			MeshID:         local.MeshID,
			Epoch:          max(local.Epoch, remote.Epoch) + 1,
			UpdatedAt:      nowMs,
			CreatedBy:      selfNodeID,
			RevokedPhones:  uPhones,
			RevokedMembers: uMembers,
			Key:            freshKey,
		}
		return next, true, true, nil
	}

	// Local strictly dominates remote's revocation sets.
	if localHasAll && !remoteHasAll {
		if local.Epoch >= remote.Epoch {
			return local, false, true, nil
		}
		freshKey, kerr := randomRoomKeyBytes()
		if kerr != nil {
			return local, false, false, kerr
		}
		next := &AccountRoomKeyState{
			AccountID:      local.AccountID,
			MeshID:         local.MeshID,
			Epoch:          max(local.Epoch, remote.Epoch) + 1,
			UpdatedAt:      nowMs,
			CreatedBy:      selfNodeID,
			RevokedPhones:  uPhones,
			RevokedMembers: uMembers,
			Key:            freshKey,
		}
		return next, true, true, nil
	}

	// Identical revocation sets: higher epoch wins; tie-break deterministically by lowest CreatedBy.
	if remote.Epoch > local.Epoch {
		return remote.clone(), true, false, nil
	}
	if remote.Epoch < local.Epoch {
		return local, false, true, nil
	}
	if remote.CreatedBy != "" && (local.CreatedBy == "" || remote.CreatedBy < local.CreatedBy) {
		return remote.clone(), true, false, nil
	}
	if local.CreatedBy < remote.CreatedBy {
		return local, false, true, nil
	}
	return local, false, false, nil
}

type roomKeyWireEnvelope struct {
	T              string           `json:"t"`
	AccountID      string           `json:"accountId"`
	MeshID         string           `json:"meshId"`
	Epoch          uint64           `json:"epoch"`
	UpdatedAt      int64            `json:"updatedAt"`
	CreatedBy      string           `json:"createdBy"`
	RevokedPhones  map[string]int64 `json:"revokedPhones,omitempty"`
	RevokedMembers map[string]bool  `json:"revokedMembers,omitempty"`
	KeyB64         string           `json:"keyB64,omitempty"`
}

func (s *AccountRoomKeyState) toWireEnvelope(typ string) roomKeyWireEnvelope {
	if s == nil {
		return roomKeyWireEnvelope{T: typ}
	}
	return roomKeyWireEnvelope{
		T:              typ,
		AccountID:      s.AccountID,
		MeshID:         s.MeshID,
		Epoch:          s.Epoch,
		UpdatedAt:      s.UpdatedAt,
		CreatedBy:      s.CreatedBy,
		RevokedPhones:  maps.Clone(s.RevokedPhones),
		RevokedMembers: maps.Clone(s.RevokedMembers),
		KeyB64:         ident.B64.EncodeToString(s.Key),
	}
}

func (env roomKeyWireEnvelope) toState() (*AccountRoomKeyState, error) {
	if env.KeyB64 == "" || env.Epoch == 0 {
		return nil, nil
	}
	rawKey, err := ident.DecodeKey(env.KeyB64)
	if err != nil || len(rawKey) != accountRoomKeyLen {
		return nil, errors.New("invalid room key")
	}
	st := &AccountRoomKeyState{
		AccountID:      env.AccountID,
		MeshID:         env.MeshID,
		Epoch:          env.Epoch,
		UpdatedAt:      env.UpdatedAt,
		CreatedBy:      env.CreatedBy,
		RevokedPhones:  env.RevokedPhones,
		RevokedMembers: env.RevokedMembers,
		Key:            rawKey,
	}
	if st.RevokedPhones == nil {
		st.RevokedPhones = map[string]int64{}
	}
	if st.RevokedMembers == nil {
		st.RevokedMembers = map[string]bool{}
	}
	return st, nil
}

func (d *Daemon) activeAccountAndMesh() (accountID, meshID string, v *mesh.View, ok bool) {
	if d.isAccountDeleting() || d.isSignedOutMarker() {
		return "", "", nil, false
	}
	v = d.view()
	if v == nil || v.Account == nil || v.MeshID == "" {
		return "", "", v, false
	}
	acctID := strings.TrimSpace(v.Account.AccountID)
	if acctID == "" {
		acctID = strings.TrimSpace(v.Account.Sub)
	}
	if acctID == "" {
		return "", "", v, false
	}
	return acctID, v.MeshID, v, true
}

// serveAccountRoomKey handles member-to-member Noise_IK room-key sync (KindSession 0x01, stream "account-room-key").
// Only active non-revoked mesh members reach this handler (admit() checks v.MemberByNoise(remote)).
func (d *Daemon) serveAccountRoomKey(ctx context.Context, sec *session.Secure) {
	if d.roomKeys == nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	rctx, cancel := context.WithTimeout(ctx, roomKeyPeerSyncTimeout)
	defer cancel()
	raw, err := sec.Recv(rctx)
	if err != nil || len(raw) == 0 || len(raw) > accountRoomKeyMaxFrameBytes {
		sec.Close(wire.CodeNormal)
		return
	}
	var req roomKeyWireEnvelope
	if err := json.Unmarshal(raw, &req); err != nil || req.T != "room-key-sync" {
		sec.Close(wire.CodeNormal)
		return
	}
	acctID, meshID, v, ok := d.activeAccountAndMesh()
	if !ok || req.AccountID != acctID || req.MeshID != meshID {
		rep, _ := json.Marshal(roomKeyWireEnvelope{T: "room-key-none"})
		_ = sec.Send(rep)
		sec.Close(wire.CodeNormal)
		return
	}

	remoteState, err := req.toState()
	if err != nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	defer remoteState.zero()

	// Ensure our own view's member revocations are durably reflected before merging; fail closed on error.
	if err := d.ensureRoomKeyMemberRevocations(acctID, meshID, v); err != nil {
		sec.Close(wire.CodeNormal)
		return
	}

	callerMember, isMember := v.MemberByNoise(sec.RemoteStatic)
	if !isMember {
		sec.Close(wire.CodeNotAdmitted)
		return
	}

	b := d.roomKeys
	now := d.now()
	b.mu.Lock()
	prev := b.cur
	merged, changed, _, merr := mergeRoomKeyState(prev, remoteState, d.nodeID, now.UnixMilli())
	if merr != nil {
		b.mu.Unlock()
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	if changed {
		b.cur = merged
		if err := b.saveLocked(); err != nil {
			// Fail closed: revert in-memory state if atomic persistence failed.
			b.cur = prev
			if merged != nil && merged != prev {
				merged.zero()
			}
			b.mu.Unlock()
			sec.Close(wire.CodeNormal)
			return
		}
		if prev != nil && prev != merged {
			prev.zero()
		}
	}
	if b.peerSyncAt == nil {
		b.peerSyncAt = map[string]time.Time{}
	}
	b.peerSyncAt[callerMember.NodeID] = now
	replyEnv := b.cur.toWireEnvelope("room-key-reply")
	b.mu.Unlock()

	if changed {
		d.reconcileAccountRoomPublisher()
	}
	rep, _ := json.Marshal(replyEnv)
	_ = sec.Send(rep)
	sec.Close(wire.CodeNormal)
}

func (d *Daemon) syncAccountRoomKeyWithPeer(ctx context.Context, peer mesh.Member, acctID, meshID string) (synced bool, needPush bool) {
	if d.roomKeys == nil {
		return false, false
	}
	noise, err := ident.DecodeKey(peer.NoisePub)
	if err != nil {
		return false, false
	}
	pctx, cancel := context.WithTimeout(ctx, roomKeyPeerSyncTimeout)
	defer cancel()
	plan := d.relayPlan()
	sec, _, _, err := openMemberPathsFallback(d.withEntitlement(pctx), d.directURLsForMember(peer), plan.mesh(), plan.fallback, d.id, peer.NodeID, noise, session.Payload{
		V:      1,
		Stream: accountRoomKeyStreamName,
	})
	if err != nil {
		return false, false
	}
	defer sec.Close(wire.CodeNormal)

	b := d.roomKeys
	b.mu.Lock()
	var reqEnv roomKeyWireEnvelope
	if b.cur != nil && b.cur.AccountID == acctID && b.cur.MeshID == meshID {
		reqEnv = b.cur.toWireEnvelope("room-key-sync")
	} else {
		reqEnv = roomKeyWireEnvelope{T: "room-key-sync", AccountID: acctID, MeshID: meshID}
	}
	b.mu.Unlock()

	rawReq, _ := json.Marshal(reqEnv)
	if err := sec.Send(rawReq); err != nil {
		return false, false
	}
	rawRep, err := sec.Recv(pctx)
	if err != nil || len(rawRep) == 0 || len(rawRep) > accountRoomKeyMaxFrameBytes {
		return false, false
	}
	var rep roomKeyWireEnvelope
	if err := json.Unmarshal(rawRep, &rep); err != nil {
		return false, false
	}
	if rep.T != "room-key-reply" {
		return true, false
	}
	remoteState, err := rep.toState()
	if err != nil {
		return false, false
	}
	defer remoteState.zero()

	now := d.now()
	b.mu.Lock()
	prev := b.cur
	merged, changed, push, merr := mergeRoomKeyState(prev, remoteState, d.nodeID, now.UnixMilli())
	if merr != nil {
		b.mu.Unlock()
		return false, false
	}
	if changed {
		b.cur = merged
		if err := b.saveLocked(); err != nil {
			// Fail closed: revert in-memory state if atomic persistence failed.
			b.cur = prev
			if merged != nil && merged != prev {
				merged.zero()
			}
			b.mu.Unlock()
			return false, false
		}
		if prev != nil && prev != merged {
			prev.zero()
		}
	}
	if b.peerSyncAt == nil {
		b.peerSyncAt = map[string]time.Time{}
	}
	b.peerSyncAt[peer.NodeID] = now
	b.mu.Unlock()

	if changed {
		d.reconcileAccountRoomPublisher()
	}
	return true, push
}

// syncAccountRoomKey synchronizes room key & revocation sets with active mesh peers.
// Returns true if all other mesh members were reached (or if this is a 1-member solo mesh).
func (d *Daemon) syncAccountRoomKey(ctx context.Context) bool {
	acctID, meshID, v, ok := d.activeAccountAndMesh()
	if !ok || d.roomKeys == nil {
		return false
	}
	if err := d.ensureRoomKeyMemberRevocations(acctID, meshID, v); err != nil {
		return false
	}
	peers := make([]mesh.Member, 0)
	for _, m := range v.SortedMembers() {
		if m.NodeID != d.nodeID {
			peers = append(peers, m)
		}
	}
	if len(peers) == 0 {
		return true
	}
	reached := 0
	rebroadcast := false
	for _, p := range peers {
		okPeer, push := d.syncAccountRoomKeyWithPeer(ctx, p, acctID, meshID)
		if okPeer {
			reached++
		}
		if push {
			rebroadcast = true
		}
	}
	if rebroadcast {
		for _, p := range peers {
			d.syncAccountRoomKeyWithPeer(ctx, p, acctID, meshID)
		}
	}
	return reached == len(peers)
}

func (d *Daemon) ensureRoomKeyMemberRevocations(acctID, meshID string, v *mesh.View) error {
	if d.roomKeys == nil || v == nil {
		return nil
	}
	currentRevoked := snapshotRevokedMembers(v)
	b := d.roomKeys
	nowMs := d.now().UnixMilli()
	rotated := false
	b.mu.Lock()
	if b.cur != nil && b.cur.AccountID == acctID && b.cur.MeshID == meshID {
		missing := false
		for signPub := range currentRevoked {
			if !b.cur.RevokedMembers[signPub] {
				missing = true
				break
			}
		}
		if missing {
			freshKey, err := randomRoomKeyBytes()
			if err != nil {
				b.mu.Unlock()
				b.stopPublisher()
				return fmt.Errorf("rotate room key for member revocation: %w", err)
			}
			old := b.cur
			next := &AccountRoomKeyState{
				AccountID:      acctID,
				MeshID:         meshID,
				Epoch:          old.Epoch + 1,
				UpdatedAt:      nowMs,
				CreatedBy:      d.nodeID,
				RevokedPhones:  maps.Clone(old.RevokedPhones),
				RevokedMembers: unionMemberRevocations(old.RevokedMembers, currentRevoked),
				Key:            freshKey,
			}
			b.cur = next
			if err := b.saveLocked(); err != nil {
				b.cur = old
				next.zero()
				b.mu.Unlock()
				b.stopPublisher()
				return fmt.Errorf("persist member revocation rotation: %w", err)
			}
			old.zero()
			rotated = true
		}
	}
	b.mu.Unlock()
	if rotated {
		d.reconcileAccountRoomPublisher()
	}
	return nil
}

// RotateAccountRoomKey bumps Epoch+1, records any newly revoked phone Noise public keys and
// current member revocations, persists atomically (rolling back in-memory state on error),
// zeroes the old key only after durable save, pushes to active mesh peers, and restarts the
// encrypted account-room presence publisher.
func (d *Daemon) RotateAccountRoomKey(ctx context.Context, revokeNoisePubs []string) (AccountRoomKeyProvision, error) {
	acctID, meshID, v, ok := d.activeAccountAndMesh()
	if !ok || d.roomKeys == nil {
		return AccountRoomKeyProvision{}, errors.New("account room key unavailable (not signed in or unbound)")
	}
	freshKey, err := randomRoomKeyBytes()
	if err != nil {
		return AccountRoomKeyProvision{}, err
	}
	now := d.now()
	nowMs := now.UnixMilli()
	b := d.roomKeys
	b.mu.Lock()
	prev := b.cur
	var nextEpoch uint64 = 1
	revPhones := map[string]int64{}
	revMembers := snapshotRevokedMembers(v)
	if prev != nil && prev.AccountID == acctID && prev.MeshID == meshID {
		nextEpoch = prev.Epoch + 1
		revPhones = maps.Clone(prev.RevokedPhones)
		if revPhones == nil {
			revPhones = map[string]int64{}
		}
		revMembers = unionMemberRevocations(prev.RevokedMembers, revMembers)
	}
	for _, pub := range revokeNoisePubs {
		if trimmed := strings.TrimSpace(pub); trimmed != "" {
			revPhones[trimmed] = nowMs
		}
	}
	next := &AccountRoomKeyState{
		AccountID:      acctID,
		MeshID:         meshID,
		Epoch:          nextEpoch,
		UpdatedAt:      nowMs,
		CreatedBy:      d.nodeID,
		RevokedPhones:  revPhones,
		RevokedMembers: revMembers,
		Key:            freshKey,
	}
	b.cur = next
	if err := b.saveLocked(); err != nil {
		b.cur = prev
		next.zero()
		b.mu.Unlock()
		return AccountRoomKeyProvision{}, err
	}
	if prev != nil {
		prev.zero()
	}
	b.mu.Unlock()

	// Replicate rotated key & revocation set to active mesh peers.
	d.syncAccountRoomKey(ctx)
	d.reconcileAccountRoomPublisher()

	return d.buildRoomKeyProvision(acctID, meshID, v)
}

// AccountRoomKeyForPhone returns the current mesh E2EE room key for an authenticated owner-paired
// phone after checking mesh-wide phone revocation and (on multi-member meshes) peer sync freshness.
func (d *Daemon) AccountRoomKeyForPhone(ctx context.Context, callerNoisePub string) (AccountRoomKeyProvision, error) {
	acctID, meshID, v, ok := d.activeAccountAndMesh()
	if !ok || d.roomKeys == nil {
		return AccountRoomKeyProvision{}, errors.New("account room key unavailable")
	}
	caller := strings.TrimSpace(callerNoisePub)
	if caller != "" && d.roomKeys.isPhoneRevoked(caller) {
		return AccountRoomKeyProvision{}, ErrPhoneRevoked
	}
	// Fail closed (C-Gate R2 P1 #4): never serve an old key if rotating for a known member revocation fails.
	if err := d.ensureRoomKeyMemberRevocations(acctID, meshID, v); err != nil {
		return AccountRoomKeyProvision{}, err
	}

	multiMember := len(v.Members) > 1
	b := d.roomKeys
	b.mu.Lock()
	hasKey := b.cur != nil && b.cur.AccountID == acctID && b.cur.MeshID == meshID && len(b.cur.Key) == accountRoomKeyLen
	allFresh := b.allPeersFreshLocked(v, d.nodeID, d.now())
	b.mu.Unlock()

	if !hasKey || (multiMember && !allFresh) {
		allReached := d.syncAccountRoomKey(ctx)
		if multiMember && !allReached {
			// Every single active mesh member MUST have synced within roomKeyFreshnessWindow.
			// Partial sync in a 3+ member partition fails closed with ErrRevocationSyncRequired.
			b.mu.Lock()
			freshAll := b.allPeersFreshLocked(v, d.nodeID, d.now())
			b.mu.Unlock()
			if !freshAll {
				return AccountRoomKeyProvision{}, ErrRevocationSyncRequired
			}
		}
	}

	// Re-check revocation after sync (another desktop may have revoked callerNoisePub!).
	if caller != "" && d.roomKeys.isPhoneRevoked(caller) {
		return AccountRoomKeyProvision{}, ErrPhoneRevoked
	}

	// Initialize epoch 1 if still absent (first signed-in desktop on the mesh).
	b.mu.Lock()
	if b.cur == nil || b.cur.AccountID != acctID || b.cur.MeshID != meshID || len(b.cur.Key) != accountRoomKeyLen {
		freshKey, err := randomRoomKeyBytes()
		if err != nil {
			b.mu.Unlock()
			return AccountRoomKeyProvision{}, err
		}
		prev := b.cur
		next := &AccountRoomKeyState{
			AccountID:      acctID,
			MeshID:         meshID,
			Epoch:          1,
			UpdatedAt:      d.now().UnixMilli(),
			CreatedBy:      d.nodeID,
			RevokedPhones:  map[string]int64{},
			RevokedMembers: snapshotRevokedMembers(v),
			Key:            freshKey,
		}
		b.cur = next
		if err := b.saveLocked(); err != nil {
			b.cur = prev
			next.zero()
			b.mu.Unlock()
			return AccountRoomKeyProvision{}, err
		}
		if prev != nil {
			prev.zero()
		}
	}
	b.mu.Unlock()

	if multiMember {
		d.syncAccountRoomKey(ctx)
		b.mu.Lock()
		stillFresh := b.allPeersFreshLocked(v, d.nodeID, d.now())
		b.mu.Unlock()
		if !stillFresh {
			return AccountRoomKeyProvision{}, ErrRevocationSyncRequired
		}
		if caller != "" && d.roomKeys.isPhoneRevoked(caller) {
			return AccountRoomKeyProvision{}, ErrPhoneRevoked
		}
	}
	d.reconcileAccountRoomPublisher()
	return d.buildRoomKeyProvision(acctID, meshID, v)
}

func (d *Daemon) buildRoomKeyProvision(acctID, meshID string, v *mesh.View) (AccountRoomKeyProvision, error) {
	b := d.roomKeys
	b.mu.Lock()
	if b.cur == nil || b.cur.AccountID != acctID || b.cur.MeshID != meshID || len(b.cur.Key) != accountRoomKeyLen {
		b.mu.Unlock()
		return AccountRoomKeyProvision{}, errors.New("account room key not initialized")
	}
	keyB64 := ident.B64.EncodeToString(b.cur.Key)
	epoch := b.cur.Epoch
	b.mu.Unlock()

	channel := "release"
	if state.Channel == "dev" {
		channel = "dev"
	}
	relayURLs := relays.Allowed(d.relays())
	if len(relayURLs) == 0 {
		relayURLs = d.relays()
	}
	members := make([]AccountRoomMember, 0)
	if v != nil {
		for _, m := range v.SortedMembers() {
			members = append(members, AccountRoomMember{
				NodeID:   m.NodeID,
				NoisePub: m.NoisePub,
				Name:     m.Name,
			})
		}
	}
	return AccountRoomKeyProvision{
		AccountID: acctID,
		MeshID:    meshID,
		Epoch:     epoch,
		RoomKey:   keyB64,
		RelayURLs: relayURLs,
		Channel:   channel,
		NodeID:    d.nodeID,
		Members:   members,
	}, nil
}

// reconcileAccountRoomPublisher keeps this desktop's encrypted presence published in the
// channel+epoch-isolated account room while signed in and bound, and tears it down otherwise.
func (d *Daemon) reconcileAccountRoomPublisher() {
	if d.roomKeys == nil {
		return
	}
	acctID, meshID, v, ok := d.activeAccountAndMesh()
	if !ok {
		d.roomKeys.stopPublisher()
		return
	}
	ent := d.entitlementToken()
	if ent == "" || EntitlementRefusesRelay(ent) {
		d.roomKeys.stopPublisher()
		return
	}
	relayURLs := d.relays()
	if len(relayURLs) == 0 {
		d.roomKeys.stopPublisher()
		return
	}
	relayURL := relayURLs[0]

	b := d.roomKeys
	b.mu.Lock()
	if b.cur == nil || b.cur.AccountID != acctID || b.cur.MeshID != meshID || len(b.cur.Key) != accountRoomKeyLen {
		b.mu.Unlock()
		return
	}
	epoch := b.cur.Epoch
	keyCopy := slices.Clone(b.cur.Key)
	b.mu.Unlock()
	defer zeroSecretBytes(keyCopy)

	b.pubMu.Lock()
	if b.pubSub != nil && b.pubAccountID == acctID && b.pubEpoch == epoch && b.pubRelayURL == relayURL {
		b.pubMu.Unlock()
		return
	}
	oldSub := b.pubSub
	b.pubSub = nil
	b.pubMu.Unlock()
	if oldSub != nil {
		oldSub.Stop()
	}

	channel := "release"
	if state.Channel == "dev" {
		channel = "dev"
	}
	selfName := d.nodeID
	if self, found := v.Members[d.nodeID]; found && self.Name != "" {
		selfName = self.Name
	}
	metaRelays := relays.Allowed(relayURLs)
	if len(metaRelays) == 0 {
		metaRelays = relayURLs
	}
	if len(metaRelays) > 4 {
		metaRelays = metaRelays[:4]
	}
	metaRaw, _ := json.Marshal(map[string]any{
		"v":        1,
		"channel":  channel,
		"meshId":   meshID,
		"noisePub": ident.B64.EncodeToString(d.id.NoisePub),
		"relays":   metaRelays,
	})
	pub, err := accountroom.StartPublisher(d.id, acctID, keyCopy, int64(epoch), relayURL, ent, d.nodeID, selfName, string(metaRaw))
	if err != nil {
		return
	}

	b.pubMu.Lock()
	b.pubSub = pub
	b.pubAccountID = acctID
	b.pubEpoch = epoch
	b.pubRelayURL = relayURL
	b.pubMu.Unlock()
}
