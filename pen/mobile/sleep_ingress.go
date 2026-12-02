package mobile

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/strictjson"
)

const (
	// DefaultSleepQueueMaxDepth is the default maximum number of buffered encrypted envelopes.
	DefaultSleepQueueMaxDepth = 64
	// HardSleepQueueMaxDepth is the absolute upper bound on queue depth.
	HardSleepQueueMaxDepth = 256
	// DefaultSleepPayloadCap is the default maximum plaintext payload size per envelope.
	DefaultSleepPayloadCap = 16 << 10
	// HardSleepPayloadCap is the absolute upper bound on plaintext payload size per envelope.
	HardSleepPayloadCap = 64 << 10

	sleepEnvelopeVersion       byte = 1
	sleepEnvelopeVersionSigned byte = 2
	p256UncompressedLen             = 65
	sleepGCMNonceLen                = 12
	sleepGCMTagLen                  = 16
	sleepEnvelopeOverhead           = 1 + p256UncompressedLen + sleepGCMNonceLen + sleepGCMTagLen
	sleepSignedOverhead             = 1 + ed25519.PublicKeySize + ed25519.SignatureSize + p256UncompressedLen + sleepGCMNonceLen + sleepGCMTagLen
	sleepIngressHKDFInfo            = "pen-sleep-ingress-p256-v1"
	sleepIngressSigPrefix           = "pen-sleep-ingress-sig-v2\x00"
	maxSleepEnvelopeIDLen           = 128
	maxSleepCursorLen               = 256
	maxSleepRelayRespBytes          = 4 << 20
	maxSleepPostRespBytes           = 64 << 10
	maxSleepErrBodyBytes            = 512
	maxSleepSeenDigests             = 4096
)

var (
	// ErrSleepQueueFull is returned when EnqueueEncrypted hits the queue's max depth.
	ErrSleepQueueFull = errors.New("mobile: sleep ingress queue is full")
	// ErrSleepQueueStopped is returned when an operation is attempted after Stop.
	ErrSleepQueueStopped = errors.New("mobile: sleep ingress queue stopped")
	// ErrSleepEnvelopeInvalid is returned for malformed, oversized, or tampered envelopes.
	ErrSleepEnvelopeInvalid = errors.New("mobile: invalid sleep ingress envelope")
	// ErrSleepEnvelopeUntrusted is returned when sender authentication is required and the envelope
	// is unsigned, signed by an untrusted key, or fails Ed25519 verification.
	ErrSleepEnvelopeUntrusted = errors.New("mobile: untrusted sleep ingress sender")
	// ErrSleepAuthNotConfigured is returned by PullFromRelay when no trusted Ed25519 sender has been
	// registered on the queue (relay pulls require authenticated senders by default).
	ErrSleepAuthNotConfigured = fmt.Errorf("%w: no trusted sender configured for relay pull", ErrSleepEnvelopeUntrusted)
	// ErrSleepEnvelopeReplay is returned when a relay re-serves an already-decrypted envelope digest.
	ErrSleepEnvelopeReplay = errors.New("mobile: replayed sleep ingress envelope")
)

// SleepDrainResult holds decrypted messages drained from a SleepIngressQueue along with per-item
// rejection telemetry so a single forged or malformed item never discards valid envelopes.
// All methods are gomobile-compatible.
type SleepDrainResult struct {
	items    [][]byte
	rejected int
	lastErr  string
}

// Count returns the number of valid decrypted payloads drained.
func (r *SleepDrainResult) Count() int {
	if r == nil {
		return 0
	}
	return len(r.items)
}

// Item returns a copy of the decrypted payload at index, or nil if out of range.
func (r *SleepDrainResult) Item(index int) []byte {
	if r == nil || index < 0 || index >= len(r.items) {
		return nil
	}
	return append([]byte(nil), r.items[index]...)
}

// RejectedCount returns the number of envelopes in the drained batch that failed verification or decryption.
func (r *SleepDrainResult) RejectedCount() int {
	if r == nil {
		return 0
	}
	return r.rejected
}

// LastError returns the error string of the last rejected envelope in the drained batch ("" if none).
func (r *SleepDrainResult) LastError() string {
	if r == nil {
		return ""
	}
	return r.lastErr
}

// SleepIngressQueue holds a P-256 keypair for decrypting and verifying sealed sleep-ingress
// envelopes pulled from a relay-hosted sealed queue (via PullFromRelay / SleepIngressClient),
// delivered directly (via OpenSealedEnvelope / OpenSealedEnvelopeBase64), or buffered locally
// in its bounded FIFO queue (via EnqueueEncrypted / Drain / DrainNext).
// Stop cancels in-flight relay pulls, clears queued buffers, and performs best-effort zeroing of
// our raw key byte slices (note that Go's standard crypto/ecdh.PrivateKey retains an internal
// scalar copy until GC).
type SleepIngressQueue struct {
	mu              sync.Mutex
	ackMu           sync.Mutex
	ctx             context.Context
	cancel          context.CancelFunc
	priv            *ecdh.PrivateKey
	privBytes       []byte
	pubBytes        []byte
	maxDepth        int
	maxPayload      int
	queue           [][]byte
	trustedSenders  map[string]struct{}
	requireAuth     bool
	seenDigests     map[[sha256.Size]byte]struct{}
	seenDigestOrder [][sha256.Size]byte
	seenAt          map[[sha256.Size]byte]int64
	leases          map[[sha256.Size]byte]sleepIngressLease
	leaseDuration   time.Duration
	stopped         bool
}

func clampSleepLimits(maxDepth, maxPayload int) (int, int) {
	if maxDepth <= 0 {
		maxDepth = DefaultSleepQueueMaxDepth
	} else if maxDepth > HardSleepQueueMaxDepth {
		maxDepth = HardSleepQueueMaxDepth
	}
	if maxPayload <= 0 {
		maxPayload = DefaultSleepPayloadCap
	} else if maxPayload > HardSleepPayloadCap {
		maxPayload = HardSleepPayloadCap
	}
	return maxDepth, maxPayload
}

// NewSleepIngressQueue generates a fresh P-256 keypair and bounded sleep ingress queue.
func NewSleepIngressQueue(maxDepth, maxPayload int) (*SleepIngressQueue, error) {
	priv, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	depth, capBytes := clampSleepLimits(maxDepth, maxPayload)
	ctx, cancel := context.WithCancel(context.Background())
	return &SleepIngressQueue{
		ctx:        ctx,
		cancel:     cancel,
		priv:       priv,
		privBytes:  priv.Bytes(),
		pubBytes:   priv.PublicKey().Bytes(),
		maxDepth:   depth,
		maxPayload: capBytes,
	}, nil
}

