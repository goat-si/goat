package relayserver

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"errors"
	"net/http"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// AccountRoomChallengePrefix domain-separates account room auth signatures.
	AccountRoomChallengePrefix = "pen-account-room-v1"
	accountRoomAnswerLen       = ed25519.PublicKeySize + ed25519.SignatureSize + 32
	accountRoomMessageMax      = 64 << 10
	maxAccountRoomPeers        = 256
	maxAccountRoomSnapshots    = 256
	// accountRoomPeerQueue is strictly larger than maxAccountRoomSnapshots so replaying all
	// cached snapshots on join can never overflow and kick a fresh joiner.
	accountRoomPeerQueue = 512
)

var accountRoomRoute = regexp.MustCompile(`^/v1/account-room/([^/]+)$`)

// AccountRoomChallengeMessage builds the exact byte string signed by a peer joining an account room.
func AccountRoomChallengeMessage(relayOrigin, accountID string, challenge []byte) []byte {
	m := make([]byte, 0, len(AccountRoomChallengePrefix)+len(relayOrigin)+1+len(accountID)+1+len(challenge))
	m = append(m, AccountRoomChallengePrefix...)
	m = append(m, relayOrigin...)
	m = append(m, 0)
	m = append(m, accountID...)
	m = append(m, 0)
	return append(m, challenge...)
}

// acctRoomKey scopes every account room by (accountID, roomTag) so a first joiner with a bogus tag
// cannot squat on or lock out legitimate devices presenting the real roster-derived roomTag.
type acctRoomKey struct {
	accountID string
	roomTag   string
}

type acctCachedFrame struct {
	publisher *acctPeer
	data      []byte
}

type acctRoom struct {
	mu    sync.Mutex
	key   acctRoomKey
	peers map[*acctPeer]struct{}
	// latest caches the most recent encrypted frame per publisher signPub (raw 32-byte string key),
	// tagged with the owning peer so disconnect removes stale frames cleanly.
	latest    map[string]acctCachedFrame
	published map[*acctPeer]map[string]struct{}
}

type acctPeer struct {
	ws        *websocket.Conn
	pubKey    string
	ent       *Entitlement
	budget    *budget
	acct      *account
	quota     *quotaAccount
	mu        sync.Mutex
	closed    bool
	closeCode uint16
	out       chan acctOutMsg
	closeCh   chan struct{}
	once      sync.Once
}

type acctOutMsg struct {
	typ  websocket.MessageType
	data []byte
	cost int
}

func (p *acctPeer) send(typ websocket.MessageType, data []byte) bool {
	buf := own(data, 0)
	c := cap(buf) + itemOverhead
	if !p.budget.try(c) {
		return false
	}
	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		p.budget.release(c)
		return false
	}
	select {
	case p.out <- acctOutMsg{typ: typ, data: buf, cost: c}:
		p.mu.Unlock()
		return true
	default:
		p.mu.Unlock()
		p.budget.release(c)
		return false
	}
}

func (p *acctPeer) closeNow() {
	p.once.Do(func() {
		p.mu.Lock()
		p.closed = true
		p.mu.Unlock()
		close(p.closeCh)
	})
	p.ws.CloseNow()
}

func (p *acctPeer) closeWith(code uint16) {
	p.once.Do(func() {
		p.mu.Lock()
		p.closed = true
		p.closeCode = code
		p.mu.Unlock()
		close(p.closeCh)
	})
}

func (p *acctPeer) drainBudget() {
	for {
		select {
		case msg := <-p.out:
			p.budget.release(msg.cost)
		default:
			return
		}
	}
}

