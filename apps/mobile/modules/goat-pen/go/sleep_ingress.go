package penbridge

import (
	"encoding/base64"
	"encoding/json"
	"errors"
	"sync"

	"github.com/goat-si/goat/apps/pen/mobile"
)

var b64URL = base64.RawURLEncoding

// SleepIngress wraps a mobile.SleepIngressQueue for Swift and Kotlin handle management.
type SleepIngress struct {
	mu      sync.Mutex
	queue   *mobile.SleepIngressQueue
	stopped bool
}

// CreateSleepIngress generates a fresh P-256 sleep-ingress keypair and queue.
func CreateSleepIngress(maxDepth, maxPayload int) (*SleepIngress, error) {
	q, err := mobile.NewSleepIngressQueue(maxDepth, maxPayload)
	if err != nil {
		return nil, err
	}
	return &SleepIngress{queue: q}, nil
}

// RestoreSleepIngress accepts a legacy 32-byte private scalar or an exported v2 state.
func RestoreSleepIngress(privateKey []byte, maxDepth, maxPayload int) (*SleepIngress, error) {
	q, err := mobile.SleepIngressQueueFromState(privateKey, maxDepth, maxPayload)
	if err != nil {
		return nil, err
	}
	return &SleepIngress{queue: q}, nil
}

// ExportState includes the private key and replay state; persist it securely after ACK.
func (s *SleepIngress) ExportState() ([]byte, error) {
	q, err := s.activeQueue()
	if err != nil {
		return nil, err
	}
	return q.ExportState()
}

// SetRelayLeaseDuration configures the lease duration in milliseconds.
func (s *SleepIngress) SetRelayLeaseDuration(ms int) error {
	q, err := s.activeQueue()
	if err != nil {
		return err
	}
	return q.SetRelayLeaseDuration(ms)
}

// ReleaseRelayLease allows an unconsumed digest to be redelivered immediately.
func (s *SleepIngress) ReleaseRelayLease(digest string) error {
	q, err := s.activeQueue()
	if err != nil {
		return err
	}
	return q.ReleaseRelayLease(digest)
}

// AckSleepIngressRelayV2 binds an ACK to the ingress queue and its leased digest IDs.
// Apply idempotently using the digest and persist before ACK; persist ExportState after ACK.
func AckSleepIngressRelayV2(ingress *SleepIngress, id *mobile.Identity, baseURL, accountID, deviceID, digestCSV string, timeoutMs int) error {
	if ingress == nil {
		return errors.New("penbridge: sleep ingress is required")
	}
	q, err := ingress.activeQueue()
	if err != nil {
		return err
	}
	return q.AckRelay(id, baseURL, accountID, deviceID, digestCSV, timeoutMs)
}

func (s *SleepIngress) activeQueue() (*mobile.SleepIngressQueue, error) {
	s.mu.Lock()
	q := s.queue
	stopped := s.stopped
	s.mu.Unlock()
	if stopped || q == nil {
		return nil, mobile.ErrSleepQueueStopped
	}
	return q, nil
}

// PublicKey returns a copy of the 65-byte uncompressed P-256 public key (nil after Stop).
func (s *SleepIngress) PublicKey() []byte {
	q, err := s.activeQueue()
	if err != nil {
		return nil
	}
	return q.PublicKey()
}

// PublicKeyBase64 returns the unpadded base64url-encoded uncompressed P-256 public key ("" after Stop).
func (s *SleepIngress) PublicKeyBase64() string {
	q, err := s.activeQueue()
	if err != nil {
		return ""
	}
	return q.PublicKeyBase64()
}

// PrivateKey returns a copy of the 32-byte P-256 private scalar for keychain persistence (nil after Stop).
func (s *SleepIngress) PrivateKey() []byte {
	q, err := s.activeQueue()
	if err != nil {
		return nil
	}
	return q.PrivateKey()
}

// PendingCount returns the number of locally buffered envelopes awaiting drain.
func (s *SleepIngress) PendingCount() int {
	q, err := s.activeQueue()
	if err != nil {
		return 0
	}
	return q.PendingCount()
}

