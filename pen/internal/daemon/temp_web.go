package daemon

import (
	"context"
	"crypto/subtle"
	"errors"
	"maps"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	tempWebRevocationsFile = "temp-web-revocations.json"

	tempWebMinTTLMs      = uint64(time.Hour / time.Millisecond)          // 1h
	tempWebMaxTTLMs      = uint64((4 * time.Hour) / time.Millisecond)    // 4h
	tempWebMinIdleMs     = uint64((5 * time.Minute) / time.Millisecond)  // 5m
	tempWebMaxIdleMs     = uint64((30 * time.Minute) / time.Millisecond) // 30m
	tempWebInitialPastMs = int64(60_000)                                 // issuedAtMs - 60s
	tempWebInitialFwdMs  = int64(120_000)                                // issuedAtMs + 120s
	tempWebPruneGraceMs  = uint64(120_000)                               // prune after expiresAtMs + 120s
	tempWebMaxActive     = 64
)

// TempWebSession describes an active ephemeral temporary web session admitted to this Pen daemon.
type TempWebSession struct {
	SessionID       string `json:"sessionId"`
	GrantID         string `json:"grantId"`
	AccountID       string `json:"accountId"`
	MeshID          string `json:"meshId"`
	Origin          string `json:"origin"`
	WebNoisePub     string `json:"webNoisePub"`
	ApproverPhoneID string `json:"approverPhoneId"`
	BrowserLabel    string `json:"browserLabel,omitempty"`
	IPRegion        string `json:"ipRegion,omitempty"`
	IssuedAtMs      uint64 `json:"issuedAtMs"`
	ExpiresAtMs     uint64 `json:"expiresAtMs"`
	IdleTimeoutMs   uint64 `json:"idleTimeoutMs"`
	LastActiveAtMs  uint64 `json:"lastActiveAtMs"`
}

// TempWebListResult is returned by control op temp_web.list.
type TempWebListResult struct {
	Sessions []TempWebSession `json:"sessions"`
}

// TempWebRevokeResult is returned by control op temp_web.revoke.
type TempWebRevokeResult struct {
	OK      bool `json:"ok"`
	Revoked int  `json:"revoked"`
	Closed  int  `json:"closed"`
}

type tempWebPersistFile struct {
	RevokedSessions map[string]uint64 `json:"revokedSessions,omitempty"`
	RevokedGrants   map[string]uint64 `json:"revokedGrants,omitempty"`
	ConsumedNonces  map[string]uint64 `json:"consumedNonces,omitempty"`
	ConsumedGrants  map[string]uint64 `json:"consumedGrants,omitempty"`
}

// tempWebBook tracks live ephemeral web sessions and durable 0600 revocations/replay guards in
// <data_dir>/pen/temp-web-revocations.json.
// Lock order: admitMu -> acctSave -> meshMu -> d.mu -> serviceBook.mu -> tempWeb.mu.
type tempWebBook struct {
	mu              sync.Mutex
	st              *state.Store
	broken          bool
	active          map[string]*TempWebSession
	revokedSessions map[string]uint64
	revokedGrants   map[string]uint64
	consumedNonces  map[string]uint64
	consumedGrants  map[string]uint64
}

func loadTempWebBook(st *state.Store, logf func(string, ...any)) *tempWebBook {
	b := &tempWebBook{
		st:              st,
		active:          map[string]*TempWebSession{},
		revokedSessions: map[string]uint64{},
		revokedGrants:   map[string]uint64{},
		consumedNonces:  map[string]uint64{},
		consumedGrants:  map[string]uint64{},
	}
	if st == nil {
		return b
	}
	var disk tempWebPersistFile
	ok, err := st.ReadJSON(tempWebRevocationsFile, &disk)
	if err != nil {
		if logf != nil {
			logf("%s: unreadable, refusing temp web admissions until cleared: %v", tempWebRevocationsFile, err)
		}
		b.broken = true
		return b
	}
	if !ok {
		return b
	}
	for k, v := range disk.RevokedSessions {
		b.revokedSessions[k] = v
	}
	for k, v := range disk.RevokedGrants {
		b.revokedGrants[k] = v
	}
	for k, v := range disk.ConsumedNonces {
		b.consumedNonces[k] = v
	}
	for k, v := range disk.ConsumedGrants {
		b.consumedGrants[k] = v
	}
	return b
}