// SleepIngressQueueFromPrivateKey restores a P-256 sleep ingress queue from raw 32-byte scalar bytes.
func SleepIngressQueueFromPrivateKey(privRaw []byte, maxDepth, maxPayload int) (*SleepIngressQueue, error) {
	privCopy := append([]byte(nil), privRaw...)
	priv, err := ecdh.P256().NewPrivateKey(privCopy)
	if err != nil {
		zeroBytes(privCopy)
		return nil, fmt.Errorf("mobile: invalid P-256 private key: %w", err)
	}
	depth, capBytes := clampSleepLimits(maxDepth, maxPayload)
	ctx, cancel := context.WithCancel(context.Background())
	return &SleepIngressQueue{
		ctx:        ctx,
		cancel:     cancel,
		priv:       priv,
		privBytes:  privCopy,
		pubBytes:   priv.PublicKey().Bytes(),
		maxDepth:   depth,
		maxPayload: capBytes,
	}, nil
}

// AddTrustedSender registers an Ed25519 public key (32 bytes) authorized to send signed sleep
// envelopes. Once at least one trusted sender is added, unsigned or untrusted envelopes are rejected.
func (q *SleepIngressQueue) AddTrustedSender(ed25519Pub []byte) error {
	if len(ed25519Pub) != ed25519.PublicKeySize {
		return errors.New("mobile: trusted sender key must be 32-byte Ed25519 public key")
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return ErrSleepQueueStopped
	}
	if q.trustedSenders == nil {
		q.trustedSenders = map[string]struct{}{}
	}
	q.trustedSenders[string(ed25519Pub)] = struct{}{}
	return nil
}

// RequireAuthenticatedSender configures whether every enqueued/drained envelope must carry a valid
// Ed25519 signature from a trusted sender registered via AddTrustedSender.
func (q *SleepIngressQueue) RequireAuthenticatedSender(require bool) {
	q.mu.Lock()
	q.requireAuth = require
	q.mu.Unlock()
}

// PublicKey returns a copy of the 65-byte uncompressed P-256 public key (nil after Stop).
func (q *SleepIngressQueue) PublicKey() []byte {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped || len(q.pubBytes) == 0 {
		return nil
	}
	return append([]byte(nil), q.pubBytes...)
}

// PublicKeyBase64 returns the base64url-encoded uncompressed P-256 public key ("" after Stop).
func (q *SleepIngressQueue) PublicKeyBase64() string {
	pub := q.PublicKey()
	if len(pub) == 0 {
		return ""
	}
	return ident.B64.EncodeToString(pub)
}

// PrivateKey returns a copy of the 32-byte P-256 private scalar for keychain persistence (nil after Stop).
func (q *SleepIngressQueue) PrivateKey() []byte {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped || len(q.privBytes) == 0 {
		return nil
	}
	return append([]byte(nil), q.privBytes...)
}

// PendingCount returns the number of encrypted envelopes currently queued.
func (q *SleepIngressQueue) PendingCount() int {
	q.mu.Lock()
	defer q.mu.Unlock()
	return len(q.queue)
}

func deriveSleepAEADKey(shared, ephPub, recipientPub []byte) ([]byte, error) {
	salt := make([]byte, 0, len(ephPub)+len(recipientPub))
	salt = append(salt, ephPub...)
	salt = append(salt, recipientPub...)
	return hkdf.Key(sha256.New, shared, salt, sleepIngressHKDFInfo, 32)
}

func sleepEnvelopeAAD(ephPub, recipientPub []byte) []byte {
	aad := make([]byte, 0, 1+len(ephPub)+len(recipientPub))
	aad = append(aad, sleepEnvelopeVersion)
	aad = append(aad, ephPub...)
	aad = append(aad, recipientPub...)
	return aad
}

func sleepSignedEnvelopeAAD(senderPub, ephPub, recipientPub []byte) []byte {
	aad := make([]byte, 0, 1+len(senderPub)+len(ephPub)+len(recipientPub))
	aad = append(aad, sleepEnvelopeVersionSigned)
	aad = append(aad, senderPub...)
	aad = append(aad, ephPub...)
	aad = append(aad, recipientPub...)
	return aad
}

func sleepSignedMessage(recipientPub, senderPub, ephPub, nonce, ct []byte) []byte {
	m := make([]byte, 0, len(sleepIngressSigPrefix)+len(recipientPub)+1+len(senderPub)+len(ephPub)+len(nonce)+len(ct))
	m = append(m, sleepIngressSigPrefix...)
	m = append(m, recipientPub...)
	m = append(m, sleepEnvelopeVersionSigned)
	m = append(m, senderPub...)
	m = append(m, ephPub...)
	m = append(m, nonce...)
	return append(m, ct...)
}

// SealSleepEnvelope encrypts plaintext for recipientPub (65-byte uncompressed P-256 public key)
// using ephemeral P-256 ECDH + HKDF-SHA256 + AES-256-GCM (v1 unsigned format).
func SealSleepEnvelope(recipientPub, plaintext []byte) ([]byte, error) {
	if len(plaintext) > HardSleepPayloadCap {
		return nil, fmt.Errorf("%w: plaintext exceeds %d bytes", ErrSleepEnvelopeInvalid, HardSleepPayloadCap)
	}
	recKey, err := ecdh.P256().NewPublicKey(recipientPub)
	if err != nil {
		return nil, fmt.Errorf("%w: bad recipient P-256 key", ErrSleepEnvelopeInvalid)
	}
	ephPriv, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	ephPrivBytes := ephPriv.Bytes()
	defer zeroBytes(ephPrivBytes)

	shared, err := ephPriv.ECDH(recKey)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(shared)

	ephPubBytes := ephPriv.PublicKey().Bytes()
	recPubBytes := recKey.Bytes()
	aesKey, err := deriveSleepAEADKey(shared, ephPubBytes, recPubBytes)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(aesKey)

	block, err := aes.NewCipher(aesKey)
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

	out := make([]byte, 0, sleepEnvelopeOverhead+len(plaintext))
	out = append(out, sleepEnvelopeVersion)
	out = append(out, ephPubBytes...)
	out = append(out, nonce...)
	out = gcm.Seal(out, nonce, plaintext, sleepEnvelopeAAD(ephPubBytes, recPubBytes))
	return out, nil
}

