package mobile

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"runtime"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/accountroom"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	accountRoomKeyLen            = 32
	accountRoomChallengePrefix   = "pen-account-room-v1"
	accountRoomTagPrefix         = "pen-account-room-tag-v1\x00"
	accountRoomAEADInfoPrefix    = "pen-account-room-presence-v1\x00"
	accountRoomChannelInfoPrefix = "pen-account-room-channel-v1\x00"
	accountRoomMaxPayload        = 64 << 10
	accountRoomMaxMetaBytes      = 2048
	accountRoomMinBackoff        = 250 * time.Millisecond
	accountRoomMaxBackoff        = 15 * time.Second
	accountRoomAuthTimeout       = 10 * time.Second
	accountRoomMaxEarlyFrames    = 64
	accountRoomMaxEarlyBytes     = 512 << 10
	accountRoomMaxPresence       = 512
)

var (
	accountRoomPingEvery   = 25 * time.Second
	accountRoomPongTimeout = 5 * time.Second
)

// Network state constants accepted by AccountRoomSub.UpdateNetworkState.
const (
	NetworkStateWifi       = "wifi"
	NetworkStateCellular   = "cellular"
	NetworkStateOffline    = "offline"
	NetworkStateBackground = "background"
	NetworkStateForeground = "foreground"
)

// zeroBytes explicitly zeroes b in memory and prevents dead-store elimination.
func zeroBytes(b []byte) {
	if len(b) == 0 {
		return
	}
	clear(b)
	runtime.KeepAlive(b)
}

func isASCIIAlphaNum(c byte) bool {
	return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9')
}

func validAccountID(id string) bool {
	if len(id) < 1 || len(id) > 128 || !isASCIIAlphaNum(id[0]) || strings.Contains(id, "..") {
		return false
	}
	for i := 1; i < len(id); i++ {
		c := id[i]
		ok := isASCIIAlphaNum(c) || c == '_' || c == '-' || c == '.' || c == ':'
		if !ok {
			return false
		}
	}
	return true
}

func validNetworkState(state string) bool {
	switch state {
	case NetworkStateWifi, NetworkStateCellular, NetworkStateOffline, NetworkStateBackground, NetworkStateForeground:
		return true
	default:
		return false
	}
}

func isPausedState(state string) bool {
	return state == NetworkStateOffline || state == NetworkStateBackground
}

// AccountRoomListener receives presence updates, connection state transitions, and non-fatal errors.
// All parameter types are gomobile-compatible.
type AccountRoomListener interface {
	OnPresence(snapshotJSON string)
	OnState(state string)
	OnError(message string)
}

// NodePresence describes one node's presence entry in an account room.
// All fields are gomobile-compatible.
type NodePresence struct {
	NodeID     string `json:"nodeId"`
	Name       string `json:"name,omitempty"`
	Online     bool   `json:"online"`
	LastSeenMs int64  `json:"lastSeenMs"`
	Relay      string `json:"relay,omitempty"`
	MetaJSON   string `json:"metaJson,omitempty"`
}

type presenceWireMsg struct {
	Type  string         `json:"type"` // "snapshot" or "delta"
	Nodes []NodePresence `json:"nodes"`
}

type presenceSnapshotOut struct {
	AccountID string         `json:"accountId"`
	Nodes     []NodePresence `json:"nodes"`
}

func deriveAccountRoomTag(accountID string, roomKey []byte) []byte {
	h := sha256.New()
	h.Write([]byte(accountRoomTagPrefix))
	h.Write([]byte(accountID))
	h.Write([]byte{0})
	h.Write(roomKey)
	return h.Sum(nil)
}

func deriveAccountRoomKey(accountID string, roomKey []byte) ([]byte, error) {
	return hkdf.Key(sha256.New, roomKey, []byte(accountID), accountRoomAEADInfoPrefix+accountID, 32)
}