func (b *tempWebBook) pruneLocked(nowMs uint64) bool {
	changed := false
	pruneMap := func(m map[string]uint64) {
		for k, exp := range m {
			if nowMs > exp && nowMs-exp > tempWebPruneGraceMs {
				delete(m, k)
				changed = true
			}
		}
	}
	pruneMap(b.revokedSessions)
	pruneMap(b.revokedGrants)
	pruneMap(b.consumedNonces)
	pruneMap(b.consumedGrants)

	for id, s := range b.active {
		if tempWebSessionExpired(s, nowMs) {
			delete(b.active, id)
		}
	}
	return changed
}

func tempWebSessionExpired(s *TempWebSession, nowMs uint64) bool {
	if s == nil {
		return true
	}
	if nowMs >= s.ExpiresAtMs {
		return true
	}
	if nowMs >= s.LastActiveAtMs && (nowMs-s.LastActiveAtMs) >= s.IdleTimeoutMs {
		return true
	}
	return false
}

func (b *tempWebBook) saveLocked() error {
	if b.st == nil {
		return nil
	}
	unlock, err := b.st.Lock()
	if err != nil {
		return err
	}
	defer unlock()
	f := tempWebPersistFile{
		RevokedSessions: maps.Clone(b.revokedSessions),
		RevokedGrants:   maps.Clone(b.revokedGrants),
		ConsumedNonces:  maps.Clone(b.consumedNonces),
		ConsumedGrants:  maps.Clone(b.consumedGrants),
	}
	return b.st.WriteJSON(tempWebRevocationsFile, f, 0o600)
}

func sanitizeTempWebLabel(s string, maxLen int) string {
	var out strings.Builder
	for _, r := range strings.TrimSpace(s) {
		if unicode.IsControl(r) {
			continue
		}
		out.WriteRune(r)
		if out.Len() >= maxLen {
			break
		}
	}
	return strings.TrimSpace(out.String())
}

func (d *Daemon) allowLoopbackTempWebOrigin() bool {
	return d.opt.AllowLoopbackTempWebOrigin || state.Channel == "dev"
}

