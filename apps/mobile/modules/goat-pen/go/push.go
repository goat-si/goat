package penbridge

import (
	"errors"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// PushRegistration is the gomobile-compatible result of RegisterPushDevice.
type PushRegistration struct {
	deviceID       string
	statusCode     int
	registered     bool
	registeredAtMs int64
}

func (r *PushRegistration) DeviceID() string      { return r.deviceID }
func (r *PushRegistration) StatusCode() int       { return r.statusCode }
func (r *PushRegistration) Registered() bool      { return r.registered }
func (r *PushRegistration) RegisteredAtMs() int64 { return r.registeredAtMs }

// SilentBadgeSync is the gomobile-compatible decoded silent badge-sync push payload.
type SilentBadgeSync struct {
	accountID     string
	unreadCount   int
	needsYouCount int
	totalCount    int
	seq           int64
	sentAtMs      int64
	silent        bool
}

func (b *SilentBadgeSync) AccountID() string  { return b.accountID }
func (b *SilentBadgeSync) UnreadCount() int   { return b.unreadCount }
func (b *SilentBadgeSync) NeedsYouCount() int { return b.needsYouCount }
func (b *SilentBadgeSync) TotalCount() int    { return b.totalCount }
func (b *SilentBadgeSync) Seq() int64         { return b.seq }
func (b *SilentBadgeSync) SentAtMs() int64    { return b.sentAtMs }
func (b *SilentBadgeSync) Silent() bool       { return b.silent }

// RegisterPushDevice registers or refreshes deviceID with an Ed25519-signed request.
func RegisterPushDevice(id *mobile.Identity, baseURL, accountID, deviceID, platform, pushToken, environment string, timeoutMs int) (*PushRegistration, error) {
	if id == nil {
		return nil, errors.New("penbridge: identity is required")
	}
	res, err := mobile.RegisterPushDevice(id, baseURL, accountID, deviceID, platform, pushToken, environment, timeoutMs)
	if err != nil {
		return nil, err
	}
	return &PushRegistration{
		deviceID:       res.DeviceID,
		statusCode:     res.StatusCode,
		registered:     res.Registered,
		registeredAtMs: res.RegisteredAtMs,
	}, nil
}

// UnregisterPushDevice removes deviceID with an Ed25519-signed DELETE request.
func UnregisterPushDevice(id *mobile.Identity, baseURL, accountID, deviceID string, timeoutMs int) error {
	if id == nil {
		return errors.New("penbridge: identity is required")
	}
	return mobile.UnregisterPushDevice(id, baseURL, accountID, deviceID, timeoutMs)
}

// EncodeSilentBadgeSync validates and encodes a silent badge-sync push payload as JSON.
func EncodeSilentBadgeSync(accountID string, unreadCount, needsYouCount int, seq, sentAtMs int64) (string, error) {
	syncMsg, err := mobile.NewSilentBadgeSync(accountID, unreadCount, needsYouCount, seq, sentAtMs)
	if err != nil {
		return "", err
	}
	raw, err := mobile.EncodeSilentBadgeSync(syncMsg)
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// DecodeSilentBadgeSync strictly decodes and validates a silent badge-sync JSON payload.
func DecodeSilentBadgeSync(rawJSON string) (*SilentBadgeSync, error) {
	parsed, err := mobile.ParseSilentBadgeSync([]byte(rawJSON))
	if err != nil {
		return nil, err
	}
	return &SilentBadgeSync{
		accountID:     parsed.AccountID,
		unreadCount:   parsed.UnreadCount,
		needsYouCount: parsed.NeedsYouCount,
		totalCount:    parsed.TotalCount(),
		seq:           parsed.Seq,
		sentAtMs:      parsed.SentAtMs,
		silent:        parsed.Silent,
	}, nil
}