// DeriveChannelEpochRoomKey derives a channel- and epoch-isolated 32-byte account-room key from
// baseRoomKey using HKDF-SHA256 bound to state.Proto() ("goat2-pen" vs "goat2-dev-pen") and epoch.
// This ensures dev and release builds (and revoked older epochs) never share a roomTag or AEAD key.
func DeriveChannelEpochRoomKey(accountID string, baseRoomKey []byte, epoch int64) ([]byte, error) {
	return accountroom.DeriveChannelEpochRoomKey(accountID, baseRoomKey, epoch)
}

// SubscribeChannelAccountRoom derives a channel- and epoch-isolated room key from baseRoomKey and
// subscribes to the relay's E2EE account room. Never falls back to an un-scoped room key.
func SubscribeChannelAccountRoom(id *Identity, accountID string, baseRoomKey []byte, epoch int64, relayURL, entitlement string, listener AccountRoomListener) (*AccountRoomSub, error) {
	derived, err := DeriveChannelEpochRoomKey(accountID, baseRoomKey, epoch)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(derived)
	return SubscribeAccountRoomWithEntitlement(id, accountID, derived, relayURL, entitlement, listener)
}

func accountRoomChallengeMessage(origin, accountID string, challenge []byte) []byte {
	m := make([]byte, 0, len(accountRoomChallengePrefix)+len(origin)+1+len(accountID)+1+len(challenge))
	m = append(m, accountRoomChallengePrefix...)
	m = append(m, origin...)
	m = append(m, 0)
	m = append(m, accountID...)
	m = append(m, 0)
	return append(m, challenge...)
}

// EncryptAccountRoomPayload encrypts plaintext for accountID using roomKey (32 bytes) with
// HKDF-SHA256 + AES-256-GCM. Output format: version(1B=0x01) || nonce(12B) || ciphertext+tag.
func EncryptAccountRoomPayload(accountID string, roomKey, plaintext []byte) ([]byte, error) {
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if len(roomKey) != accountRoomKeyLen {
		return nil, errors.New("mobile: room key must be 32 bytes")
	}
	if len(plaintext) > accountRoomMaxPayload-32 {
		return nil, errors.New("mobile: account room payload too large")
	}
	encKey, err := deriveAccountRoomKey(accountID, roomKey)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(encKey)
	return sealAccountRoomWithKey(accountID, encKey, plaintext)
}

// DecryptAccountRoomPayload decrypts an envelope created by EncryptAccountRoomPayload.
func DecryptAccountRoomPayload(accountID string, roomKey, envelope []byte) ([]byte, error) {
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if len(roomKey) != accountRoomKeyLen {
		return nil, errors.New("mobile: room key must be 32 bytes")
	}
	encKey, err := deriveAccountRoomKey(accountID, roomKey)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(encKey)
	return openAccountRoomWithKey(accountID, encKey, envelope)
}

func sealAccountRoomWithKey(accountID string, encKey, plaintext []byte) ([]byte, error) {
	block, err := aes.NewCipher(encKey)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	aad := []byte(accountRoomAEADInfoPrefix + accountID)
	out := make([]byte, 1+len(nonce), 1+len(nonce)+len(plaintext)+gcm.Overhead())
	out[0] = 1
	copy(out[1:], nonce)
	out = gcm.Seal(out, nonce, plaintext, aad)
	return out, nil
}

func openAccountRoomWithKey(accountID string, encKey, envelope []byte) ([]byte, error) {
	block, err := aes.NewCipher(encKey)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	minLen := 1 + gcm.NonceSize() + gcm.Overhead()
	if len(envelope) < minLen || envelope[0] != 1 {
		return nil, errors.New("mobile: malformed account room envelope")
	}
	nonce := envelope[1 : 1+gcm.NonceSize()]
	ct := envelope[1+gcm.NonceSize():]
	aad := []byte(accountRoomAEADInfoPrefix + accountID)
	pt, err := gcm.Open(nil, nonce, ct, aad)
	if err != nil {
		return nil, errors.New("mobile: account room decryption failed")
	}
	return pt, nil
}