func (s *Server) serveAccountRoom(w http.ResponseWriter, r *http.Request, accountID string) {
	if !ValidAccountID(accountID) {
		http.Error(w, "bad account id", http.StatusBadRequest)
		return
	}
	ent, status, msg := s.checkAccountRoomEntitlement(r, accountID)
	if status != 0 {
		http.Error(w, msg, status)
		return
	}
	if !strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
		http.Error(w, "websocket upgrade required", http.StatusUpgradeRequired)
		return
	}
	k := &sock{srv: s, nodeID: accountID, ip: s.clientSourceKey(r), ent: ent}
	ok, _ := s.reserve(k, false)
	if !ok {
		http.Error(w, "too many sockets", http.StatusTooManyRequests)
		return
	}
	defer s.handlers.Done()
	defer s.unreserve(k)

	ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{
		CompressionMode:    websocket.CompressionDisabled,
		InsecureSkipVerify: true,
	})
	if err != nil {
		return
	}
	ws.SetReadLimit(accountRoomMessageMax + 64)

	origin := s.requestOrigin(r)

	// Send 32-byte challenge and require 128-byte signed response within AuthTimeout.
	challenge := make([]byte, challengeLen)
	if _, err := rand.Read(challenge); err != nil {
		ws.CloseNow()
		return
	}
	authCtx, authCancel := context.WithTimeout(r.Context(), s.Limits.AuthTimeout)
	if err := ws.Write(authCtx, websocket.MessageBinary, challenge); err != nil {
		authCancel()
		ws.CloseNow()
		return
	}
	typ, ans, err := ws.Read(authCtx)
	authCancel()
	if err != nil || typ != websocket.MessageBinary || len(ans) != accountRoomAnswerLen {
		ws.Close(websocket.StatusCode(wire.CodeRelayAuth), "")
		return
	}
	signPub := ed25519.PublicKey(ans[:ed25519.PublicKeySize])
	sig := ans[ed25519.PublicKeySize : ed25519.PublicKeySize+ed25519.SignatureSize]
	roomTag := append([]byte(nil), ans[ed25519.PublicKeySize+ed25519.SignatureSize:]...)
	if !ed25519.Verify(signPub, AccountRoomChallengeMessage(origin, accountID, challenge), sig) {
		ws.Close(websocket.StatusCode(wire.CodeRelayAuth), "")
		return
	}
	if ent != nil && ent.NodeID != "" && ident.NodeID(signPub) != ent.NodeID {
		ws.Close(websocket.StatusCode(wire.CodeRelayAuth), "entitlement node mismatch")
		return
	}

	// Attach account meter so forwarded presence bytes are charged against the account's allowance/cap.
	var acct *account
	billingKey := accountBillingKey(accountID)
	if s.metering() || (ent != nil && ent.CapBytes > 0) {
		s.mu.Lock()
		acct = s.accountLocked(billingKey, nil)
		s.mu.Unlock()
		if acct != nil {
			acct.applyEntitlement(ent, s.traffic.clock(), s.Meter)
			defer func() {
				s.mu.Lock()
				s.dropAccountLocked(billingKey, nil, acct)
				s.mu.Unlock()
			}()
		}
	}

	// Attach account quota bucket so account-room broadcasts are rate-shaped (FramesPerSec/BytesPerSec),
	// preventing unmetered ultra accounts from flooding presence frames unshaped.
	var qa *quotaAccount
	if s.quotaEnabled() || (ent != nil && ent.EffectiveRateBytesPerSec() > 0) {
		s.mu.Lock()
		qa = s.acquireQuotaKeyLocked(billingKey)
		s.mu.Unlock()
		if qa != nil {
			qa.applyEntitlement(ent, s.traffic.clock(), s.Quota)
			defer func() {
				s.mu.Lock()
				s.releaseQuotaLocked(qa)
				s.mu.Unlock()
			}()
		}
	}

	peer := &acctPeer{
		ws:      ws,
		pubKey:  string(signPub),
		ent:     ent,
		budget:  k.budget,
		acct:    acct,
		quota:   qa,
		out:     make(chan acctOutMsg, accountRoomPeerQueue),
		closeCh: make(chan struct{}),
	}

	// Enforce entitlement expiration live on long-lived account-room sockets.
	var expiryTimer *time.Timer
	if ent != nil && ent.ExpiresAt > 0 {
		skew := DefaultEntitlementSkew
		if s.Entitlements != nil {
			skew = s.Entitlements.skew()
		}
		rem := time.Unix(ent.ExpiresAt, 0).Add(skew).Sub(s.entitlementNow())
		if rem <= 0 {
			ws.Close(websocket.StatusCode(wire.CodeRelayAuth), "")
			return
		}
		expiryTimer = time.AfterFunc(rem, func() {
			peer.closeWith(wire.CodeRelayAuth)
		})
		defer expiryTimer.Stop()
	}

	key := acctRoomKey{accountID: accountID, roomTag: string(roomTag)}
	rm, snapshots, ok, code := s.joinAccountRoom(key, peer)
	if !ok {
		ws.Close(websocket.StatusCode(code), "")
		return
	}
	defer func() {
		peer.closeNow()
		s.leaveAccountRoom(rm, peer)
	}()
	// Re-check revocation after joining rm.peers so a concurrent RevokeEntitlement cannot slip between upgrade and join.
	if ent != nil && s.Entitlements != nil && s.Entitlements.isRevokedAt(ent, s.entitlementNow()) {
		ws.Close(websocket.StatusCode(wire.CodeRelayAuth), "")
		return
	}

	// Writer goroutine with WriteTimeout; releases every queued item's budget after write or on exit.
	writerDone := make(chan struct{})
	go func() {
		defer close(writerDone)
		defer peer.drainBudget()
		for {
			select {
			case msg := <-peer.out:
				wctx, cancel := context.WithTimeout(context.Background(), s.Limits.WriteTimeout)
				err := ws.Write(wctx, msg.typ, msg.data)
				cancel()
				peer.budget.release(msg.cost)
				if err != nil {
					peer.closeNow()
					return
				}
			case <-peer.closeCh:
				peer.mu.Lock()
				code := peer.closeCode
				peer.mu.Unlock()
				if code != 0 {
					_ = ws.Close(websocket.StatusCode(code), "")
				}
				return
			}
		}
	}()
	defer func() {
		peer.mu.Lock()
		graceful := peer.closeCode != 0
		peer.mu.Unlock()
		if !graceful {
			peer.closeNow()
		}
		<-writerDone
		peer.closeNow()
	}()

	// Replay cached encrypted presence frames to the new subscriber.
	for _, snap := range snapshots {
		if !s.chargeAccountRoom(peer, len(snap)) {
			peer.closeWith(wire.CodeOverCap)
			return
		}
		if !peer.send(websocket.MessageBinary, snap) {
			peer.closeWith(wire.CodeTimeout)
			return
		}
	}

	// Read loop: forward encrypted presence frames and answer keepalive pings.
	for {
		rctx, cancel := context.WithTimeout(context.Background(), s.Limits.IdleTimeout)
		mtyp, data, err := ws.Read(rctx)
		cancel()
		if err != nil {
			return
		}
		if mtyp == websocket.MessageText {
			if string(data) == "ping" {
				if !peer.send(websocket.MessageText, []byte("pong")) {
					return
				}
				continue
			}
			peer.closeWith(CodeUnsupported)
			return
		}
		if len(data) == 0 || len(data) > accountRoomMessageMax {
			peer.closeWith(CodeTooBig)
			return
		}
		if code := s.broadcastAccountRoom(rm, peer, data); code != 0 {
			peer.closeWith(code)
			return
		}
	}
}

