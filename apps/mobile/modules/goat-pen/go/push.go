package penbridge

import (
	"errors"
	"fmt"
	"regexp"
	"strings"

	"github.com/goat-si/goat/apps/pen/mobile"
)

var pushAnsweredStatus = regexp.MustCompile(`answered (\d{3})`)

// pushError keeps a push error safe to hand to JS: native modules reject promises with its text. A relay answer
// keeps only its status ("push register answered 403"), never the response body pen/mobile quotes, which a gateway
// or proxy may fill with the request's Authorization header or push token. Other errors (validation, transport) are
// passed with the entitlement and push token redacted.
func pushError(op string, err error, secrets ...string) error {
	if err == nil {
		return nil
	}
	msg := err.Error()
	if m := pushAnsweredStatus.FindStringSubmatch(msg); m != nil {
		return fmt.Errorf("penbridge: push %s answered %s", op, m[1])
	}
	for _, secret := range secrets {
		if secret = strings.TrimSpace(secret); secret != "" {
			msg = strings.ReplaceAll(msg, secret, "[redacted]")
		}
	}
	return errors.New(msg)
}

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

// RegisterPushDevice registers or refreshes deviceID with an Ed25519-signed request. A non-empty
// entitlement (the account's relay entitlement JWT) is sent as Authorization: Bearer, which
// entitlement-enforcing Pen relays require; an empty one sends none.
func RegisterPushDevice(id *mobile.Identity, baseURL, accountID, deviceID, platform, pushToken, environment, entitlement string, timeoutMs int) (*PushRegistration, error) {
	if id == nil {
		return nil, errors.New("penbridge: identity is required")
	}
	res, err := mobile.RegisterPushDeviceWithEntitlement(id, baseURL, accountID, deviceID, platform, pushToken, environment, entitlement, timeoutMs)
	if err != nil {
		return nil, pushError("register", err, entitlement, pushToken)
	}
	return &PushRegistration{
		deviceID:       res.DeviceID,
		statusCode:     res.StatusCode,
		registered:     res.Registered,
		registeredAtMs: res.RegisteredAtMs,
	}, nil
}

// UnregisterPushDevice removes deviceID with an Ed25519-signed DELETE request, sending a
// non-empty entitlement as Authorization: Bearer like RegisterPushDevice.
func UnregisterPushDevice(id *mobile.Identity, baseURL, accountID, deviceID, entitlement string, timeoutMs int) error {
	if id == nil {
		return errors.New("penbridge: identity is required")
	}
	return pushError("unregister", mobile.UnregisterPushDeviceWithEntitlement(id, baseURL, accountID, deviceID, entitlement, timeoutMs), entitlement)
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