const (
	evState = iota + 1
	evError
	evPresence
)

type roomEvent struct {
	kind int
	val  string
}

// AccountRoomSub holds an active subscription to an account room's encrypted presence stream.
// Call Stop to cancel goroutines, close connections, and zero all key material in memory.
type AccountRoomSub struct {
	accountID   string
	relayURL    string
	entitlement string
	listener    AccountRoomListener

	ctx    context.Context
	cancel context.CancelFunc
	done   chan struct{}
	wakeCh chan struct{}
	cbCh   chan roomEvent
	cbDone chan struct{}

	mu         sync.Mutex
	stopped    bool
	netState   string
	activeWS   *websocket.Conn
	activeDrop context.CancelFunc
	presence   map[string]NodePresence
	sleepQueue *SleepIngressQueue

	// Sensitive key material owned by this subscription; explicitly zeroed by Stop().
	roomKey  []byte
	encKey   []byte
	roomTag  []byte
	signPriv []byte
	signPub  []byte
}

// SubscribeAccountRoom connects to relayURL's account room for accountID using roomKey (32 bytes)
// and streams decrypted presence snapshots/deltas to listener.
func SubscribeAccountRoom(id *Identity, accountID string, roomKey []byte, relayURL string, listener AccountRoomListener) (*AccountRoomSub, error) {
	return SubscribeAccountRoomWithEntitlement(id, accountID, roomKey, relayURL, "", listener)
}

// SubscribeAccountRoomWithEntitlement is like SubscribeAccountRoom and attaches an optional
// Ed25519 JWT entitlement token on the WebSocket upgrade request.
func SubscribeAccountRoomWithEntitlement(id *Identity, accountID string, roomKey []byte, relayURL, entitlement string, listener AccountRoomListener) (*AccountRoomSub, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if len(roomKey) != accountRoomKeyLen {
		return nil, errors.New("mobile: room key must be 32 bytes")
	}
	if _, err := wire.WebSocketURL(relayURL, "/v1/account-room/"+accountID); err != nil {
		return nil, fmt.Errorf("mobile: invalid relay url: %w", err)
	}
	if _, err := wire.RelayOrigin(relayURL); err != nil {
		return nil, fmt.Errorf("mobile: invalid relay origin: %w", err)
	}
	keyCopy := append([]byte(nil), roomKey...)
	encKey, err := deriveAccountRoomKey(accountID, keyCopy)
	if err != nil {
		zeroBytes(keyCopy)
		return nil, err
	}
	roomTag := deriveAccountRoomTag(accountID, keyCopy)
	signPriv := append([]byte(nil), id.id.SignPriv...)
	signPub := append([]byte(nil), id.id.SignPub...)

	ctx, cancel := context.WithCancel(context.Background())
	sub := &AccountRoomSub{
		accountID:   accountID,
		relayURL:    relayURL,
		entitlement: entitlement,
		listener:    listener,
		ctx:         ctx,
		cancel:      cancel,
		done:        make(chan struct{}),
		wakeCh:      make(chan struct{}, 1),
		cbCh:        make(chan roomEvent, 64),
		cbDone:      make(chan struct{}),
		netState:    NetworkStateForeground,
		presence:    map[string]NodePresence{},
		roomKey:     keyCopy,
		encKey:      encKey,
		roomTag:     roomTag,
		signPriv:    signPriv,
		signPub:     signPub,
	}
	go sub.runCallbacks()
	go sub.run()
	return sub, nil
}

// AttachSleepIngress associates an optional SleepIngressQueue so Stop also zeroes and closes it.
func (s *AccountRoomSub) AttachSleepIngress(q *SleepIngressQueue) {
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		if q != nil {
			q.Stop()
		}
		return
	}
	s.sleepQueue = q
	s.mu.Unlock()
}

// NetworkState returns the last network/lifecycle state applied via UpdateNetworkState.
func (s *AccountRoomSub) NetworkState() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.netState
}

