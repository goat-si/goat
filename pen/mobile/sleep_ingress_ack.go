package mobile

import (
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/strictjson"
)

const defaultSleepIngressLease = 30 * time.Second
const sleepIngressConsumedTTL = 30 * 24 * time.Hour
const maxSleepIngressStateBytes = 1 << 20

type sleepIngressLease struct {
	base, account, device, identity, relayID string
	until                                    time.Time
	acking                                   bool
}

type sleepIngressState struct {
	Version    int                    `json:"version"`
	PrivateKey []byte                 `json:"privateKey"`
	Consumed   []sleepIngressConsumed `json:"consumed"`
}
type sleepIngressConsumed struct {
	Digest string `json:"digest"`
	At     int64  `json:"at"`
}

// ExportState returns secret key material and the bounded consumed-digest set. Store it securely
// after an ACK and restore it on restart. Replay history retains at most 4096 digests for 30 days.
// A consumer must atomically record its own application
// keyed by EnvelopeDigest before ACK: state export is not a transaction with the consumer.
func (q *SleepIngressQueue) ExportState() ([]byte, error) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return nil, ErrSleepQueueStopped
	}
	q.pruneConsumedLocked(time.Now())
	state := sleepIngressState{Version: 2, PrivateKey: append([]byte(nil), q.privBytes...), Consumed: make([]sleepIngressConsumed, 0, len(q.seenDigestOrder))}
	for _, digest := range q.seenDigestOrder {
		state.Consumed = append(state.Consumed, sleepIngressConsumed{Digest: ident.B64.EncodeToString(digest[:]), At: q.seenAt[digest]})
	}
	return json.Marshal(state)
}

// SleepIngressQueueFromState restores an exported v2 state or a legacy raw 32-byte private key.
func SleepIngressQueueFromState(raw []byte, maxDepth, maxPayload int) (*SleepIngressQueue, error) {
	if len(raw) == 32 {
		return SleepIngressQueueFromPrivateKey(raw, maxDepth, maxPayload)
	}
	if len(raw) > maxSleepIngressStateBytes {
		return nil, errors.New("mobile: sleep ingress state exceeds size bound")
	}
	var state sleepIngressState
	if err := strictjson.Unmarshal(raw, &state); err != nil {
		return nil, fmt.Errorf("mobile: invalid sleep ingress state: %w", err)
	}
	if state.Version != 2 || len(state.Consumed) > maxSleepSeenDigests {
		return nil, errors.New("mobile: unsupported or oversized sleep ingress state")
	}
	q, err := SleepIngressQueueFromPrivateKey(state.PrivateKey, maxDepth, maxPayload)
	if err != nil {
		return nil, err
	}
	now := time.Now()
	for _, item := range state.Consumed {
		b, err := ident.B64.DecodeString(item.Digest)
		if err != nil || len(b) != sha256.Size || item.At <= 0 {
			q.Stop()
			return nil, errors.New("mobile: invalid consumed digest")
		}
		if item.At > now.UnixMilli() {
			item.At = now.UnixMilli()
		}
		var digest [sha256.Size]byte
		copy(digest[:], b)
		if q.isDigestSeenLocked(digest) {
			q.Stop()
			return nil, errors.New("mobile: duplicate consumed digest")
		}
		if now.Sub(time.UnixMilli(item.At)) >= sleepIngressConsumedTTL {
			continue
		}
		q.recordDigestLocked(digest)
		q.seenAt[digest] = item.At
	}
	return q, nil
}

func (q *SleepIngressQueue) pruneConsumedLocked(now time.Time) {
	kept := q.seenDigestOrder[:0]
	for _, digest := range q.seenDigestOrder {
		if now.Sub(time.UnixMilli(q.seenAt[digest])) >= sleepIngressConsumedTTL {
			delete(q.seenDigests, digest)
			delete(q.seenAt, digest)
		} else {
			kept = append(kept, digest)
		}
	}
	q.seenDigestOrder = kept
}

// SetRelayLeaseDuration configures how long a delivered item remains leased; zero uses 30 seconds.
func (q *SleepIngressQueue) SetRelayLeaseDuration(ms int) error {
	if ms < 0 || ms > 3600000 {
		return errors.New("mobile: invalid sleep ingress lease duration")
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return ErrSleepQueueStopped
	}
	q.leaseDuration = time.Duration(ms) * time.Millisecond
	return nil
}

// ReleaseRelayLease makes a delivered digest immediately eligible for redelivery.
func (q *SleepIngressQueue) ReleaseRelayLease(digestB64 string) error {
	b, err := ident.B64.DecodeString(digestB64)
	if err != nil || len(b) != sha256.Size {
		return errors.New("mobile: invalid sleep ingress digest")
	}
	var digest [sha256.Size]byte
	copy(digest[:], b)
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return ErrSleepQueueStopped
	}
	lease, ok := q.leases[digest]
	if !ok || lease.acking {
		return errors.New("mobile: sleep ingress lease not available")
	}
	lease.until = time.Time{}
	q.leases[digest] = lease
	return nil
}

// AckRelay acknowledges delivered digest IDs for this queue and identity. Call only after the
// consumer has durably applied each item idempotently using EnvelopeDigest as its stable ID.
func (q *SleepIngressQueue) AckRelay(id *Identity, baseURL, accountID, deviceID, digestCSV string, timeoutMs int) error {
	if id == nil || id.id == nil {
		return errors.New("mobile: identity is required")
	}
	base, err := validSleepIngressBaseURL(baseURL)
	if err != nil {
		return err
	}
	ids, err := parseSleepAckIDs(digestCSV)
	if err != nil {
		return err
	}
	q.ackMu.Lock()
	defer q.ackMu.Unlock()
	q.mu.Lock()
	if q.stopped {
		q.mu.Unlock()
		return ErrSleepQueueStopped
	}
	digests := make([][sha256.Size]byte, 0, len(ids))
	relayIDs := make([]string, 0, len(ids))
	for _, item := range ids {
		b, err := ident.B64.DecodeString(item)
		if err != nil || len(b) != sha256.Size {
			q.mu.Unlock()
			return errors.New("mobile: invalid sleep ingress digest")
		}
		var d [sha256.Size]byte
		copy(d[:], b)
		if q.isDigestSeenLocked(d) {
			continue
		}
		lease, ok := q.leases[d]
		if !ok || lease.base != base || lease.account != accountID || lease.device != deviceID || lease.identity != id.SignPub() {
			q.mu.Unlock()
			return errors.New("mobile: sleep ingress lease belongs to another queue or identity")
		}
		digests = append(digests, d)
		relayIDs = append(relayIDs, lease.relayID)
	}
	if len(digests) == 0 {
		q.mu.Unlock()
		return nil
	}
	for _, d := range digests {
		lease := q.leases[d]
		lease.acking = true
		q.leases[d] = lease
	}
	ctx := q.ctx
	q.mu.Unlock()
	err = ackRelaySleepEnvelopesCtx(ctx, id, base, accountID, deviceID, relayIDs, timeoutMs)
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.stopped {
		return ErrSleepQueueStopped
	}
	for _, d := range digests {
		if err == nil {
			q.recordDigestLocked(d)
			delete(q.leases, d)
		} else {
			lease := q.leases[d]
			lease.acking = false
			lease.until = time.Time{}
			q.leases[d] = lease
		}
	}
	return err
}

func sleepDigestCSV(digests []string) string { return strings.Join(digests, ",") }