// SealSleepEnvelopeSigned encrypts plaintext for recipientPub and signs the envelope with sender's
// Ed25519 key (v2 authenticated format binding senderPub, recipientPub, ephemeral key, nonce, and ciphertext).
func SealSleepEnvelopeSigned(recipientPub []byte, sender *Identity, plaintext []byte) ([]byte, error) {
	if sender == nil || sender.id == nil || len(sender.id.SignPriv) != ed25519.PrivateKeySize || len(sender.id.SignPub) != ed25519.PublicKeySize {
		return nil, errors.New("mobile: sender identity is required")
	}
	if len(plaintext) > HardSleepPayloadCap {
		return nil, fmt.Errorf("%w: plaintext exceeds %d bytes", ErrSleepEnvelopeInvalid, HardSleepPayloadCap)
	}
	recKey, err := ecdh.P256().NewPublicKey(recipientPub)
	if err != nil {
		return nil, fmt.Errorf("%w: bad recipient P-256 key", ErrSleepEnvelopeInvalid)
	}
	ephPriv, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	ephPrivBytes := ephPriv.Bytes()
	defer zeroBytes(ephPrivBytes)

	shared, err := ephPriv.ECDH(recKey)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(shared)

	ephPubBytes := ephPriv.PublicKey().Bytes()
	recPubBytes := recKey.Bytes()
	aesKey, err := deriveSleepAEADKey(shared, ephPubBytes, recPubBytes)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(aesKey)

	block, err := aes.NewCipher(aesKey)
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

	aad := sleepSignedEnvelopeAAD(sender.id.SignPub, ephPubBytes, recPubBytes)
	ct := gcm.Seal(nil, nonce, plaintext, aad)
	sig := ed25519.Sign(sender.id.SignPriv, sleepSignedMessage(recPubBytes, sender.id.SignPub, ephPubBytes, nonce, ct))

	out := make([]byte, 0, sleepSignedOverhead+len(plaintext))
	out = append(out, sleepEnvelopeVersionSigned)
	out = append(out, sender.id.SignPub...)
	out = append(out, sig...)
	out = append(out, ephPubBytes...)
	out = append(out, nonce...)
	out = append(out, ct...)
	return out, nil
}

func (q *SleepIngressQueue) authRequiredLocked() bool {
	return q.requireAuth || len(q.trustedSenders) > 0
}

func (q *SleepIngressQueue) validateEnvelopeLocked(envelope []byte) (version byte, senderPub, ephPubBytes, nonce, ct []byte, err error) {
	if len(envelope) == 0 {
		return 0, nil, nil, nil, nil, fmt.Errorf("%w: empty envelope", ErrSleepEnvelopeInvalid)
	}
	switch envelope[0] {
	case sleepEnvelopeVersion:
		if q.authRequiredLocked() {
			return 0, nil, nil, nil, nil, fmt.Errorf("%w: unsigned v1 envelope rejected", ErrSleepEnvelopeUntrusted)
		}
		maxEnvLen := sleepEnvelopeOverhead + q.maxPayload
		if len(envelope) < sleepEnvelopeOverhead || len(envelope) > maxEnvLen {
			return 0, nil, nil, nil, nil, fmt.Errorf("%w: envelope length %d out of bounds", ErrSleepEnvelopeInvalid, len(envelope))
		}
		ephPubBytes = envelope[1 : 1+p256UncompressedLen]
		nonce = envelope[1+p256UncompressedLen : 1+p256UncompressedLen+sleepGCMNonceLen]
		ct = envelope[1+p256UncompressedLen+sleepGCMNonceLen:]
		return sleepEnvelopeVersion, nil, ephPubBytes, nonce, ct, nil

	case sleepEnvelopeVersionSigned:
		maxEnvLen := sleepSignedOverhead + q.maxPayload
		if len(envelope) < sleepSignedOverhead || len(envelope) > maxEnvLen {
			return 0, nil, nil, nil, nil, fmt.Errorf("%w: signed envelope length %d out of bounds", ErrSleepEnvelopeInvalid, len(envelope))
		}
		off := 1
		senderPub = envelope[off : off+ed25519.PublicKeySize]
		off += ed25519.PublicKeySize
		sig := envelope[off : off+ed25519.SignatureSize]
		off += ed25519.SignatureSize
		ephPubBytes = envelope[off : off+p256UncompressedLen]
		off += p256UncompressedLen
		nonce = envelope[off : off+sleepGCMNonceLen]
		off += sleepGCMNonceLen
		ct = envelope[off:]

		if q.authRequiredLocked() {
			if _, ok := q.trustedSenders[string(senderPub)]; !ok {
				return 0, nil, nil, nil, nil, fmt.Errorf("%w: sender key not trusted", ErrSleepEnvelopeUntrusted)
			}
		}
		if !ed25519.Verify(ed25519.PublicKey(senderPub), sleepSignedMessage(q.pubBytes, senderPub, ephPubBytes, nonce, ct), sig) {
			return 0, nil, nil, nil, nil, fmt.Errorf("%w: invalid sender signature", ErrSleepEnvelopeUntrusted)
		}
		return sleepEnvelopeVersionSigned, senderPub, ephPubBytes, nonce, ct, nil

	default:
		return 0, nil, nil, nil, nil, fmt.Errorf("%w: unsupported version %d", ErrSleepEnvelopeInvalid, envelope[0])
	}
}

// EnqueueEncrypted validates (including sender authentication when configured) and buffers an
// encrypted sleep envelope while asleep.
func (q *SleepIngressQueue) EnqueueEncrypted(envelope []byte) error {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return ErrSleepQueueStopped
	}
	_, _, ephPubBytes, _, _, err := q.validateEnvelopeLocked(envelope)
	if err != nil {
		return err
	}
	if _, err := ecdh.P256().NewPublicKey(ephPubBytes); err != nil {
		return fmt.Errorf("%w: invalid ephemeral P-256 key", ErrSleepEnvelopeInvalid)
	}
	if len(q.queue) >= q.maxDepth {
		return ErrSleepQueueFull
	}
	q.queue = append(q.queue, append([]byte(nil), envelope...))
	return nil
}