// UpdateNetworkState informs the subscription of connectivity or app-lifecycle transitions:
// "wifi", "cellular", "offline", "background", or "foreground".
func (s *AccountRoomSub) UpdateNetworkState(state string) error {
	if !validNetworkState(state) {
		return fmt.Errorf("mobile: unknown network state %q", state)
	}
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		return errors.New("mobile: subscription stopped")
	}
	prev := s.netState
	s.netState = state
	drop := s.activeDrop
	s.mu.Unlock()

	if isPausedState(state) {
		if drop != nil {
			drop()
		}
		s.signalWake()
		return nil
	}
	// Transition from offline/background to active, or interface switch (wifi <-> cellular):
	// drop any stale socket and immediately reconnect without backoff.
	if prev != state && drop != nil {
		drop()
	}
	s.signalWake()
	return nil
}

func (s *AccountRoomSub) signalWake() {
	select {
	case s.wakeCh <- struct{}{}:
	default:
	}
}

// SnapshotJSON returns the latest cached presence snapshot as JSON.
func (s *AccountRoomSub) SnapshotJSON() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.snapshotJSONLocked()
}

func (s *AccountRoomSub) snapshotJSONLocked() string {
	nodes := make([]NodePresence, 0, len(s.presence))
	for _, n := range s.presence {
		nodes = append(nodes, n)
	}
	sort.Slice(nodes, func(i, j int) bool { return nodes[i].NodeID < nodes[j].NodeID })
	b, _ := json.Marshal(presenceSnapshotOut{AccountID: s.accountID, Nodes: nodes})
	return string(b)
}

// PublishPresence encrypts a presence update with roomKey and sends it over the active room socket.
func (s *AccountRoomSub) PublishPresence(nodeID, name string, online bool, relay string) error {
	return s.PublishPresenceWithMeta(nodeID, name, online, relay, "")
}

// PublishPresenceWithMeta encrypts a presence update with optional bounded JSON metadata (<= 2048 B)
// and sends it over the active room socket.
func (s *AccountRoomSub) PublishPresenceWithMeta(nodeID, name string, online bool, relay, metaJSON string) error {
	if !ident.ValidNodeID(nodeID) {
		return fmt.Errorf("mobile: invalid node id %q", nodeID)
	}
	metaTrimmed := strings.TrimSpace(metaJSON)
	if len(metaTrimmed) > accountRoomMaxMetaBytes {
		return errors.New("mobile: presence metadata exceeds size limit")
	}
	if metaTrimmed != "" {
		var obj map[string]any
		if err := json.Unmarshal([]byte(metaTrimmed), &obj); err != nil || obj == nil {
			return errors.New("mobile: presence metadata must be a JSON object")
		}
	}
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		return errors.New("mobile: subscription stopped")
	}
	ws := s.activeWS
	if ws == nil {
		s.mu.Unlock()
		return errors.New("mobile: account room not connected")
	}
	encKey := append([]byte(nil), s.encKey...)
	s.mu.Unlock()
	defer zeroBytes(encKey)

	msg := presenceWireMsg{
		Type: "delta",
		Nodes: []NodePresence{{
			NodeID:     nodeID,
			Name:       name,
			Online:     online,
			LastSeenMs: time.Now().UnixMilli(),
			Relay:      relay,
			MetaJSON:   metaTrimmed,
		}},
	}
	plain, err := json.Marshal(msg)
	if err != nil {
		return err
	}
	env, err := sealAccountRoomWithKey(s.accountID, encKey, plain)
	if err != nil {
		return err
	}
	wctx, cancel := context.WithTimeout(s.ctx, 5*time.Second)
	defer cancel()
	return ws.Write(wctx, websocket.MessageBinary, env)
}