func (s *Server) checkAccountRoomEntitlement(r *http.Request, accountID string) (*Entitlement, int, string) {
	if s.Entitlements == nil {
		return nil, http.StatusForbidden, "relay entitlement verifier not configured"
	}
	token := extractEntitlementToken(r)
	if token == "" {
		return nil, http.StatusForbidden, "relay entitlement required"
	}
	ent, err := s.verifyEntitlementToken(r, token)
	if err != nil {
		if errors.Is(err, ErrEntitlementRevoked) {
			return nil, http.StatusForbidden, "relay entitlement revoked"
		}
		return nil, http.StatusForbidden, "invalid relay entitlement"
	}
	if !ent.CanRelay() {
		return nil, http.StatusForbidden, "relay disabled for entitlement"
	}
	if !ent.AllowsScope("relay", "account_room", "account-room", "relay:account_room") {
		return nil, http.StatusForbidden, "entitlement scope denied"
	}
	if ent.AccountID != accountID {
		return nil, http.StatusForbidden, "entitlement account mismatch"
	}
	return ent, 0, ""
}

func (s *Server) chargeAccountRoom(p *acctPeer, n int) bool {
	if p.acct == nil || n <= 0 {
		return true
	}
	now := s.traffic.clock()
	if !p.acct.fits(now, uint64(n), true, s.Meter) {
		s.overCapSiblings(p.acct, nil)
		return false
	}
	reached, _ := p.acct.charge(now, uint64(n), true, false, s.Meter)
	if !s.meterDirty.Load() {
		s.meterDirty.Store(true)
	}
	if reached {
		s.overCapSiblings(p.acct, nil)
	}
	return true
}