func (q *SleepIngressQueue) openEnvelopeLocked(envelope []byte) (plaintext []byte, senderPub []byte, err error) {
	if q.stopped || q.priv == nil {
		return nil, nil, ErrSleepQueueStopped
	}
	ver, verifiedSender, ephPubBytes, nonce, ct, err := q.validateEnvelopeLocked(envelope)
	if err != nil {
		return nil, nil, err
	}
	ephPub, err := ecdh.P256().NewPublicKey(ephPubBytes)
	if err != nil {
		return nil, nil, fmt.Errorf("%w: invalid ephemeral key", ErrSleepEnvelopeInvalid)
	}
	shared, err := q.priv.ECDH(ephPub)
	if err != nil {
		return nil, nil, fmt.Errorf("%w: ecdh failed", ErrSleepEnvelopeInvalid)
	}
	defer zeroBytes(shared)

	aesKey, err := deriveSleepAEADKey(shared, ephPubBytes, q.pubBytes)
	if err != nil {
		return nil, nil, err
	}
	defer zeroBytes(aesKey)

	block, err := aes.NewCipher(aesKey)
	if err != nil {
		return nil, nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, nil, err
	}
	var aad []byte
	if ver == sleepEnvelopeVersionSigned {
		aad = sleepSignedEnvelopeAAD(verifiedSender, ephPubBytes, q.pubBytes)
	} else {
		aad = sleepEnvelopeAAD(ephPubBytes, q.pubBytes)
	}
	pt, err := gcm.Open(nil, nonce, ct, aad)
	if err != nil {
		return nil, nil, fmt.Errorf("%w: authentication failed", ErrSleepEnvelopeInvalid)
	}
	if len(pt) > q.maxPayload {
		zeroBytes(pt)
		return nil, nil, fmt.Errorf("%w: plaintext exceeds payload cap", ErrSleepEnvelopeInvalid)
	}
	if len(verifiedSender) > 0 {
		senderPub = append([]byte(nil), verifiedSender...)
	}
	return pt, senderPub, nil
}

func (q *SleepIngressQueue) isDigestSeenLocked(digest [sha256.Size]byte) bool {
	if q.seenDigests == nil {
		return false
	}
	_, ok := q.seenDigests[digest]
	return ok
}

func (q *SleepIngressQueue) recordDigestLocked(digest [sha256.Size]byte) {
	if q.seenDigests == nil {
		q.seenDigests = make(map[[sha256.Size]byte]struct{}, 64)
	}
	if _, exists := q.seenDigests[digest]; exists {
		return
	}
	if len(q.seenDigestOrder) >= maxSleepSeenDigests {
		oldest := q.seenDigestOrder[0]
		copy(q.seenDigestOrder, q.seenDigestOrder[1:])
		q.seenDigestOrder = q.seenDigestOrder[:len(q.seenDigestOrder)-1]
		delete(q.seenDigests, oldest)
		delete(q.seenAt, oldest)
	}
	q.seenDigests[digest] = struct{}{}
	q.seenDigestOrder = append(q.seenDigestOrder, digest)
	if q.seenAt == nil {
		q.seenAt = make(map[[sha256.Size]byte]int64)
	}
	q.seenAt[digest] = time.Now().UnixMilli()
}

// DrainNext pops and decrypts the next queued envelope, returning io.EOF when empty.
func (q *SleepIngressQueue) DrainNext() ([]byte, error) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return nil, ErrSleepQueueStopped
	}
	if len(q.queue) == 0 {
		return nil, io.EOF
	}
	env := q.queue[0]
	q.queue[0] = nil
	q.queue = q.queue[1:]
	defer zeroBytes(env)
	pt, _, err := q.openEnvelopeLocked(env)
	return pt, err
}

// Drain pops and decrypts every queued envelope independently in FIFO order. Any malformed, forged,
// or untrusted envelope is rejected individually (counted in RejectedCount/LastError) without
// discarding valid envelopes in the same batch.
func (q *SleepIngressQueue) Drain() (*SleepDrainResult, error) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return nil, ErrSleepQueueStopped
	}
	if len(q.queue) == 0 {
		return &SleepDrainResult{}, nil
	}
	batch := q.queue
	q.queue = nil
	defer func() {
		for i := range batch {
			zeroBytes(batch[i])
			batch[i] = nil
		}
	}()
	res := &SleepDrainResult{
		items: make([][]byte, 0, len(batch)),
	}
	for _, env := range batch {
		pt, _, err := q.openEnvelopeLocked(env)
		if err != nil {
			res.rejected++
			res.lastErr = err.Error()
			continue
		}
		res.items = append(res.items, pt)
	}
	return res, nil
}

// OpenSealedEnvelope verifies (including Ed25519 sender authentication when configured) and
// decrypts a single sealed P-256 envelope directly without using the local FIFO buffer.
func (q *SleepIngressQueue) OpenSealedEnvelope(envelope []byte) ([]byte, error) {
	q.mu.Lock()
	defer q.mu.Unlock()
	pt, _, err := q.openEnvelopeLocked(envelope)
	return pt, err
}

// OpenSealedEnvelopeBase64 decodes an unpadded base64url sealed envelope and opens it via
// OpenSealedEnvelope. Ideal for single envelopes delivered over silent push or relay HTTP APIs.
func (q *SleepIngressQueue) OpenSealedEnvelopeBase64(envelopeB64 string) ([]byte, error) {
	if envelopeB64 == "" {
		return nil, fmt.Errorf("%w: empty base64url envelope", ErrSleepEnvelopeInvalid)
	}
	q.mu.Lock()
	if q.stopped {
		q.mu.Unlock()
		return nil, ErrSleepQueueStopped
	}
	maxEncoded := ident.B64.EncodedLen(sleepSignedOverhead + q.maxPayload)
	q.mu.Unlock()
	if len(envelopeB64) > maxEncoded {
		return nil, fmt.Errorf("%w: base64url envelope length %d exceeds cap", ErrSleepEnvelopeInvalid, len(envelopeB64))
	}
	raw, err := ident.B64.DecodeString(envelopeB64)
	if err != nil {
		return nil, fmt.Errorf("%w: invalid base64url encoding", ErrSleepEnvelopeInvalid)
	}
	defer zeroBytes(raw)
	return q.OpenSealedEnvelope(raw)
}

// Stop cancels any in-flight relay pulls and performs best-effort zeroing of raw P-256 key byte
// slices and all queued envelopes, preventing future use. Note: Go's standard crypto/ecdh.PrivateKey
// retains an internal scalar copy until garbage-collected, so priv is nil'd and our raw slices are
// zeroed immediately.
func (q *SleepIngressQueue) Stop() {
	q.mu.Lock()
	cancel := q.cancel
	q.stopped = true
	zeroBytes(q.privBytes)
	zeroBytes(q.pubBytes)
	q.priv = nil
	clear(q.trustedSenders)
	q.trustedSenders = nil
	clear(q.seenDigests)
	q.seenDigests = nil
	clear(q.seenDigestOrder)
	q.seenDigestOrder = nil
	clear(q.seenAt)
	clear(q.leases)
	for i := range q.queue {
		zeroBytes(q.queue[i])
		q.queue[i] = nil
	}
	q.queue = nil
	q.mu.Unlock()
	if cancel != nil {
		cancel()
	}
}

func validSleepEnvelopeID(id string) bool {
	if len(id) < 1 || len(id) > maxSleepEnvelopeIDLen || strings.Contains(id, "..") {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		ok := isASCIIAlphaNum(c) || c == '_' || c == '-' || c == '.' || c == ':'
		if !ok {
			return false
		}
	}
	return true
}

