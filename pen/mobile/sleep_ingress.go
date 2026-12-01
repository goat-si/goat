package mobile

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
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

	sleepEnvelopeVersion  byte = 1
	p256UncompressedLen        = 65
	sleepGCMNonceLen           = 12
	sleepGCMTagLen             = 16
	sleepEnvelopeOverhead      = 1 + p256UncompressedLen + sleepGCMNonceLen + sleepGCMTagLen
	sleepIngressHKDFInfo       = "pen-sleep-ingress-p256-v1"
)

var (
	// ErrSleepQueueFull is returned when EnqueueEncrypted hits the queue's max depth.
	ErrSleepQueueFull = errors.New("mobile: sleep ingress queue is full")
	// ErrSleepQueueStopped is returned when an operation is attempted after Stop.
	ErrSleepQueueStopped = errors.New("mobile: sleep ingress queue stopped")
	// ErrSleepEnvelopeInvalid is returned for malformed, oversized, or tampered envelopes.
	ErrSleepEnvelopeInvalid = errors.New("mobile: invalid sleep ingress envelope")
)

// SleepDrainResult holds decrypted messages drained from a SleepIngressQueue.
// All methods are gomobile-compatible.
type SleepDrainResult struct {
	items [][]byte
}

// Count returns the number of decrypted payloads drained.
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

// SleepIngressQueue holds a P-256 keypair and a bounded FIFO queue of encrypted envelopes received
// while the phone is asleep or backgrounded. Envelopes are decrypted on wake via Drain / DrainNext,
// and Stop explicitly zeroes the P-256 private key bytes and all queued buffers.
type SleepIngressQueue struct {
	mu         sync.Mutex
	priv       *ecdh.PrivateKey
	privBytes  []byte
	pubBytes   []byte
	maxDepth   int
	maxPayload int
	queue      [][]byte
	stopped    bool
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

// SealSleepEnvelope encrypts plaintext for recipientPub (65-byte uncompressed P-256 public key)
// using ephemeral P-256 ECDH + HKDF-SHA256 + AES-256-GCM.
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

// EnqueueEncrypted validates and buffers an encrypted sleep envelope while asleep.
func (q *SleepIngressQueue) EnqueueEncrypted(envelope []byte) error {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return ErrSleepQueueStopped
	}
	maxEnvLen := sleepEnvelopeOverhead + q.maxPayload
	if len(envelope) < sleepEnvelopeOverhead || len(envelope) > maxEnvLen {
		return fmt.Errorf("%w: envelope length %d out of bounds", ErrSleepEnvelopeInvalid, len(envelope))
	}
	if envelope[0] != sleepEnvelopeVersion {
		return fmt.Errorf("%w: unsupported version %d", ErrSleepEnvelopeInvalid, envelope[0])
	}
	if _, err := ecdh.P256().NewPublicKey(envelope[1 : 1+p256UncompressedLen]); err != nil {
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
	if len(envelope) < sleepEnvelopeOverhead || envelope[0] != sleepEnvelopeVersion {
		return nil, ErrSleepEnvelopeInvalid
	}
	ephPubBytes := envelope[1 : 1+p256UncompressedLen]
	nonce := envelope[1+p256UncompressedLen : 1+p256UncompressedLen+sleepGCMNonceLen]
	ct := envelope[1+p256UncompressedLen+sleepGCMNonceLen:]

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
	pt, err := gcm.Open(nil, nonce, ct, sleepEnvelopeAAD(ephPubBytes, q.pubBytes))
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

// Drain pops and decrypts every queued envelope in FIFO order. If any envelope fails decryption,
// all remaining envelopes in the drained batch are wiped and the error is returned.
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
	items := make([][]byte, 0, len(batch))
	for _, env := range batch {
		pt, err := q.openEnvelopeLocked(env)
		if err != nil {
			for i := range items {
				zeroBytes(items[i])
			}
			return nil, err
		}
		items = append(items, pt)
	}
	return &SleepDrainResult{items: items}, nil
}

// Stop explicitly zeroes the P-256 private key bytes and all queued envelopes, preventing future use.
func (q *SleepIngressQueue) Stop() {
	q.mu.Lock()
	defer q.mu.Unlock()
	q.stopped = true
	zeroBytes(q.privBytes)
	zeroBytes(q.pubBytes)
	q.priv = nil
	for i := range q.queue {
		zeroBytes(q.queue[i])
		q.queue[i] = nil
	}
	q.queue = nil
}