// Stop cancels all background goroutines, closes active connections, stops any attached sleep
// ingress queue, and explicitly zeroes all sensitive key material held by this subscription.
// Safe to call concurrently or directly from inside an AccountRoomListener callback.
func (s *AccountRoomSub) Stop() {
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		<-s.done
		return
	}
	s.stopped = true
	drop := s.activeDrop
	sq := s.sleepQueue
	s.sleepQueue = nil
	s.mu.Unlock()

	s.cancel()
	if drop != nil {
		drop()
	}
	<-s.done

	if sq != nil {
		sq.Stop()
	}

	s.mu.Lock()
	zeroBytes(s.roomKey)
	zeroBytes(s.encKey)
	zeroBytes(s.roomTag)
	zeroBytes(s.signPriv)
	zeroBytes(s.signPub)
	s.entitlement = ""
	clear(s.presence)
	s.mu.Unlock()
}

func (s *AccountRoomSub) isStopped() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.stopped
}

func (s *AccountRoomSub) runCallbacks() {
	defer close(s.cbDone)
	for ev := range s.cbCh {
		if s.listener == nil || s.isStopped() {
			continue
		}
		switch ev.kind {
		case evState:
			s.listener.OnState(ev.val)
		case evError:
			s.listener.OnError(ev.val)
		case evPresence:
			s.listener.OnPresence(ev.val)
		}
	}
	if s.listener != nil {
		s.listener.OnState("stopped")
	}
}

func (s *AccountRoomSub) emit(ev roomEvent) {
	if s.listener == nil {
		return
	}
	select {
	case s.cbCh <- ev:
	case <-s.ctx.Done():
	}
}

func (s *AccountRoomSub) emitState(st string) {
	s.emit(roomEvent{kind: evState, val: st})
}

func (s *AccountRoomSub) emitError(err error) {
	if err != nil {
		s.emit(roomEvent{kind: evError, val: err.Error()})
	}
}

func (s *AccountRoomSub) emitPresence(snapJSON string) {
	s.emit(roomEvent{kind: evPresence, val: snapJSON})
}

func (s *AccountRoomSub) run() {
	defer close(s.done)
	defer close(s.cbCh)
	backoff := accountRoomMinBackoff
	for {
		if s.ctx.Err() != nil {
			return
		}
		if isPausedState(s.NetworkState()) {
			s.emitState("paused")
			select {
			case <-s.ctx.Done():
				return
			case <-s.wakeCh:
				backoff = accountRoomMinBackoff
				continue
			}
		}

		s.emitState("connecting")
		started := time.Now()
		err := s.runOnce()
		if s.ctx.Err() != nil {
			return
		}
		if isPausedState(s.NetworkState()) {
			continue
		}
		s.emitState("disconnected")
		if err != nil {
			s.emitError(err)
		}

		// Check if UpdateNetworkState asked for an immediate reconnect.
		select {
		case <-s.wakeCh:
			backoff = accountRoomMinBackoff
			continue
		default:
		}
		if time.Since(started) > 5*time.Second {
			backoff = accountRoomMinBackoff
		}
		timer := time.NewTimer(backoff)
		select {
		case <-s.ctx.Done():
			timer.Stop()
			return
		case <-s.wakeCh:
			timer.Stop()
			backoff = accountRoomMinBackoff
		case <-timer.C:
			backoff = min(backoff*2, accountRoomMaxBackoff)
		}
	}
}

// accountRoomHTTP is the HTTP client of the account room's WebSocket: the default transport (proxies from the
// environment) without an idle pool. The room is one WebSocket per connection, so nothing is reused, and a connect that
// finishes after its dial was cancelled (a stop, a network drop, the auth timeout) is closed instead of kept idle.
var accountRoomHTTP = newAccountRoomClient(nil)

// newAccountRoomClient builds accountRoomHTTP; dial, when set, replaces its dialer (tests).
func newAccountRoomClient(dial func(ctx context.Context, network, addr string) (net.Conn, error)) *http.Client {
	t := http.DefaultTransport.(*http.Transport).Clone()
	t.DisableKeepAlives = true
	if dial != nil {
		t.DialContext = dial
	}
	return &http.Client{Transport: t}
}