func validSleepCursor(cursor string) bool {
	if len(cursor) > maxSleepCursorLen {
		return false
	}
	for i := 0; i < len(cursor); i++ {
		c := cursor[i]
		if c < 0x21 || c > 0x7e {
			return false
		}
	}
	return true
}

func validSleepIngressBaseURL(raw string) (string, error) {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil {
		return "", fmt.Errorf("mobile: invalid sleep ingress base url: %w", err)
	}
	if u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return "", errors.New("mobile: sleep ingress base url must not contain credentials, query, or fragment")
	}
	return validPushBaseURL(raw)
}

func parseSleepAckIDs(ackIDsCSV string) ([]string, error) {
	if strings.TrimSpace(ackIDsCSV) == "" {
		return nil, errors.New("mobile: at least one envelope id is required to ack")
	}
	parts := strings.Split(ackIDsCSV, ",")
	if len(parts) > HardSleepQueueMaxDepth {
		return nil, fmt.Errorf("mobile: ack batch exceeds %d ids", HardSleepQueueMaxDepth)
	}
	seen := make(map[string]struct{}, len(parts))
	ids := make([]string, 0, len(parts))
	for _, part := range parts {
		id := strings.TrimSpace(part)
		if !validSleepEnvelopeID(id) {
			return nil, fmt.Errorf("mobile: invalid sleep envelope id %q", id)
		}
		if _, dup := seen[id]; dup {
			continue
		}
		seen[id] = struct{}{}
		ids = append(ids, id)
	}
	if len(ids) == 0 {
		return nil, errors.New("mobile: at least one envelope id is required to ack")
	}
	return ids, nil
}

// SleepIngressPostMessage returns the canonical byte string signed by Ed25519 for
// POST /v1/sleep-ingress/{deviceId}.
func SleepIngressPostMessage(deviceID, accountID, envelopeSHA256B64 string, tsMs int64) []byte {
	var b strings.Builder
	b.WriteString("pen-sleep-ingress/1 post\x00")
	b.WriteString(deviceID)
	b.WriteByte(0)
	b.WriteString(accountID)
	b.WriteByte(0)
	b.WriteString(envelopeSHA256B64)
	b.WriteByte(0)
	b.WriteString(strconv.FormatInt(tsMs, 10))
	return []byte(b.String())
}

// SleepIngressPullMessage returns the canonical byte string signed by Ed25519 for
// GET /v1/sleep-ingress/{deviceId}.
func SleepIngressPullMessage(deviceID, accountID, cursor string, limit int, tsMs int64) []byte {
	var b strings.Builder
	b.WriteString("pen-sleep-ingress/1 pull\x00")
	b.WriteString(deviceID)
	b.WriteByte(0)
	b.WriteString(accountID)
	b.WriteByte(0)
	b.WriteString(cursor)
	b.WriteByte(0)
	b.WriteString(strconv.Itoa(limit))
	b.WriteByte(0)
	b.WriteString(strconv.FormatInt(tsMs, 10))
	return []byte(b.String())
}

// SleepIngressAckMessage returns the canonical byte string signed by Ed25519 for
// POST /v1/sleep-ingress/{deviceId}/ack.
func SleepIngressAckMessage(deviceID, accountID, ackIDsCSV string, tsMs int64) []byte {
	var b strings.Builder
	b.WriteString("pen-sleep-ingress/1 ack\x00")
	b.WriteString(deviceID)
	b.WriteByte(0)
	b.WriteString(accountID)
	b.WriteByte(0)
	b.WriteString(ackIDsCSV)
	b.WriteByte(0)
	b.WriteString(strconv.FormatInt(tsMs, 10))
	return []byte(b.String())
}

// SleepPostResult holds the relay response after posting a sealed envelope to the relay-hosted queue.
// All fields are gomobile-compatible.
type SleepPostResult struct {
	EnvelopeID string
	StatusCode int
	QueuedAtMs int64
}

// SleepRelayPullResult holds decrypted payloads pulled from a relay-hosted sealed sleep-ingress
// queue along with envelope IDs, verified sender public keys, envelope SHA-256 digests, pagination
// metadata, ack telemetry, and per-item rejection stats.
// All methods are gomobile-compatible.
type SleepRelayPullResult struct {
	items           [][]byte
	envelopeIDs     []string
	senderPubs      []string
	envelopeDigests []string
	rejectedIDs     []string
	rejected        int
	lastErr         string
	nextCursor      string
	hasMore         bool
	ackedCount      int
	ackErr          string
}

// Count returns the number of valid decrypted payloads pulled from the relay.
func (r *SleepRelayPullResult) Count() int {
	if r == nil {
		return 0
	}
	return len(r.items)
}

// Item returns a copy of the decrypted payload at index, or nil if out of range.
func (r *SleepRelayPullResult) Item(index int) []byte {
	if r == nil || index < 0 || index >= len(r.items) {
		return nil
	}
	return append([]byte(nil), r.items[index]...)
}

// EnvelopeID returns the relay envelope ID for the valid decrypted item at index, or "" if out of range.
func (r *SleepRelayPullResult) EnvelopeID(index int) string {
	if r == nil || index < 0 || index >= len(r.envelopeIDs) {
		return ""
	}
	return r.envelopeIDs[index]
}

// SenderPub returns the unpadded base64url Ed25519 public key of the verified sender for the valid
// decrypted item at index, or "" if out of range.
func (r *SleepRelayPullResult) SenderPub(index int) string {
	if r == nil || index < 0 || index >= len(r.senderPubs) {
		return ""
	}
	return r.senderPubs[index]
}

// EnvelopeDigest returns the unpadded base64url SHA-256 digest of the raw sealed envelope bytes for
// the valid decrypted item at index, or "" if out of range.
func (r *SleepRelayPullResult) EnvelopeDigest(index int) string {
	if r == nil || index < 0 || index >= len(r.envelopeDigests) {
		return ""
	}
	return r.envelopeDigests[index]
}

// RejectedCount returns the number of pulled envelopes that failed verification or decryption.
func (r *SleepRelayPullResult) RejectedCount() int {
	if r == nil {
		return 0
	}
	return r.rejected
}

// RejectedID returns the relay envelope ID for the rejected item at index, or "" if out of range.
func (r *SleepRelayPullResult) RejectedID(index int) string {
	if r == nil || index < 0 || index >= len(r.rejectedIDs) {
		return ""
	}
	return r.rejectedIDs[index]
}

// LastError returns the error message of the last rejected envelope in the pulled batch ("" if none).
func (r *SleepRelayPullResult) LastError() string {
	if r == nil {
		return ""
	}
	return r.lastErr
}