// AddTrustedSender authorizes a 32-byte Ed25519 public key to send signed sleep-ingress envelopes.
func (s *SleepIngress) AddTrustedSender(ed25519Pub []byte) error {
	q, err := s.activeQueue()
	if err != nil {
		return err
	}
	return q.AddTrustedSender(ed25519Pub)
}

// SetRequireAuth configures whether every envelope must carry a valid Ed25519 signature from a trusted sender.
func (s *SleepIngress) SetRequireAuth(require bool) error {
	q, err := s.activeQueue()
	if err != nil {
		return err
	}
	q.RequireAuthenticatedSender(require)
	return nil
}

// EnqueueEncrypted validates and buffers an encrypted sleep envelope in the local queue.
func (s *SleepIngress) EnqueueEncrypted(envelope []byte) error {
	q, err := s.activeQueue()
	if err != nil {
		return err
	}
	return q.EnqueueEncrypted(envelope)
}

// OpenEnvelope verifies and decrypts a single sealed P-256 envelope directly.
func (s *SleepIngress) OpenEnvelope(envelope []byte) ([]byte, error) {
	q, err := s.activeQueue()
	if err != nil {
		return nil, err
	}
	return q.OpenSealedEnvelope(envelope)
}

// OpenEnvelopeBase64 decodes an unpadded base64url sealed envelope, verifies it, and returns plaintext bytes.
func (s *SleepIngress) OpenEnvelopeBase64(envelopeB64 string) ([]byte, error) {
	q, err := s.activeQueue()
	if err != nil {
		return nil, err
	}
	return q.OpenSealedEnvelopeBase64(envelopeB64)
}

type sleepDrainJSON struct {
	Items         []string `json:"items"`
	RejectedCount int      `json:"rejectedCount"`
	LastError     string   `json:"lastError"`
}