func (s *Server) joinAccountRoom(key acctRoomKey, peer *acctPeer) (*acctRoom, [][]byte, bool, uint16) {
	s.acctMu.Lock()
	if s.acctClosing {
		s.acctMu.Unlock()
		return nil, nil, false, uint16(websocket.StatusGoingAway)
	}
	if s.acctRooms == nil {
		s.acctRooms = map[acctRoomKey]*acctRoom{}
	}
	rm := s.acctRooms[key]
	if rm == nil {
		rm = &acctRoom{
			key:       key,
			peers:     map[*acctPeer]struct{}{},
			latest:    map[string]acctCachedFrame{},
			published: map[*acctPeer]map[string]struct{}{},
		}
		s.acctRooms[key] = rm
	}
	rm.mu.Lock()
	s.acctMu.Unlock()
	defer rm.mu.Unlock()

	if len(rm.peers) >= maxAccountRoomPeers {
		return nil, nil, false, wire.CodeCaps
	}
	if peer.ent != nil && s.Entitlements != nil && s.Entitlements.isRevokedAt(peer.ent, s.entitlementNow()) {
		return nil, nil, false, wire.CodeRelayAuth
	}
	rm.peers[peer] = struct{}{}
	snaps := make([][]byte, 0, len(rm.latest))
	for _, f := range rm.latest {
		snaps = append(snaps, append([]byte(nil), f.data...))
	}
	return rm, snaps, true, 0
}

func (s *Server) leaveAccountRoom(rm *acctRoom, peer *acctPeer) {
	s.acctMu.Lock()
	defer s.acctMu.Unlock()
	rm.mu.Lock()
	delete(rm.peers, peer)
	if keys := rm.published[peer]; len(keys) > 0 {
		for k := range keys {
			if cur, ok := rm.latest[k]; ok && cur.publisher == peer {
				delete(rm.latest, k)
			}
		}
		delete(rm.published, peer)
	}
	empty := len(rm.peers) == 0
	rm.mu.Unlock()
	if empty && s.acctRooms[rm.key] == rm {
		delete(s.acctRooms, rm.key)
	}
}

func (s *Server) broadcastAccountRoom(rm *acctRoom, sender *acctPeer, data []byte) uint16 {
	if sender.quota != nil && !sender.quota.allowFrame(s.traffic.clock(), len(data), s.Quota) {
		return wire.CodeCaps
	}
	rm.mu.Lock()
	if len(rm.latest) < maxAccountRoomSnapshots || rm.latest[sender.pubKey].data != nil {
		if prev, ok := rm.latest[sender.pubKey]; ok && prev.publisher != nil && prev.publisher != sender {
			if prevKeys := rm.published[prev.publisher]; prevKeys != nil {
				delete(prevKeys, sender.pubKey)
			}
		}
		rm.latest[sender.pubKey] = acctCachedFrame{
			publisher: sender,
			data:      append([]byte(nil), data...),
		}
		if rm.published[sender] == nil {
			rm.published[sender] = map[string]struct{}{}
		}
		rm.published[sender][sender.pubKey] = struct{}{}
	}
	targets := make([]*acctPeer, 0, len(rm.peers))
	for p := range rm.peers {
		if p != sender {
			targets = append(targets, p)
		}
	}
	rm.mu.Unlock()

	chargeBytes := len(data) * max(1, len(targets))
	if !s.chargeAccountRoom(sender, chargeBytes) {
		return wire.CodeOverCap
	}
	for _, p := range targets {
		if !p.send(websocket.MessageBinary, data) {
			p.closeNow()
		}
	}
	return 0
}

func (s *Server) kickAccountRoomEntitlements(match func(*Entitlement) bool) int {
	s.acctMu.Lock()
	var peers []*acctPeer
	for _, rm := range s.acctRooms {
		rm.mu.Lock()
		for p := range rm.peers {
			if p.ent != nil && match(p.ent) {
				peers = append(peers, p)
			}
		}
		rm.mu.Unlock()
	}
	s.acctMu.Unlock()
	for _, p := range peers {
		p.closeWith(wire.CodeRelayAuth)
	}
	return len(peers)
}

func (s *Server) closeAccountRooms() {
	s.acctMu.Lock()
	s.acctClosing = true
	var peers []*acctPeer
	for _, rm := range s.acctRooms {
		rm.mu.Lock()
		for p := range rm.peers {
			peers = append(peers, p)
		}
		rm.mu.Unlock()
	}
	s.acctMu.Unlock()
	for _, p := range peers {
		p.closeNow()
	}
}
