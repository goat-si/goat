// Package accountroom provides channel- and epoch-isolated E2EE key derivation and
// desktop presence publishing over Pen's /v1/account-room/{accountId} relay endpoint.
package accountroom

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"runtime"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

const (
	keyLen            = 32
	nonceLen          = 12
	envelopeVersion   = 1
	tagPrefix         = "pen-account-room-tag-v1\x00"
	aeadInfoPrefix    = "pen-account-room-presence-v1\x00"
	channelInfoPrefix = "pen-account-room-channel-v1\x00"
	challengePrefix   = "pen-account-room-v1"
	maxPayload        = 64 << 10
	authTimeout       = 10 * time.Second
	minBackoff        = 500 * time.Millisecond
	maxBackoff        = 15 * time.Second
	pingEvery         = 25 * time.Second
)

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

// ValidAccountID matches Pen's relay account-room identifier rules.
func ValidAccountID(id string) bool {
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

// DeriveChannelEpochRoomKey derives a channel- and epoch-isolated 32-byte account-room key from
// baseRoomKey using HKDF-SHA256 bound to state.Proto() ("goat2-pen" vs "goat2-dev-pen") and epoch.
// Single source of truth shared between desktop daemons and mobile clients.
func DeriveChannelEpochRoomKey(accountID string, baseRoomKey []byte, epoch int64) ([]byte, error) {
	if !ValidAccountID(accountID) {
		return nil, errors.New("accountroom: invalid account id")
	}
	if len(baseRoomKey) != keyLen {
		return nil, errors.New("accountroom: room key must be 32 bytes")
	}
	if epoch < 1 {
		return nil, errors.New("accountroom: room key epoch must be >= 1")
	}
	var epochBuf [8]byte
	binary.BigEndian.PutUint64(epochBuf[:], uint64(epoch))
	info := make([]byte, 0, len(channelInfoPrefix)+len(state.Proto())+1+len(epochBuf))
	info = append(info, channelInfoPrefix...)
	info = append(info, state.Proto()...)
	info = append(info, 0)
	info = append(info, epochBuf[:]...)
	return hkdf.Key(sha256.New, baseRoomKey, []byte(accountID), string(info), keyLen)
}

func deriveRoomTag(accountID string, roomKey []byte) []byte {
	h := sha256.New()
	h.Write([]byte(tagPrefix))
	h.Write([]byte(accountID))
	h.Write([]byte{0})
	h.Write(roomKey)
	return h.Sum(nil)
}

func deriveEncKey(accountID string, roomKey []byte) ([]byte, error) {
	return hkdf.Key(sha256.New, roomKey, []byte(accountID), aeadInfoPrefix+accountID, keyLen)
}

func sealEnvelope(accountID string, encKey, plaintext []byte) ([]byte, error) {
	block, err := aes.NewCipher(encKey)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, nonceLen)
	if _, err := io.ReadFull(rand.Reader, nonce); err != nil {
		return nil, err
	}
	aad := []byte(aeadInfoPrefix + accountID)
	ct := gcm.Seal(nil, nonce, plaintext, aad)
	env := make([]byte, 1+nonceLen+len(ct))
	env[0] = envelopeVersion
	copy(env[1:1+nonceLen], nonce)
	copy(env[1+nonceLen:], ct)
	return env, nil
}

func challengeMessage(origin, accountID string, challenge []byte) []byte {
	m := make([]byte, 0, len(challengePrefix)+len(origin)+1+len(accountID)+1+len(challenge))
	m = append(m, challengePrefix...)
	m = append(m, origin...)
	m = append(m, 0)
	m = append(m, accountID...)
	m = append(m, 0)
	return append(m, challenge...)
}

func roomWSURL(relayURL, accountID string) (wsURL, origin string, err error) {
	u, err := url.Parse(strings.TrimSpace(relayURL))
	if err != nil || u.Host == "" {
		return "", "", errors.New("accountroom: invalid relay url")
	}
	switch u.Scheme {
	case "https", "wss":
		u.Scheme = "wss"
		origin = "https://" + u.Host
	case "http", "ws":
		u.Scheme = "ws"
		origin = "http://" + u.Host
	default:
		return "", "", errors.New("accountroom: unsupported relay scheme")
	}
	u.Path = "/v1/account-room/" + url.PathEscape(accountID)
	u.RawQuery = ""
	u.Fragment = ""
	return u.String(), origin, nil
}

// Publisher maintains one authenticated, channel+epoch-isolated E2EE presence connection
// for a desktop daemon and zeroes all secret key material on Stop.
type Publisher struct {
	accountID   string
	wsURL       string
	origin      string
	entitlement string
	nodeID      string
	name        string
	relayURL    string
	metaJSON    string

	ctx    context.Context
	cancel context.CancelFunc
	done   chan struct{}

	mu       sync.Mutex
	stopped  bool
	encKey   []byte
	roomTag  []byte
	signPriv []byte
	signPub  []byte
}