// NextCursor returns the opaque pagination cursor reported by the relay ("" if none).
func (r *SleepRelayPullResult) NextCursor() string {
	if r == nil {
		return ""
	}
	return r.nextCursor
}

// HasMore reports whether the relay indicated additional sealed envelopes remain queued.
func (r *SleepRelayPullResult) HasMore() bool {
	if r == nil {
		return false
	}
	return r.hasMore
}

// AckedCount returns the number of verified envelopes acknowledged back to the relay during pull.
func (r *SleepRelayPullResult) AckedCount() int {
	if r == nil {
		return 0
	}
	return r.ackedCount
}

// AckError returns the error string if automatic acknowledgement failed after decryption ("" on success).
func (r *SleepRelayPullResult) AckError() string {
	if r == nil {
		return ""
	}
	return r.ackErr
}

type sleepPostRequest struct {
	AccountID string `json:"accountId"`
	DeviceID  string `json:"deviceId"`
	Envelope  string `json:"envelope"`
	SignPub   string `json:"signPub"`
	TS        int64  `json:"ts"`
	Proof     string `json:"proof"`
}

type sleepPostResponse struct {
	ID         string `json:"id"`
	QueuedAtMs int64  `json:"queuedAtMs"`
}

type sleepRelayEnvelopeWire struct {
	ID           string `json:"id"`
	Envelope     string `json:"envelope"`
	ReceivedAtMs int64  `json:"receivedAtMs,omitempty"`
}

type sleepRelayPullResponse struct {
	Envelopes  []sleepRelayEnvelopeWire `json:"envelopes"`
	NextCursor string                   `json:"nextCursor,omitempty"`
	HasMore    bool                     `json:"hasMore,omitempty"`
}

type sleepAckRequest struct {
	AccountID string   `json:"accountId"`
	DeviceID  string   `json:"deviceId"`
	AckIDs    []string `json:"ackIds"`
	SignPub   string   `json:"signPub"`
	TS        int64    `json:"ts"`
	Proof     string   `json:"proof"`
}

func newSleepIngressHTTPClient(timeoutMs int) *http.Client {
	return &http.Client{
		Timeout: time.Duration(timeoutMs) * time.Millisecond,
		CheckRedirect: func(_ *http.Request, _ []*http.Request) error {
			return errors.New("mobile: sleep ingress relay redirects are refused")
		},
	}
}

func truncateSleepErrBody(body []byte) string {
	s := strings.TrimSpace(string(body))
	if len(s) > maxSleepErrBodyBytes {
		return s[:maxSleepErrBodyBytes] + "...(truncated)"
	}
	return s
}

// PostSealedSleepEnvelope submits a sealed P-256 sleep-ingress envelope to the relay-hosted sealed
// queue at POST /v1/sleep-ingress/{deviceId}, authenticated with id's Ed25519 key.
func PostSealedSleepEnvelope(id *Identity, baseURL, accountID, deviceID string, envelope []byte, timeoutMs int) (*SleepPostResult, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	base, err := validSleepIngressBaseURL(baseURL)
	if err != nil {
		return nil, err
	}
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if !validPushDeviceID(deviceID) {
		return nil, errors.New("mobile: invalid sleep ingress device id")
	}
	if len(envelope) < sleepEnvelopeOverhead || len(envelope) > sleepSignedOverhead+HardSleepPayloadCap {
		return nil, fmt.Errorf("%w: envelope length %d out of bounds", ErrSleepEnvelopeInvalid, len(envelope))
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}

	tsMs := time.Now().UnixMilli()
	digest := sha256.Sum256(envelope)
	digestB64 := ident.B64.EncodeToString(digest[:])
	sig := ed25519.Sign(id.id.SignPriv, SleepIngressPostMessage(deviceID, accountID, digestB64, tsMs))
	sigB64 := ident.B64.EncodeToString(sig)
	signPubB64 := ident.B64.EncodeToString(id.id.SignPub)

	bodyBytes, err := json.Marshal(sleepPostRequest{
		AccountID: accountID,
		DeviceID:  deviceID,
		Envelope:  ident.B64.EncodeToString(envelope),
		SignPub:   signPubB64,
		TS:        tsMs,
		Proof:     sigB64,
	})
	if err != nil {
		return nil, err
	}

	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	endpoint := base + "/v1/sleep-ingress/" + url.PathEscape(deviceID)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(bodyBytes))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("X-Pen-Account-Id", accountID)
	req.Header.Set("X-Pen-Timestamp", strconv.FormatInt(tsMs, 10))
	req.Header.Set("X-Pen-Signature", sigB64)
	req.Header.Set("X-Pen-Sign-Pub", signPubB64)

	hc := newSleepIngressHTTPClient(timeoutMs)
	resp, err := hc.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	respBody, err := io.ReadAll(io.LimitReader(resp.Body, maxSleepPostRespBytes+1))
	if err != nil {
		return nil, err
	}
	if len(respBody) > maxSleepPostRespBytes {
		return nil, errors.New("mobile: sleep ingress post response exceeds size bound")
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, fmt.Errorf("mobile: sleep ingress post answered %d: %s", resp.StatusCode, truncateSleepErrBody(respBody))
	}
	res := &SleepPostResult{
		StatusCode: resp.StatusCode,
		QueuedAtMs: tsMs,
	}
	if trimmed := bytes.TrimSpace(respBody); len(trimmed) > 0 {
		var parsed sleepPostResponse
		if err := strictjson.Unmarshal(trimmed, &parsed); err != nil {
			return nil, fmt.Errorf("mobile: malformed sleep ingress post response: %w", err)
		}
		if parsed.ID != "" && !validSleepEnvelopeID(parsed.ID) {
			return nil, errors.New("mobile: relay returned invalid sleep envelope id")
		}
		res.EnvelopeID = parsed.ID
		if parsed.QueuedAtMs > 0 {
			res.QueuedAtMs = parsed.QueuedAtMs
		}
	}
	return res, nil
}

// AckRelaySleepEnvelopes is the legacy unbound ACK. It fails explicitly because it cannot
// update a queue's replay state; use SleepIngressQueue.AckRelay with delivered digests.
func AckRelaySleepEnvelopes(id *Identity, baseURL, accountID, deviceID, ackIDsCSV string, timeoutMs int) error {
	return errors.New("mobile: unbound sleep ingress ACK is unsupported; use queue-bound ACK v2")
}