func (s *AccountRoomSub) runOnce() error {
	wsURL, err := wire.WebSocketURL(s.relayURL, "/v1/account-room/"+s.accountID)
	if err != nil {
		return err
	}
	origin, err := wire.RelayOrigin(s.relayURL)
	if err != nil {
		return err
	}

	connCtx, connCancel := context.WithCancel(s.ctx)
	defer connCancel()

	s.mu.Lock()
	if s.stopped || isPausedState(s.netState) {
		s.mu.Unlock()
		return nil
	}
	s.activeDrop = connCancel
	ent := s.entitlement
	s.mu.Unlock()

	defer func() {
		s.mu.Lock()
		s.activeWS = nil
		s.activeDrop = nil
		s.mu.Unlock()
	}()

	dialOpts := &websocket.DialOptions{CompressionMode: websocket.CompressionDisabled, HTTPClient: accountRoomHTTP}
	if ent != "" {
		dialOpts.HTTPHeader = http.Header{"Authorization": []string{"Bearer " + ent}}
	}
	dctx, dcancel := context.WithTimeout(connCtx, accountRoomAuthTimeout)
	ws, _, err := websocket.Dial(dctx, wsURL, dialOpts)
	if err != nil {
		dcancel()
		return err
	}
	defer ws.CloseNow()
	ws.SetReadLimit(accountRoomMaxPayload + 64)

	// Read 32-byte challenge and send 128-byte auth answer.
	typ, challenge, err := ws.Read(dctx)
	if err != nil {
		dcancel()
		return fmt.Errorf("mobile: account room challenge: %w", err)
	}
	if typ != websocket.MessageBinary || len(challenge) != 32 {
		dcancel()
		return errors.New("mobile: malformed account room challenge")
	}

	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		dcancel()
		return nil
	}
	sig := ed25519.Sign(ed25519.PrivateKey(s.signPriv), accountRoomChallengeMessage(origin, s.accountID, challenge))
	ans := make([]byte, 0, ed25519.PublicKeySize+ed25519.SignatureSize+len(s.roomTag))
	ans = append(ans, s.signPub...)
	ans = append(ans, sig...)
	ans = append(ans, s.roomTag...)
	s.mu.Unlock()

	if err := ws.Write(dctx, websocket.MessageBinary, ans); err != nil {
		dcancel()
		return fmt.Errorf("mobile: account room auth write: %w", err)
	}
	// Verify server accepted auth by completing one keepalive ping/pong before emitting "connected".
	// Buffer any replayed binary presence frames that arrive ahead of "pong".
	if err := ws.Write(dctx, websocket.MessageText, []byte("ping")); err != nil {
		dcancel()
		return fmt.Errorf("mobile: account room ping: %w", err)
	}
	var earlyFrames [][]byte
	earlyBytes := 0
	for {
		mtyp, data, err := ws.Read(dctx)
		if err != nil {
			dcancel()
			return fmt.Errorf("mobile: account room ready pong: %w", err)
		}
		if mtyp == websocket.MessageText && string(data) == "pong" {
			break
		}
		if mtyp == websocket.MessageBinary {
			if len(earlyFrames) >= accountRoomMaxEarlyFrames || earlyBytes+len(data) > accountRoomMaxEarlyBytes {
				dcancel()
				return errors.New("mobile: account room early frame buffer limit exceeded")
			}
			earlyBytes += len(data)
			earlyFrames = append(earlyFrames, data)
		}
	}
	dcancel()

	s.mu.Lock()
	s.activeWS = ws
	s.mu.Unlock()
	s.emitState("connected")
	for _, frame := range earlyFrames {
		if err := s.handleEncryptedFrame(frame); err != nil {
			s.emitError(err)
		}
	}

	// Keepalive pinger with pong liveness deadline so half-open dead sockets fail closed.
	pingEvery := accountRoomPingEvery
	pongTimeout := accountRoomPongTimeout
	pongCh := make(chan struct{}, 1)
	var pongTimedOut atomic.Bool
	pingDone := make(chan struct{})
	go func() {
		defer close(pingDone)
		t := time.NewTicker(pingEvery)
		defer t.Stop()
		for {
			select {
			case <-connCtx.Done():
				return
			case <-t.C:
				select {
				case <-pongCh:
				default:
				}
				wctx, wcancel := context.WithTimeout(connCtx, pongTimeout)
				err := ws.Write(wctx, websocket.MessageText, []byte("ping"))
				wcancel()
				if err != nil {
					connCancel()
					return
				}
				pt := time.NewTimer(pongTimeout)
				select {
				case <-connCtx.Done():
					pt.Stop()
					return
				case <-pongCh:
					pt.Stop()
				case <-pt.C:
					pongTimedOut.Store(true)
					connCancel()
					return
				}
			}
		}
	}()
	defer func() {
		connCancel()
		<-pingDone
	}()

	for {
		mtyp, data, err := ws.Read(connCtx)
		if err != nil {
			if pongTimedOut.Load() {
				return errors.New("mobile: account room pong timeout")
			}
			return err
		}
		if mtyp == websocket.MessageText {
			if string(data) == "pong" {
				select {
				case pongCh <- struct{}{}:
				default:
				}
			}
			continue
		}
		if err := s.handleEncryptedFrame(data); err != nil {
			s.emitError(err)
		}
	}
}