// admitTempWeb enforces every C4 TempWebGrantV1 admission invariant:
//   - v == 1, scope == "temporary_web_session", targetNodeId == self, meshId & accountId match bound mesh
//   - webNoisePub matches remoteStatic in constant time, key is not a member or revoked member
//   - expiresAtMs - issuedAtMs in [1h, 4h], idleTimeoutMs in [5m, 30m], now < expiresAtMs
//   - approverPhoneId listed in reg.clients with pinned signPub, not revoked in roomKeys
//   - Ed25519 signature verifies over canonical TempWebGrantV1Transcript against pinned signPub
//   - unambiguous initial-use ([-60s, +120s] freshness + durable single-use nonce/grantId) vs
//     same-session reconnect (already active in memory with exact constant-time field match, within
//     absolute + idle TTL, refused after daemon restart)
func (d *Daemon) admitTempWeb(remote []byte, g *login.TempWebGrantV1) (TempWebSession, bool) {
	if g == nil || d.isAccountDeleting() || d.tempWeb == nil {
		return TempWebSession{}, false
	}
	if g.V != 1 || g.Scope != login.TempWebScope || g.TargetNodeID != d.nodeID {
		return TempWebSession{}, false
	}
	if !validTempWebID(g.GrantID) || !validTempWebID(g.SessionID) || !validTempWebID(g.Nonce) {
		return TempWebSession{}, false
	}
	if !validID(g.ApproverPhoneID) || !login.ValidTempWebOrigin(g.Origin, d.allowLoopbackTempWebOrigin()) {
		return TempWebSession{}, false
	}
	remoteKey := ident.B64.EncodeToString(remote)
	if len(g.WebNoisePub) != len(remoteKey) || subtle.ConstantTimeCompare([]byte(g.WebNoisePub), []byte(remoteKey)) != 1 {
		return TempWebSession{}, false
	}
	if _, ok := decodeKey32(g.WebSignPub); !ok {
		return TempWebSession{}, false
	}
	if g.ExpiresAtMs <= g.IssuedAtMs {
		return TempWebSession{}, false
	}
	ttlMs := g.ExpiresAtMs - g.IssuedAtMs
	if ttlMs < tempWebMinTTLMs || ttlMs > tempWebMaxTTLMs {
		return TempWebSession{}, false
	}
	if g.IdleTimeoutMs < tempWebMinIdleMs || g.IdleTimeoutMs > tempWebMaxIdleMs {
		return TempWebSession{}, false
	}
	now := d.now()
	nowSigned := now.UnixMilli()
	if nowSigned <= 0 {
		return TempWebSession{}, false
	}
	nowMs := uint64(nowSigned)
	if nowMs >= g.ExpiresAtMs {
		return TempWebSession{}, false
	}

	// Lock order: acctSave -> (meshMu via d.view) -> serviceBook.mu (released) -> roomKeys.mu (released) -> tempWeb.mu.
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	if d.isAccountDeleting() {
		return TempWebSession{}, false
	}
	v := d.view()
	if v == nil || v.Account == nil || v.MeshID == "" || g.MeshID != v.MeshID {
		return TempWebSession{}, false
	}
	boundAccountID := boundAccountIDFromView(v)
	if boundAccountID == "" || g.AccountID != boundAccountID {
		return TempWebSession{}, false
	}
	if memberOrRevoked(v, remoteKey) {
		return TempWebSession{}, false
	}
	if _, revokedSign := v.Revoked[g.WebSignPub]; revokedSign {
		return TempWebSession{}, false
	}

	phoneEntry, listed := d.svc.lookupClientByID(g.ApproverPhoneID)
	if !listed || phoneEntry.SignPub == "" {
		return TempWebSession{}, false
	}
	pinnedSignPub, ok := decodeKey32(phoneEntry.SignPub)
	if !ok {
		return TempWebSession{}, false
	}
	if d.roomKeys.isPhoneRevoked(boundAccountID, v.MeshID, phoneEntry.NoisePub) {
		return TempWebSession{}, false
	}
	if err := login.VerifyTempWebGrantV1Signature(g, pinnedSignPub); err != nil {
		return TempWebSession{}, false
	}

	b := d.tempWeb
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.broken {
		return TempWebSession{}, false
	}
	b.pruneLocked(nowMs)

	if _, rev := b.revokedSessions[g.SessionID]; rev {
		return TempWebSession{}, false
	}
	if _, rev := b.revokedGrants[g.GrantID]; rev {
		return TempWebSession{}, false
	}

	if active, exists := b.active[g.SessionID]; exists {
		// Same-session reconnect within live browser tab (refused after Pen restart since active is memory-only).
		if tempWebSessionExpired(active, nowMs) {
			delete(b.active, g.SessionID)
			return TempWebSession{}, false
		}
		if len(g.GrantID) != len(active.GrantID) || subtle.ConstantTimeCompare([]byte(g.GrantID), []byte(active.GrantID)) != 1 ||
			len(g.WebNoisePub) != len(active.WebNoisePub) || subtle.ConstantTimeCompare([]byte(g.WebNoisePub), []byte(active.WebNoisePub)) != 1 ||
			len(g.ApproverPhoneID) != len(active.ApproverPhoneID) || subtle.ConstantTimeCompare([]byte(g.ApproverPhoneID), []byte(active.ApproverPhoneID)) != 1 ||
			g.Origin != active.Origin || g.AccountID != active.AccountID || g.MeshID != active.MeshID ||
			g.IssuedAtMs != active.IssuedAtMs || g.ExpiresAtMs != active.ExpiresAtMs || g.IdleTimeoutMs != active.IdleTimeoutMs {
			return TempWebSession{}, false
		}
		active.LastActiveAtMs = nowMs
		return *active, true
	}

	// First admission: strict initial freshness [issuedAtMs - 60s, issuedAtMs + 120s] + single-use nonce & grantId.
	issuedSigned := int64(g.IssuedAtMs)
	if nowSigned < issuedSigned-tempWebInitialPastMs || nowSigned > issuedSigned+tempWebInitialFwdMs {
		return TempWebSession{}, false
	}
	if _, used := b.consumedNonces[g.Nonce]; used {
		return TempWebSession{}, false
	}
	if _, used := b.consumedGrants[g.GrantID]; used {
		return TempWebSession{}, false
	}
	if len(b.active) >= tempWebMaxActive {
		return TempWebSession{}, false
	}

	b.consumedNonces[g.Nonce] = g.ExpiresAtMs
	b.consumedGrants[g.GrantID] = g.ExpiresAtMs
	if err := b.saveLocked(); err != nil {
		delete(b.consumedNonces, g.Nonce)
		delete(b.consumedGrants, g.GrantID)
		return TempWebSession{}, false
	}
	sess := &TempWebSession{
		SessionID:       g.SessionID,
		GrantID:         g.GrantID,
		AccountID:       g.AccountID,
		MeshID:          g.MeshID,
		Origin:          g.Origin,
		WebNoisePub:     remoteKey,
		ApproverPhoneID: g.ApproverPhoneID,
		BrowserLabel:    sanitizeTempWebLabel(g.BrowserLabel, 96),
		IPRegion:        sanitizeTempWebLabel(g.IPRegion, 64),
		IssuedAtMs:      g.IssuedAtMs,
		ExpiresAtMs:     g.ExpiresAtMs,
		IdleTimeoutMs:   g.IdleTimeoutMs,
		LastActiveAtMs:  nowMs,
	}
	b.active[g.SessionID] = sess
	return *sess, true
}

