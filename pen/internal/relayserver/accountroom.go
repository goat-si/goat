package relayserver

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"net/http"
	"regexp"
	"strings"
	"sync"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// AccountRoomChallengePrefix domain-separates account room auth signatures.
	AccountRoomChallengePrefix = "pen-account-room-v1"
	accountRoomAnswerLen       = ed25519.PublicKeySize + ed25519.SignatureSize + 32
	accountRoomMessageMax      = 64 << 10
	maxAccountRoomPeers        = 64
	maxAccountRoomSnapshots    = 64
	accountRoomPeerQueue       = 32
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

type acctRoom struct {
	mu      sync.Mutex
	roomTag []byte
	peers   map[*acctPeer]struct{}
	// latest caches the most recent encrypted frame per publisher signPub (hex/raw string key).
	latest map[string][]byte
}

type acctPeer struct {
	ws      *websocket.Conn
	pubKey  string
	out     chan acctOutMsg
	closeCh chan struct{}
	once    sync.Once
}

type acctOutMsg struct {
	typ  websocket.MessageType
	data []byte
}

func (p *acctPeer) send(typ websocket.MessageType, data []byte) bool {
	select {
	case p.out <- acctOutMsg{typ: typ, data: append([]byte(nil), data...)}:
		return true
	default:
		return false
	}
}

func (p *acctPeer) closeNow() {
	p.once.Do(func() {
		close(p.closeCh)
		p.ws.CloseNow()
	})
}

func (s *Server) serveAccountRoom(w http.ResponseWriter, r *http.Request, accountID string) {
	if !ValidAccountID(accountID) {
		http.Error(w, "bad account id", http.StatusBadRequest)
		return
	}
	if status, msg := s.checkAccountRoomEntitlement(r, accountID); status != 0 {
		http.Error(w, msg, status)
		return
	}
	if !strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
		http.Error(w, "websocket upgrade required", http.StatusUpgradeRequired)
		return
	}
	s.mu.Lock()
	if s.closing || s.total >= orDefault(s.MaxSockets, DefaultMaxSockets) {
		s.mu.Unlock()
		http.Error(w, "too many sockets", http.StatusTooManyRequests)
		return
	}
	s.handlers.Add(1)
	s.total++
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		s.total--
		s.mu.Unlock()
		s.handlers.Done()
	}()

	ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{
		CompressionMode:    websocket.CompressionDisabled,
		InsecureSkipVerify: true,
	})
	if err != nil {
		return
	}
	ws.SetReadLimit(accountRoomMessageMax + 64)

	origin := s.PublicOrigin
	if origin == "" {
		scheme := "ws"
		if r.TLS != nil {
			scheme = "wss"
		}
		origin, _ = wire.RelayOrigin(scheme + "://" + r.Host)
	}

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

	peer := &acctPeer{
		ws:      ws,
		pubKey:  string(signPub),
		out:     make(chan acctOutMsg, accountRoomPeerQueue),
		closeCh: make(chan struct{}),
	}

	rm, snapshots, ok, code := s.joinAccountRoom(accountID, roomTag, peer)
	if !ok {
		ws.Close(websocket.StatusCode(code), "")
		return
	}
	defer func() {
		peer.closeNow()
		s.leaveAccountRoom(accountID, rm, peer)
	}()

	// Writer goroutine with WriteTimeout.
	writerDone := make(chan struct{})
	go func() {
		defer close(writerDone)
		for {
			select {
			case msg := <-peer.out:
				wctx, cancel := context.WithTimeout(context.Background(), s.Limits.WriteTimeout)
				err := ws.Write(wctx, msg.typ, msg.data)
				cancel()
				if err != nil {
					peer.closeNow()
					return
				}
			case <-peer.closeCh:
				return
			}
		}
	}()
	defer func() {
		peer.closeNow()
		<-writerDone
	}()

	// Replay cached encrypted presence frames to the new subscriber.
	for _, snap := range snapshots {
		if !peer.send(websocket.MessageBinary, snap) {
			ws.Close(websocket.StatusCode(wire.CodeTimeout), "")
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
			ws.Close(websocket.StatusCode(CodeUnsupported), "")
			return
		}
		if len(data) == 0 || len(data) > accountRoomMessageMax {
			ws.Close(websocket.StatusCode(CodeTooBig), "")
			return
		}
		s.broadcastAccountRoom(rm, peer, data)
	}
}

func (s *Server) checkAccountRoomEntitlement(r *http.Request, accountID string) (int, string) {
	token := extractEntitlementToken(r)
	if token == "" {
		if s.entitlementRequired() {
			return http.StatusForbidden, "relay entitlement required"
		}
		return 0, ""
	}
	if s.Entitlements == nil {
		return http.StatusForbidden, "relay entitlement verifier not configured"
	}
	ent, err := s.verifyEntitlementToken(token)
	if err != nil {
		return http.StatusForbidden, "invalid relay entitlement"
	}
	if !ent.CanRelay() {
		return http.StatusForbidden, "relay disabled for entitlement"
	}
	if ent.AccountID != accountID {
		return http.StatusForbidden, "entitlement account mismatch"
	}
	return 0, ""
}

func (s *Server) joinAccountRoom(accountID string, roomTag []byte, peer *acctPeer) (*acctRoom, [][]byte, bool, uint16) {
	s.acctMu.Lock()
	if s.acctClosing {
		s.acctMu.Unlock()
		return nil, nil, false, uint16(websocket.StatusGoingAway)
	}
	if s.acctRooms == nil {
		s.acctRooms = map[string]*acctRoom{}
	}
	rm := s.acctRooms[accountID]
	if rm == nil {
		rm = &acctRoom{
			roomTag: roomTag,
			peers:   map[*acctPeer]struct{}{},
			latest:  map[string][]byte{},
		}
		s.acctRooms[accountID] = rm
	}
	rm.mu.Lock()
	s.acctMu.Unlock()
	defer rm.mu.Unlock()

	if len(rm.peers) >= maxAccountRoomPeers {
		return nil, nil, false, wire.CodeCaps
	}
	if len(rm.roomTag) > 0 && !bytes.Equal(rm.roomTag, roomTag) {
		return nil, nil, false, wire.CodeRelayAuth
	}
	if len(rm.roomTag) == 0 {
		rm.roomTag = roomTag
	}
	rm.peers[peer] = struct{}{}
	snaps := make([][]byte, 0, len(rm.latest))
	for _, b := range rm.latest {
		snaps = append(snaps, append([]byte(nil), b...))
	}
	return rm, snaps, true, 0
}

func (s *Server) leaveAccountRoom(accountID string, rm *acctRoom, peer *acctPeer) {
	s.acctMu.Lock()
	defer s.acctMu.Unlock()
	rm.mu.Lock()
	delete(rm.peers, peer)
	empty := len(rm.peers) == 0
	rm.mu.Unlock()
	if empty && s.acctRooms[accountID] == rm {
		delete(s.acctRooms, accountID)
	}
}

func (s *Server) broadcastAccountRoom(rm *acctRoom, sender *acctPeer, data []byte) {
	rm.mu.Lock()
	if len(rm.latest) < maxAccountRoomSnapshots || rm.latest[sender.pubKey] != nil {
		rm.latest[sender.pubKey] = append([]byte(nil), data...)
	}
	targets := make([]*acctPeer, 0, len(rm.peers))
	for p := range rm.peers {
		if p != sender {
			targets = append(targets, p)
		}
	}
	rm.mu.Unlock()
	for _, p := range targets {
		if !p.send(websocket.MessageBinary, data) {
			p.closeNow()
		}
	}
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