func insertBoundedPresence(dst map[string]NodePresence, n NodePresence, limit int) {
	if n.NodeID == "" || limit <= 0 {
		return
	}
	if cur, ok := dst[n.NodeID]; ok {
		if cur.LastSeenMs > n.LastSeenMs {
			return
		}
		dst[n.NodeID] = n
		return
	}
	if len(dst) >= limit {
		var oldestID string
		var oldestSeen int64
		first := true
		for id, cur := range dst {
			if first || cur.LastSeenMs < oldestSeen || (cur.LastSeenMs == oldestSeen && id < oldestID) {
				first = false
				oldestID = id
				oldestSeen = cur.LastSeenMs
			}
		}
		if first || n.LastSeenMs < oldestSeen || (n.LastSeenMs == oldestSeen && n.NodeID <= oldestID) {
			return
		}
		delete(dst, oldestID)
	}
	dst[n.NodeID] = n
}

func (s *AccountRoomSub) handleEncryptedFrame(data []byte) error {
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		return nil
	}
	encKey := append([]byte(nil), s.encKey...)
	s.mu.Unlock()
	defer zeroBytes(encKey)

	plain, err := openAccountRoomWithKey(s.accountID, encKey, data)
	if err != nil {
		return err
	}
	var msg presenceWireMsg
	if err := json.Unmarshal(plain, &msg); err != nil {
		return fmt.Errorf("mobile: malformed presence payload: %w", err)
	}

	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		return nil
	}
	switch msg.Type {
	case "snapshot":
		next := make(map[string]NodePresence, min(len(msg.Nodes), accountRoomMaxPresence))
		for _, n := range msg.Nodes {
			if n.NodeID == "" {
				continue
			}
			// Keep fresher local presence for nodes still present in the snapshot.
			if cur, ok := s.presence[n.NodeID]; ok && cur.LastSeenMs > n.LastSeenMs {
				n = cur
			}
			insertBoundedPresence(next, n, accountRoomMaxPresence)
		}
		s.presence = next
	case "delta", "":
		for _, n := range msg.Nodes {
			insertBoundedPresence(s.presence, n, accountRoomMaxPresence)
		}
	default:
		s.mu.Unlock()
		return fmt.Errorf("mobile: unknown presence message type %q", msg.Type)
	}
	snap := s.snapshotJSONLocked()
	s.mu.Unlock()

	s.emitPresence(snap)
	return nil
}