// DrainJSON pops and decrypts all locally queued envelopes, returning base64url payloads and rejection stats as JSON.
func (s *SleepIngress) DrainJSON() (string, error) {
	q, err := s.activeQueue()
	if err != nil {
		return "", err
	}
	res, err := q.Drain()
	if err != nil {
		return "", err
	}
	items := make([]string, 0, res.Count())
	for i := 0; i < res.Count(); i++ {
		items = append(items, b64URL.EncodeToString(res.Item(i)))
	}
	raw, err := json.Marshal(sleepDrainJSON{
		Items:         items,
		RejectedCount: res.RejectedCount(),
		LastError:     res.LastError(),
	})
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

type sleepRelayItemJSON struct {
	ID             string `json:"id"`
	Payload        string `json:"payload"`
	SenderPub      string `json:"senderPub"`
	EnvelopeDigest string `json:"envelopeDigest"`
}

type sleepRelayPullJSON struct {
	Items         []sleepRelayItemJSON `json:"items"`
	RejectedIDs   []string             `json:"rejectedIds"`
	RejectedCount int                  `json:"rejectedCount"`
	LastError     string               `json:"lastError"`
	NextCursor    string               `json:"nextCursor"`
	HasMore       bool                 `json:"hasMore"`
	AckedCount    int                  `json:"ackedCount"`
	AckError      string               `json:"ackError"`
}

// PullFromRelayJSON fetches, verifies, decrypts, and optionally acknowledges sealed envelopes from the relay-hosted
// sleep-ingress queue, returning structured JSON with base64url-encoded decrypted payloads.
func (s *SleepIngress) PullFromRelayJSON(id *mobile.Identity, baseURL, accountID, deviceID, cursor string, limit int, autoAck bool, timeoutMs int) (string, error) {
	if id == nil {
		return "", errors.New("penbridge: identity is required")
	}
	q, err := s.activeQueue()
	if err != nil {
		return "", err
	}
	res, err := q.PullFromRelay(id, baseURL, accountID, deviceID, cursor, limit, autoAck, timeoutMs)
	if err != nil {
		return "", err
	}
	out := sleepRelayPullJSON{
		Items:         make([]sleepRelayItemJSON, 0, res.Count()),
		RejectedIDs:   make([]string, 0, res.RejectedCount()),
		RejectedCount: res.RejectedCount(),
		LastError:     res.LastError(),
		NextCursor:    res.NextCursor(),
		HasMore:       res.HasMore(),
		AckedCount:    res.AckedCount(),
		AckError:      res.AckError(),
	}
	for i := 0; i < res.Count(); i++ {
		out.Items = append(out.Items, sleepRelayItemJSON{
			ID:             res.EnvelopeID(i),
			Payload:        b64URL.EncodeToString(res.Item(i)),
			SenderPub:      res.SenderPub(i),
			EnvelopeDigest: res.EnvelopeDigest(i),
		})
	}
	for i := 0; ; i++ {
		rejID := res.RejectedID(i)
		if rejID == "" {
			break
		}
		out.RejectedIDs = append(out.RejectedIDs, rejID)
	}
	raw, err := json.Marshal(out)
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// PullSleepIngressFromRelayJSON is a package-level wrapper around SleepIngress.PullFromRelayJSON so Swift invokes
// it as a plain C function (PenbridgePullSleepIngressFromRelayJSON), avoiding ObjC selector preposition splitting
// differences across Xcode versions.
func PullSleepIngressFromRelayJSON(ingress *SleepIngress, id *mobile.Identity, baseURL, accountID, deviceID, cursor string, limit int, autoAck bool, timeoutMs int) (string, error) {
	if ingress == nil {
		return "", errors.New("penbridge: sleep ingress is required")
	}
	return ingress.PullFromRelayJSON(id, baseURL, accountID, deviceID, cursor, limit, autoAck, timeoutMs)
}

// Stop cancels in-flight pulls and zeroes the underlying P-256 key material and buffered envelopes.
func (s *SleepIngress) Stop() {
	s.mu.Lock()
	if s.stopped {
		s.mu.Unlock()
		return
	}
	s.stopped = true
	q := s.queue
	s.queue = nil
	s.mu.Unlock()
	if q != nil {
		q.Stop()
	}
}

// AckSleepIngressRelay acknowledges comma-separated envelope IDs on the relay-hosted sealed sleep-ingress queue.
func AckSleepIngressRelay(id *mobile.Identity, baseURL, accountID, deviceID, ackIDsCSV string, timeoutMs int) error {
	if id == nil {
		return errors.New("penbridge: identity is required")
	}
	return mobile.AckRelaySleepEnvelopes(id, baseURL, accountID, deviceID, ackIDsCSV, timeoutMs)
}

type sleepPostJSON struct {
	EnvelopeID string `json:"envelopeId"`
	StatusCode int    `json:"statusCode"`
	QueuedAtMs int64  `json:"queuedAtMs"`
}

// PostSealedSleepEnvelopeJSON submits a sealed P-256 envelope to the relay-hosted queue and returns JSON metadata.
func PostSealedSleepEnvelopeJSON(id *mobile.Identity, baseURL, accountID, deviceID string, envelope []byte, timeoutMs int) (string, error) {
	if id == nil {
		return "", errors.New("penbridge: identity is required")
	}
	res, err := mobile.PostSealedSleepEnvelope(id, baseURL, accountID, deviceID, envelope, timeoutMs)
	if err != nil {
		return "", err
	}
	raw, err := json.Marshal(sleepPostJSON{
		EnvelopeID: res.EnvelopeID,
		StatusCode: res.StatusCode,
		QueuedAtMs: res.QueuedAtMs,
	})
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// SealSleepEnvelope encrypts plaintext for recipientPub (65-byte uncompressed P-256 public key).
func SealSleepEnvelope(recipientPub, plaintext []byte) ([]byte, error) {
	return mobile.SealSleepEnvelope(recipientPub, plaintext)
}

// SealSleepEnvelopeSigned encrypts plaintext for recipientPub and signs the envelope with sender's Ed25519 key.
func SealSleepEnvelopeSigned(recipientPub []byte, sender *mobile.Identity, plaintext []byte) ([]byte, error) {
	if sender == nil {
		return nil, errors.New("penbridge: sender identity is required")
	}
	return mobile.SealSleepEnvelopeSigned(recipientPub, sender, plaintext)
}