func ackRelaySleepEnvelopesCtx(parent context.Context, id *Identity, base, accountID, deviceID string, ids []string, timeoutMs int) error {
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	if parent == nil {
		parent = context.Background()
	}
	tsMs := time.Now().UnixMilli()
	canonicalCSV := strings.Join(ids, ",")
	sig := ed25519.Sign(id.id.SignPriv, SleepIngressAckMessage(deviceID, accountID, canonicalCSV, tsMs))
	sigB64 := ident.B64.EncodeToString(sig)
	signPubB64 := ident.B64.EncodeToString(id.id.SignPub)

	bodyBytes, err := json.Marshal(sleepAckRequest{
		AccountID: accountID,
		DeviceID:  deviceID,
		AckIDs:    ids,
		SignPub:   signPubB64,
		TS:        tsMs,
		Proof:     sigB64,
	})
	if err != nil {
		return err
	}

	ctx, cancel := context.WithTimeout(parent, time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	endpoint := base + "/v1/sleep-ingress/" + url.PathEscape(deviceID) + "/ack"
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(bodyBytes))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("X-Pen-Account-Id", accountID)
	req.Header.Set("X-Pen-Timestamp", strconv.FormatInt(tsMs, 10))
	req.Header.Set("X-Pen-Signature", sigB64)
	req.Header.Set("X-Pen-Sign-Pub", signPubB64)

	hc := newSleepIngressHTTPClient(timeoutMs)
	resp, err := hc.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	respBody, err := io.ReadAll(io.LimitReader(resp.Body, maxSleepPostRespBytes+1))
	if err != nil {
		return err
	}
	if resp.StatusCode == http.StatusOK || resp.StatusCode == http.StatusNoContent {
		return nil
	}
	return fmt.Errorf("mobile: sleep ingress ack answered %d: %s", resp.StatusCode, truncateSleepErrBody(respBody))
}

