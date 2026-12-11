package penbridge

import (
	"encoding/json"
	"errors"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// Offline outbox error codes: every error the OfflineOutbox handle returns starts with one of them,
// so Swift and Kotlin reject the JS promise with the code and JS never reads error text.
const (
	OfflineRevokedCode         = "ERR_OFFLINE_REVOKED"
	SealedKeyLostCode          = "ERR_SEALED_KEY_LOST"
	OfflineAlreadyAnsweredCode = "ERR_OFFLINE_ALREADY_ANSWERED"
	OfflineQueueFullCode       = "ERR_OFFLINE_QUEUE_FULL"
	OfflinePayloadTooLargeCode = "ERR_OFFLINE_PAYLOAD_TOO_LARGE"
	OfflineReplayCode          = "ERR_OFFLINE_REPLAY"
	OfflineExpiredCode         = "ERR_OFFLINE_EXPIRED"
	OfflineUntrustedCode       = "ERR_OFFLINE_UNTRUSTED"
	OfflineTamperedCode        = "ERR_OFFLINE_TAMPERED"
	OfflineMisaddressedCode    = "ERR_OFFLINE_MISADDRESSED"
	OfflineNoUplinkKeyCode     = "ERR_OFFLINE_NO_UPLINK_KEY"
	OfflineStaleKeyCode        = "ERR_OFFLINE_STALE_KEY"
	OfflineUnknownLeaseCode    = "ERR_OFFLINE_UNKNOWN_LEASE"
	OfflineInvalidCode         = "ERR_OFFLINE_INVALID"
)

var offlineErrorCodes = []struct {
	err  error
	code string
}{
	{mobile.ErrOfflineRevoked, OfflineRevokedCode},
	{mobile.ErrSealedKeyLost, SealedKeyLostCode},
	{mobile.ErrOfflineAlreadyAnswered, OfflineAlreadyAnsweredCode},
	{mobile.ErrOfflineQueueFull, OfflineQueueFullCode},
	{mobile.ErrOfflinePayloadTooLarge, OfflinePayloadTooLargeCode},
	{mobile.ErrOfflineReplay, OfflineReplayCode},
	{mobile.ErrOfflineExpired, OfflineExpiredCode},
	{mobile.ErrOfflineUntrusted, OfflineUntrustedCode},
	{mobile.ErrOfflineTampered, OfflineTamperedCode},
	{mobile.ErrOfflineMisaddressed, OfflineMisaddressedCode},
	{mobile.ErrOfflineNoUplinkKey, OfflineNoUplinkKeyCode},
	{mobile.ErrOfflineStaleKey, OfflineStaleKeyCode},
	{mobile.ErrOfflineUnknownLease, OfflineUnknownLeaseCode},
	{mobile.ErrOfflineEnvelopeInvalid, OfflineInvalidCode},
}

type codedOfflineError struct {
	code string
	err  error
}

func (e *codedOfflineError) Error() string { return e.code + ": " + e.err.Error() }
func (e *codedOfflineError) Unwrap() error { return e.err }

func offlineErr(err error) error {
	if err == nil {
		return nil
	}
	for _, c := range offlineErrorCodes {
		if errors.Is(err, c.err) {
			return &codedOfflineError{code: c.code, err: err}
		}
	}
	return err
}

// OfflineErrorCode returns the ERR_OFFLINE_* (or ERR_SEALED_KEY_LOST) code of err, or "".
func OfflineErrorCode(err error) string {
	var coded *codedOfflineError
	if errors.As(err, &coded) {
		return coded.code
	}
	return ""
}

// OfflineOutbox wraps mobile.OfflineOutbox for Swift and Kotlin handle management.
type OfflineOutbox struct {
	box *mobile.OfflineOutbox
}

// CreateOfflineOutbox makes the outbox for one paired host (see mobile.NewOfflineOutbox).
func CreateOfflineOutbox(deviceID, hostNodeID string, recipientPriv []byte, id *mobile.Identity, hostSignPub []byte, maxDepth, maxPayload int) (*OfflineOutbox, error) {
	box, err := mobile.NewOfflineOutbox(deviceID, hostNodeID, recipientPriv, id, hostSignPub, maxDepth, maxPayload)
	if err != nil {
		return nil, offlineErr(err)
	}
	return &OfflineOutbox{box: box}, nil
}

// RestoreOfflineOutbox opens sealed state with the Keychain data key; a missing or wrong key fails with
// ERR_SEALED_KEY_LOST and the app wipes the sealed state and writes a tombstone.
func RestoreOfflineOutbox(sealed, dek []byte, id *mobile.Identity) (*OfflineOutbox, error) {
	box, err := mobile.RestoreOfflineOutbox(sealed, dek, id)
	if err != nil {
		return nil, offlineErr(err)
	}
	return &OfflineOutbox{box: box}, nil
}

// RecipientPublicKeyBase64 is the unpadded base64url P-256 key the host seals to ("" once revoked).
func (o *OfflineOutbox) RecipientPublicKeyBase64() string {
	pub := o.box.RecipientPublicKey()
	if pub == nil {
		return ""
	}
	return b64URL.EncodeToString(pub)
}

type offlineDownlinkJSON struct {
	Kind      int    `json:"kind"`
	RequestID string `json:"requestId"`
	Sequence  int64  `json:"sequence"`
	Payload   string `json:"payload,omitempty"`
}

// OpenDownlinkJSON opens an unpadded base64url host envelope: {kind, requestId, sequence, payload}
// (payload base64url, absent for a key grant).
func (o *OfflineOutbox) OpenDownlinkJSON(envelopeB64 string, nowMs int64) (string, error) {
	env, err := b64URL.DecodeString(envelopeB64)
	if err != nil {
		return "", offlineErr(mobile.ErrOfflineEnvelopeInvalid)
	}
	d, err := o.box.OpenDownlink(env, nowMs)
	if err != nil {
		return "", offlineErr(err)
	}
	out := offlineDownlinkJSON{Kind: d.Kind(), RequestID: d.RequestID(), Sequence: d.Sequence()}
	if p := d.Payload(); p != nil {
		out.Payload = b64URL.EncodeToString(p)
	}
	raw, err := json.Marshal(out)
	return string(raw), err
}

// CommitDownlink records a message as applied after the app applied and persisted it (then export
// the sealed state and ack the host); its redelivery is then ERR_OFFLINE_REPLAY.
func (o *OfflineOutbox) CommitDownlink(seq int64) error { return offlineErr(o.box.CommitDownlink(seq)) }

// EnqueueApproval seals and queues an approval; the first answer for a request wins.
func (o *OfflineOutbox) EnqueueApproval(requestID string, payload []byte, ttlMs, nowMs int64) (int64, error) {
	seq, err := o.box.EnqueueApproval(requestID, payload, ttlMs, nowMs)
	return seq, offlineErr(err)
}

type offlineLeaseItemJSON struct {
	Sequence  int64  `json:"sequence"`
	RequestID string `json:"requestId"`
	Envelope  string `json:"envelope"`
}

type offlineLeaseJSON struct {
	Token string                 `json:"token"`
	Items []offlineLeaseItemJSON `json:"items"`
}

// LeaseJSON leases queued approvals: {token, items: [{sequence, requestId, envelope (base64url)}]}.
func (o *OfflineOutbox) LeaseJSON(max int, leaseMs, nowMs int64) (string, error) {
	l, err := o.box.Lease(max, leaseMs, nowMs)
	if err != nil {
		return "", offlineErr(err)
	}
	out := offlineLeaseJSON{Token: l.Token(), Items: make([]offlineLeaseItemJSON, 0, l.Count())}
	for i := range l.Count() {
		out.Items = append(out.Items, offlineLeaseItemJSON{Sequence: l.Sequence(i), RequestID: l.RequestID(i), Envelope: b64URL.EncodeToString(l.Envelope(i))})
	}
	raw, err := json.Marshal(out)
	return string(raw), err
}

// Ack removes delivered approvals (comma-separated sequences) while the lease holds.
func (o *OfflineOutbox) Ack(token, seqCSV string, nowMs int64) (int, error) {
	n, err := o.box.Ack(token, seqCSV, nowMs)
	return n, offlineErr(err)
}

// Release returns a lease's approvals to the queue.
func (o *OfflineOutbox) Release(token string) int { return o.box.Release(token) }

// Purge drops expired approvals.
func (o *OfflineOutbox) Purge(nowMs int64) int { return o.box.Purge(nowMs) }

// PendingCount is the number of queued approvals.
func (o *OfflineOutbox) PendingCount() int { return o.box.PendingCount() }

// ExportSealedState seals the outbox under the 32-byte Keychain data key.
func (o *OfflineOutbox) ExportSealedState(dek []byte) ([]byte, error) {
	sealed, err := o.box.ExportSealedState(dek)
	return sealed, offlineErr(err)
}

// Revoke fails the outbox closed (close 4401, a lost data key) and returns the tombstone JSON.
func (o *OfflineOutbox) Revoke(reason string, nowMs int64) string { return o.box.Revoke(reason, nowMs) }