func (b *tempWebBook) isActive(sessionID, noisePub string, now time.Time) bool {
	if b == nil {
		return false
	}
	nowMs := uint64(now.UnixMilli())
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.broken {
		return false
	}
	if _, rev := b.revokedSessions[sessionID]; rev {
		return false
	}
	s, ok := b.active[sessionID]
	if !ok {
		return false
	}
	if _, rev := b.revokedGrants[s.GrantID]; rev {
		delete(b.active, sessionID)
		return false
	}
	if tempWebSessionExpired(s, nowMs) {
		delete(b.active, sessionID)
		return false
	}
	return len(noisePub) == len(s.WebNoisePub) && subtle.ConstantTimeCompare([]byte(noisePub), []byte(s.WebNoisePub)) == 1
}

// touch advances LastActiveAtMs (never extending ExpiresAtMs) and reports whether the session is still live.
func (b *tempWebBook) touch(sessionID, noisePub string, now time.Time) bool {
	if b == nil {
		return false
	}
	nowMs := uint64(now.UnixMilli())
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.broken {
		return false
	}
	if _, rev := b.revokedSessions[sessionID]; rev {
		return false
	}
	s, ok := b.active[sessionID]
	if !ok {
		return false
	}
	if _, rev := b.revokedGrants[s.GrantID]; rev {
		delete(b.active, sessionID)
		return false
	}
	if tempWebSessionExpired(s, nowMs) {
		delete(b.active, sessionID)
		return false
	}
	if len(noisePub) != len(s.WebNoisePub) || subtle.ConstantTimeCompare([]byte(noisePub), []byte(s.WebNoisePub)) != 1 {
		return false
	}
	if nowMs > s.LastActiveAtMs {
		s.LastActiveAtMs = nowMs
	}
	return true
}