// PullFromRelay fetches a bounded batch of sealed envelopes from the relay-hosted sealed sleep-ingress
// queue at GET /v1/sleep-ingress/{deviceId}, independently verifies and decrypts each envelope with q's
// P-256 keypair and configured trusted Ed25519 senders (refusing to run unless at least one trusted
// sender is configured), rejects replayed envelope digests, and optionally acknowledges only the
// verified envelope IDs when autoAck is true. Callers should pass autoAck=false by default for
// at-least-once delivery and call q.AckRelay after persisting decrypted items idempotently by digest.
// autoAck is at-most-once: it acknowledges before returning payloads to the caller.
// A single malformed, tampered, replayed, or untrusted envelope never drops valid items. If autoAck
// fails after decryption succeeds, the decrypted items are still returned and AckError() carries the
// acknowledgement failure so callers never lose decrypted data and can retry acking.
func (q *SleepIngressQueue) PullFromRelay(id *Identity, baseURL, accountID, deviceID, cursor string, limit int, autoAck bool, timeoutMs int) (*SleepRelayPullResult, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	base, err := validSleepIngressBaseURL(baseURL)
	if err != nil {
		return nil, err
	}
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if !validPushDeviceID(deviceID) {
		return nil, errors.New("mobile: invalid sleep ingress device id")
	}
	if !validSleepCursor(cursor) {
		return nil, errors.New("mobile: invalid sleep ingress cursor")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}

	q.mu.Lock()
	if q.stopped {
		q.mu.Unlock()
		return nil, ErrSleepQueueStopped
	}
	if !q.authRequiredLocked() || len(q.trustedSenders) == 0 {
		q.mu.Unlock()
		return nil, ErrSleepAuthNotConfigured
	}
	qCtx := q.ctx
	maxDepth := q.maxDepth
	maxPayload := q.maxPayload
	q.mu.Unlock()
	if qCtx == nil {
		qCtx = context.Background()
	}

	if limit <= 0 || limit > maxDepth {
		limit = maxDepth
	}
	if limit > HardSleepQueueMaxDepth {
		limit = HardSleepQueueMaxDepth
	}

	tsMs := time.Now().UnixMilli()
	sig := ed25519.Sign(id.id.SignPriv, SleepIngressPullMessage(deviceID, accountID, cursor, limit, tsMs))
	sigB64 := ident.B64.EncodeToString(sig)
	signPubB64 := ident.B64.EncodeToString(id.id.SignPub)

	query := url.Values{}
	query.Set("limit", strconv.Itoa(limit))
	if cursor != "" {
		query.Set("cursor", cursor)
	}
	endpoint := base + "/v1/sleep-ingress/" + url.PathEscape(deviceID) + "?" + query.Encode()

	reqCtx, cancel := context.WithTimeout(qCtx, time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	req, err := http.NewRequestWithContext(reqCtx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("X-Pen-Account-Id", accountID)
	req.Header.Set("X-Pen-Timestamp", strconv.FormatInt(tsMs, 10))
	req.Header.Set("X-Pen-Signature", sigB64)
	req.Header.Set("X-Pen-Sign-Pub", signPubB64)

	hc := newSleepIngressHTTPClient(timeoutMs)
	resp, err := hc.Do(req)
	if err != nil {
		if q.isStopped() {
			return nil, ErrSleepQueueStopped
		}
		return nil, err
	}
	defer resp.Body.Close()
	respBody, err := io.ReadAll(io.LimitReader(resp.Body, maxSleepRelayRespBytes+1))
	if err != nil {
		if q.isStopped() {
			return nil, ErrSleepQueueStopped
		}
		return nil, err
	}
	if len(respBody) > maxSleepRelayRespBytes {
		return nil, errors.New("mobile: sleep ingress relay response exceeds size bound")
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, fmt.Errorf("mobile: sleep ingress pull answered %d: %s", resp.StatusCode, truncateSleepErrBody(respBody))
	}

	var parsed sleepRelayPullResponse
	if err := strictjson.Unmarshal(respBody, &parsed); err != nil {
		return nil, fmt.Errorf("mobile: malformed sleep ingress pull response: %w", err)
	}
	if len(parsed.Envelopes) > limit {
		return nil, fmt.Errorf("mobile: relay returned %d envelopes exceeding requested limit %d", len(parsed.Envelopes), limit)
	}

	res := &SleepRelayPullResult{
		items:           make([][]byte, 0, len(parsed.Envelopes)),
		envelopeIDs:     make([]string, 0, len(parsed.Envelopes)),
		senderPubs:      make([]string, 0, len(parsed.Envelopes)),
		envelopeDigests: make([]string, 0, len(parsed.Envelopes)),
		nextCursor:      parsed.NextCursor,
		hasMore:         parsed.HasMore,
	}
	maxEncodedLen := ident.B64.EncodedLen(sleepSignedOverhead + maxPayload)
	seenIDs := make(map[string]struct{}, len(parsed.Envelopes))

	for _, wireEnv := range parsed.Envelopes {
		if !validSleepEnvelopeID(wireEnv.ID) {
			res.rejected++
			res.lastErr = "mobile: invalid relay envelope id"
			continue
		}
		if _, dup := seenIDs[wireEnv.ID]; dup {
			res.rejected++
			res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
			res.lastErr = "mobile: duplicate relay envelope id"
			continue
		}
		seenIDs[wireEnv.ID] = struct{}{}

		if wireEnv.Envelope == "" || len(wireEnv.Envelope) > maxEncodedLen {
			res.rejected++
			res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
			res.lastErr = fmt.Sprintf("%s: encoded envelope size out of bounds", ErrSleepEnvelopeInvalid.Error())
			continue
		}
		raw, err := ident.B64.DecodeString(wireEnv.Envelope)
		if err != nil {
			res.rejected++
			res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
			res.lastErr = fmt.Sprintf("%s: invalid base64url encoding", ErrSleepEnvelopeInvalid.Error())
			continue
		}
		digest := sha256.Sum256(raw)

		q.mu.Lock()
		if q.stopped {
			q.mu.Unlock()
			zeroBytes(raw)
			for i := range res.items {
				zeroBytes(res.items[i])
			}
			return nil, ErrSleepQueueStopped
		}
		q.pruneConsumedLocked(time.Now())
		if q.isDigestSeenLocked(digest) {
			q.mu.Unlock()
			zeroBytes(raw)
			res.rejected++
			res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
			res.lastErr = ErrSleepEnvelopeReplay.Error()
			continue
		}
		if lease, exists := q.leases[digest]; exists {
			if lease.base != base || lease.account != accountID || lease.device != deviceID || lease.identity != id.SignPub() {
				q.mu.Unlock()
				zeroBytes(raw)
				res.rejected++
				res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
				res.lastErr = "mobile: sleep ingress lease belongs to another queue or identity"
				continue
			}
			if lease.acking || time.Now().Before(lease.until) {
				q.mu.Unlock()
				zeroBytes(raw)
				continue
			}
		}
		if len(q.leases) >= maxSleepSeenDigests {
			for d, lease := range q.leases {
				if !lease.acking && !time.Now().Before(lease.until) {
					delete(q.leases, d)
				}
			}
		}
		if len(q.leases) >= maxSleepSeenDigests {
			q.mu.Unlock()
			zeroBytes(raw)
			res.rejected++
			res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
			res.lastErr = "mobile: sleep ingress lease limit reached"
			continue
		}
		pt, senderPub, openErr := q.openEnvelopeLocked(raw)
		if openErr == nil {
			if q.leases == nil {
				q.leases = make(map[[sha256.Size]byte]sleepIngressLease)
			}
			duration := q.leaseDuration
			if duration == 0 {
				duration = defaultSleepIngressLease
			}
			q.leases[digest] = sleepIngressLease{base: base, account: accountID, device: deviceID, identity: id.SignPub(), relayID: wireEnv.ID, until: time.Now().Add(duration)}
		}
		q.mu.Unlock()
		zeroBytes(raw)

		if openErr != nil {
			res.rejected++
			res.rejectedIDs = append(res.rejectedIDs, wireEnv.ID)
			res.lastErr = openErr.Error()
			continue
		}
		res.items = append(res.items, pt)
		res.envelopeIDs = append(res.envelopeIDs, wireEnv.ID)
		res.senderPubs = append(res.senderPubs, ident.B64.EncodeToString(senderPub))
		res.envelopeDigests = append(res.envelopeDigests, ident.B64.EncodeToString(digest[:]))
	}

	if autoAck && len(res.envelopeIDs) > 0 {
		if q.isStopped() {
			for i := range res.items {
				zeroBytes(res.items[i])
			}
			return nil, ErrSleepQueueStopped
		}
		if err := q.AckRelay(id, base, accountID, deviceID, sleepDigestCSV(res.envelopeDigests), timeoutMs); err != nil {
			if q.isStopped() {
				for i := range res.items {
					zeroBytes(res.items[i])
				}
				return nil, ErrSleepQueueStopped
			}
			res.ackErr = err.Error()
		} else {
			res.ackedCount = len(res.envelopeIDs)
		}
	}
	return res, nil
}

func (q *SleepIngressQueue) isStopped() bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	return q.stopped
}

// SleepIngressClient binds a relay base URL, account ID, device ID, and timeout for repeated
// relay-hosted sealed sleep-ingress queue operations (PostEnvelope, Pull, Ack).
// All methods are gomobile-compatible.
type SleepIngressClient struct {
	baseURL   string
	accountID string
	deviceID  string
	timeoutMs int
}

// NewSleepIngressClient validates relay parameters and returns a reusable SleepIngressClient.
func NewSleepIngressClient(baseURL, accountID, deviceID string, timeoutMs int) (*SleepIngressClient, error) {
	base, err := validSleepIngressBaseURL(baseURL)
	if err != nil {
		return nil, err
	}
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if !validPushDeviceID(deviceID) {
		return nil, errors.New("mobile: invalid sleep ingress device id")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	return &SleepIngressClient{
		baseURL:   base,
		accountID: accountID,
		deviceID:  deviceID,
		timeoutMs: timeoutMs,
	}, nil
}

// PostEnvelope submits a sealed P-256 envelope to this client's relay-hosted sleep-ingress queue.
func (c *SleepIngressClient) PostEnvelope(id *Identity, envelope []byte) (*SleepPostResult, error) {
	if c == nil {
		return nil, errors.New("mobile: nil sleep ingress client")
	}
	return PostSealedSleepEnvelope(id, c.baseURL, c.accountID, c.deviceID, envelope, c.timeoutMs)
}

// Pull fetches, verifies, decrypts, and optionally acknowledges sealed envelopes using q's P-256 keypair.
func (c *SleepIngressClient) Pull(id *Identity, q *SleepIngressQueue, cursor string, limit int, autoAck bool) (*SleepRelayPullResult, error) {
	if c == nil {
		return nil, errors.New("mobile: nil sleep ingress client")
	}
	if q == nil {
		return nil, errors.New("mobile: sleep ingress queue is required")
	}
	return q.PullFromRelay(id, c.baseURL, c.accountID, c.deviceID, cursor, limit, autoAck, c.timeoutMs)
}

// Ack returns an explicit error because the legacy unbound ACK is unsupported.
// Use SleepIngressQueue.AckRelay (queue-bound ACK v2) with delivered digests instead.
func (c *SleepIngressClient) Ack(id *Identity, ackIDsCSV string) error {
	if c == nil {
		return errors.New("mobile: nil sleep ingress client")
	}
	return AckRelaySleepEnvelopes(id, c.baseURL, c.accountID, c.deviceID, ackIDsCSV, c.timeoutMs)
}