// StartPublisher derives the channel+epoch-isolated key and starts publishing encrypted
// online presence in the background. Call Stop to tear down and zero keys.
func StartPublisher(id *ident.Identity, accountID string, baseRoomKey []byte, epoch int64, relayURL, entitlement, nodeID, name, metaJSON string) (*Publisher, error) {
	if id == nil {
		return nil, errors.New("accountroom: identity required")
	}
	derived, err := DeriveChannelEpochRoomKey(accountID, baseRoomKey, epoch)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(derived)
	encKey, err := deriveEncKey(accountID, derived)
	if err != nil {
		return nil, err
	}
	wsURL, origin, err := roomWSURL(relayURL, accountID)
	if err != nil {
		zeroBytes(encKey)
		return nil, err
	}
	roomTag := deriveRoomTag(accountID, derived)
	ctx, cancel := context.WithCancel(context.Background())
	p := &Publisher{
		accountID:   accountID,
		wsURL:       wsURL,
		origin:      origin,
		entitlement: strings.TrimSpace(entitlement),
		nodeID:      nodeID,
		name:        name,
		relayURL:    relayURL,
		metaJSON:    metaJSON,
		ctx:         ctx,
		cancel:      cancel,
		done:        make(chan struct{}),
		encKey:      encKey,
		roomTag:     roomTag,
		signPriv:    append([]byte(nil), id.SignPriv...),
		signPub:     append([]byte(nil), id.SignPub...),
	}
	go p.run()
	return p, nil
}

// Stop cancels the publisher loop, waits for exit, and zeroes all key material.
func (p *Publisher) Stop() {
	if p == nil {
		return
	}
	p.mu.Lock()
	if p.stopped {
		p.mu.Unlock()
		return
	}
	p.stopped = true
	p.mu.Unlock()
	p.cancel()
	<-p.done
	p.mu.Lock()
	zeroBytes(p.encKey)
	zeroBytes(p.roomTag)
	zeroBytes(p.signPriv)
	zeroBytes(p.signPub)
	p.entitlement = ""
	p.mu.Unlock()
}

func (p *Publisher) run() {
	defer close(p.done)
	backoff := minBackoff
	for {
		if p.ctx.Err() != nil {
			return
		}
		started := time.Now()
		_ = p.runOnce()
		if p.ctx.Err() != nil {
			return
		}
		if time.Since(started) > 30*time.Second {
			backoff = minBackoff
		}
		select {
		case <-p.ctx.Done():
			return
		case <-time.After(backoff):
		}
		backoff = min(backoff*2, maxBackoff)
	}
}

func (p *Publisher) runOnce() error {
	dialOpts := &websocket.DialOptions{CompressionMode: websocket.CompressionDisabled}
	if p.entitlement != "" {
		dialOpts.HTTPHeader = http.Header{"Authorization": []string{"Bearer " + p.entitlement}}
	}
	dctx, dcancel := context.WithTimeout(p.ctx, authTimeout)
	ws, _, err := websocket.Dial(dctx, p.wsURL, dialOpts)
	if err != nil {
		dcancel()
		return err
	}
	defer ws.CloseNow()
	ws.SetReadLimit(maxPayload + 64)

	typ, challenge, err := ws.Read(dctx)
	if err != nil || typ != websocket.MessageBinary || len(challenge) != 32 {
		dcancel()
		return fmt.Errorf("accountroom: bad challenge")
	}

	p.mu.Lock()
	if p.stopped {
		p.mu.Unlock()
		dcancel()
		return nil
	}
	sig := ed25519.Sign(ed25519.PrivateKey(p.signPriv), challengeMessage(p.origin, p.accountID, challenge))
	ans := make([]byte, 0, ed25519.PublicKeySize+ed25519.SignatureSize+len(p.roomTag))
	ans = append(ans, p.signPub...)
	ans = append(ans, sig...)
	ans = append(ans, p.roomTag...)
	encKeyCopy := append([]byte(nil), p.encKey...)
	p.mu.Unlock()
	defer zeroBytes(encKeyCopy)

	if err := ws.Write(dctx, websocket.MessageBinary, ans); err != nil {
		dcancel()
		return err
	}
	if err := ws.Write(dctx, websocket.MessageText, []byte("ping")); err != nil {
		dcancel()
		return err
	}
	for {
		mtyp, data, err := ws.Read(dctx)
		if err != nil {
			dcancel()
			return err
		}
		if mtyp == websocket.MessageText && string(data) == "pong" {
			break
		}
	}
	dcancel()

	// Publish encrypted online presence snapshot with channel/meshId/noisePub/relays metadata.
	payload, err := json.Marshal(map[string]any{
		"type":       "presence",
		"nodeId":     p.nodeID,
		"name":       p.name,
		"online":     true,
		"lastSeenMs": time.Now().UnixMilli(),
		"relay":      p.relayURL,
		"metaJson":   p.metaJSON,
	})
	if err != nil {
		return err
	}
	env, err := sealEnvelope(p.accountID, encKeyCopy, payload)
	if err != nil {
		return err
	}
	if err := ws.Write(p.ctx, websocket.MessageBinary, env); err != nil {
		return err
	}

	// Keepalive loop until cancelled or disconnected.
	pingTicker := time.NewTicker(pingEvery)
	defer pingTicker.Stop()
	readErr := make(chan error, 1)
	go func() {
		for {
			if _, _, err := ws.Read(p.ctx); err != nil {
				readErr <- err
				return
			}
		}
	}()
	for {
		select {
		case <-p.ctx.Done():
			return nil
		case err := <-readErr:
			return err
		case <-pingTicker.C:
			wctx, wcancel := context.WithTimeout(p.ctx, authTimeout)
			err := ws.Write(wctx, websocket.MessageText, []byte("ping"))
			wcancel()
			if err != nil {
				return err
			}
		}
	}
}