func (b *tempWebBook) nextDeadline(sessionID string) (expiresAtMs, lastActiveAtMs, idleTimeoutMs uint64, ok bool) {
	if b == nil {
		return 0, 0, 0, false
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	s, exists := b.active[sessionID]
	if !exists {
		return 0, 0, 0, false
	}
	return s.ExpiresAtMs, s.LastActiveAtMs, s.IdleTimeoutMs, true
}

// revokeAll durably tombstones every active temporary web session and clears the active map.
// Safe to call under d.acctSave (strict lock order: acctSave -> tempWeb.mu).
func (b *tempWebBook) revokeAll(now time.Time) (int, error) {
	if b == nil {
		return 0, nil
	}
	nowMs := uint64(now.UnixMilli())
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(nowMs)
	count := len(b.active)
	if count == 0 {
		return 0, nil
	}
	for id, s := range b.active {
		b.revokedSessions[id] = s.ExpiresAtMs
		if s.GrantID != "" {
			b.revokedGrants[s.GrantID] = s.ExpiresAtMs
		}
	}
	err := b.saveLocked()
	clear(b.active)
	return count, err
}

// revokeOne durably tombstones sessionID and/or grantID before removing any matching active session.
func (b *tempWebBook) revokeOne(sessionID, grantID string, now time.Time) (int, string, string, error) {
	if b == nil {
		return 0, sessionID, grantID, nil
	}
	nowMs := uint64(now.UnixMilli())
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(nowMs)
	resolvedSession := sessionID
	resolvedGrant := grantID
	expMs := nowMs + tempWebMaxTTLMs
	removed := 0

	if resolvedSession != "" {
		if s, ok := b.active[resolvedSession]; ok {
			if resolvedGrant == "" {
				resolvedGrant = s.GrantID
			}
			if s.ExpiresAtMs > expMs {
				expMs = s.ExpiresAtMs
			}
			removed++
		}
	} else if resolvedGrant != "" {
		for id, s := range b.active {
			if s.GrantID == resolvedGrant {
				resolvedSession = id
				if s.ExpiresAtMs > expMs {
					expMs = s.ExpiresAtMs
				}
				removed++
				break
			}
		}
	}
	if resolvedSession != "" {
		b.revokedSessions[resolvedSession] = expMs
	}
	if resolvedGrant != "" {
		b.revokedGrants[resolvedGrant] = expMs
	}
	if err := b.saveLocked(); err != nil {
		return 0, resolvedSession, resolvedGrant, err
	}
	if resolvedSession != "" {
		delete(b.active, resolvedSession)
	}
	if removed == 0 {
		removed = 1 // durable tombstone persisted for non-connected session/grant
	}
	return removed, resolvedSession, resolvedGrant, nil
}

// expireTempWebSessions prunes expired/idle temporary web sessions and synchronously closes their
// live Pen tunnels with 4401.
func (d *Daemon) expireTempWebSessions() {
	if d.tempWeb == nil {
		return
	}
	now := d.now()
	nowMs := uint64(now.UnixMilli())
	var expiredIDs map[string]bool

	d.tempWeb.mu.Lock()
	for id, s := range d.tempWeb.active {
		if tempWebSessionExpired(s, nowMs) {
			if expiredIDs == nil {
				expiredIDs = map[string]bool{}
			}
			expiredIDs[id] = true
			delete(d.tempWeb.active, id)
		}
	}
	if d.tempWeb.pruneLocked(nowMs) {
		_ = d.tempWeb.saveLocked()
	}
	d.tempWeb.mu.Unlock()

	if len(expiredIDs) > 0 {
		d.closeTempWebClients(func(s *TempWebSession) bool { return expiredIDs[s.SessionID] })
	}
}

// ListTempWebSessions returns all currently active, unexpired temporary web sessions.
func (d *Daemon) ListTempWebSessions() TempWebListResult {
	d.expireTempWebSessions()
	out := TempWebListResult{Sessions: []TempWebSession{}}
	if d.tempWeb == nil {
		return out
	}
	nowMs := uint64(d.now().UnixMilli())
	d.tempWeb.mu.Lock()
	for _, s := range d.tempWeb.active {
		if !tempWebSessionExpired(s, nowMs) {
			out.Sessions = append(out.Sessions, *s)
		}
	}
	d.tempWeb.mu.Unlock()
	sort.Slice(out.Sessions, func(i, j int) bool {
		if out.Sessions[i].IssuedAtMs != out.Sessions[j].IssuedAtMs {
			return out.Sessions[i].IssuedAtMs > out.Sessions[j].IssuedAtMs
		}
		return out.Sessions[i].SessionID < out.Sessions[j].SessionID
	})
	return out
}

// RevokeTempWeb persists a durable revocation tombstone for one temporary web session (or all when
// all==true) and synchronously closes all matching live Noise tunnels with 4401.
func (d *Daemon) RevokeTempWeb(sessionID, grantID string, all bool) (TempWebRevokeResult, error) {
	if d.tempWeb == nil {
		return TempWebRevokeResult{OK: true}, nil
	}
	if all {
		revoked, err := d.tempWeb.revokeAll(d.now())
		closed := d.closeTempWebClients(nil)
		if err != nil {
			return TempWebRevokeResult{Revoked: revoked, Closed: closed}, err
		}
		return TempWebRevokeResult{OK: true, Revoked: revoked, Closed: closed}, nil
	}
	sessionID = strings.TrimSpace(sessionID)
	grantID = strings.TrimSpace(grantID)
	if sessionID == "" && grantID == "" {
		return TempWebRevokeResult{}, errors.New("sessionId, grantId, or all=true is required")
	}
	if sessionID != "" && !validTempWebID(sessionID) {
		return TempWebRevokeResult{}, errors.New("invalid sessionId")
	}
	if grantID != "" && !validTempWebID(grantID) {
		return TempWebRevokeResult{}, errors.New("invalid grantId")
	}
	revoked, resolvedSession, resolvedGrant, err := d.tempWeb.revokeOne(sessionID, grantID, d.now())
	closed := d.closeTempWebClients(func(s *TempWebSession) bool {
		if resolvedSession != "" && s.SessionID == resolvedSession {
			return true
		}
		if resolvedGrant != "" && s.GrantID == resolvedGrant {
			return true
		}
		return false
	})
	if err != nil {
		return TempWebRevokeResult{Revoked: revoked, Closed: closed}, err
	}
	return TempWebRevokeResult{OK: true, Revoked: revoked, Closed: closed}, nil
}

// tempWebLink wraps liveLink to enforce non-extendable absolute TTL and idle timeout on every
// frame sent/received through a temporary web tunnel.
type tempWebLink struct {
	*liveLink
}

func (k *tempWebLink) checkAlive() error {
	if !k.d.tempWeb.touch(k.l.tempWeb.SessionID, k.l.remote, k.d.now()) {
		_ = k.Close(wire.CodeNotAdmitted)
		return errNotAdmitted
	}
	return nil
}

func (k *tempWebLink) Send(p []byte) error {
	if err := k.checkAlive(); err != nil {
		return err
	}
	return k.liveLink.Send(p)
}

func (k *tempWebLink) Recv(ctx context.Context) ([]byte, error) {
	if err := k.checkAlive(); err != nil {
		return nil, err
	}
	p, err := k.liveLink.Recv(ctx)
	if err != nil {
		return nil, err
	}
	if err := k.checkAlive(); err != nil {
		return nil, err
	}
	return p, nil
}

// watchTempWebDeadline closes l with 4401 as soon as its absolute TTL or idle timeout elapses.
func (d *Daemon) watchTempWebDeadline(ctx context.Context, l *live, done <-chan struct{}) {
	sessionID := l.tempWeb.SessionID
	for {
		expMs, lastMs, idleMs, ok := d.tempWeb.nextDeadline(sessionID)
		if !ok {
			d.closeLive(l, wire.CodeNotAdmitted)
			return
		}
		nowMs := uint64(d.now().UnixMilli())
		idleDeadline := lastMs + idleMs
		target := expMs
		if idleDeadline < target {
			target = idleDeadline
		}
		if nowMs >= target {
			d.expireTempWebSessions()
			d.closeLive(l, wire.CodeNotAdmitted)
			return
		}
		wait := time.Duration(target-nowMs) * time.Millisecond
		// Cap sleep so fake-clock tests or idle updates wake promptly if needed.
		if wait > time.Second {
			wait = time.Second
		}
		timer := time.NewTimer(wait)
		select {
		case <-done:
			timer.Stop()
			return
		case <-ctx.Done():
			timer.Stop()
			return
		case <-d.stopCh:
			timer.Stop()
			return
		case <-timer.C:
		}
	}
}
