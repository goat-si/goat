package mobile

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"sync"

	"github.com/goat-si/goat/apps/pen/internal/ident"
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

// SleepIngressQueue holds a P-256 keypair and a bounded FIFO queue of encrypted envelopes received
// while the phone is asleep or backgrounded. Envelopes are decrypted on wake via Drain / DrainNext.
// Stop clears queued buffers and performs best-effort zeroing of our raw key byte slices (note
// that Go's standard crypto/ecdh.PrivateKey retains an internal scalar copy until GC).
type SleepIngressQueue struct {
	mu             sync.Mutex
	priv           *ecdh.PrivateKey
	privBytes      []byte
	pubBytes       []byte
	maxDepth       int
	maxPayload     int
	queue          [][]byte
	trustedSenders map[string]struct{}
	requireAuth    bool
	stopped        bool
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
	return &SleepIngressQueue{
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
	return &SleepIngressQueue{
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

func (q *SleepIngressQueue) openEnvelopeLocked(envelope []byte) ([]byte, error) {
	if q.stopped || q.priv == nil {
		return nil, ErrSleepQueueStopped
	}
	ver, senderPub, ephPubBytes, nonce, ct, err := q.validateEnvelopeLocked(envelope)
	if err != nil {
		return nil, err
	}
	ephPub, err := ecdh.P256().NewPublicKey(ephPubBytes)
	if err != nil {
		return nil, fmt.Errorf("%w: invalid ephemeral key", ErrSleepEnvelopeInvalid)
	}
	shared, err := q.priv.ECDH(ephPub)
	if err != nil {
		return nil, fmt.Errorf("%w: ecdh failed", ErrSleepEnvelopeInvalid)
	}
	defer zeroBytes(shared)

	aesKey, err := deriveSleepAEADKey(shared, ephPubBytes, q.pubBytes)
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
	var aad []byte
	if ver == sleepEnvelopeVersionSigned {
		aad = sleepSignedEnvelopeAAD(senderPub, ephPubBytes, q.pubBytes)
	} else {
		aad = sleepEnvelopeAAD(ephPubBytes, q.pubBytes)
	}
	pt, err := gcm.Open(nil, nonce, ct, aad)
	if err != nil {
		return nil, fmt.Errorf("%w: authentication failed", ErrSleepEnvelopeInvalid)
	}
	if len(pt) > q.maxPayload {
		zeroBytes(pt)
		return nil, fmt.Errorf("%w: plaintext exceeds payload cap", ErrSleepEnvelopeInvalid)
	}
	return pt, nil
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
	return q.openEnvelopeLocked(env)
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
		pt, err := q.openEnvelopeLocked(env)
		if err != nil {
			res.rejected++
			res.lastErr = err.Error()
			continue
		}
		res.items = append(res.items, pt)
	}
	return res, nil
}

// Stop performs best-effort zeroing of raw P-256 key byte slices and all queued envelopes,
// preventing future use. Note: Go's standard crypto/ecdh.PrivateKey retains an internal scalar copy
// until garbage-collected, so priv is nil'd and our raw slices are zeroed immediately.
func (q *SleepIngressQueue) Stop() {
	q.mu.Lock()
	defer q.mu.Unlock()
	q.stopped = true
	zeroBytes(q.privBytes)
	zeroBytes(q.pubBytes)
	q.priv = nil
	clear(q.trustedSenders)
	q.trustedSenders = nil
	for i := range q.queue {
		zeroBytes(q.queue[i])
		q.queue[i] = nil
	}
	q.queue = nil
}
