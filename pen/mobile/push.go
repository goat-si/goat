package mobile

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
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
	// PushPlatformIOS identifies APNs registrations.
	PushPlatformIOS = "ios"
	// PushPlatformAndroid identifies FCM registrations.
	PushPlatformAndroid = "android"

	// PushEnvProduction and PushEnvSandbox select the push gateway environment.
	PushEnvProduction = "production"
	PushEnvSandbox    = "sandbox"

	// MaxBadgeSyncBytes caps an encoded silent badge-sync payload.
	MaxBadgeSyncBytes = 4096
	// MaxBadgeCount bounds unreadCount and needsYouCount in SilentBadgeSync.
	MaxBadgeCount = 1000000

	maxPushDeviceIDLen  = 128
	maxPushTokenLen     = 512
	maxPushRespBytes    = 64 << 10
	maxPushErrBodyBytes = 512
)

// pushClock hands out the millisecond timestamps push requests sign. The relay takes a request for a device only
// when its timestamp is later than the last one it took for that device, so two requests in the same millisecond
// (a register and the unregister right after it) would refuse the second as stale. Each call is at least one
// millisecond after the previous one; the relay's PushSkew (minutes) leaves room for that.
var pushClock struct {
	mu   sync.Mutex
	last int64
}

func nextPushTsMs() int64 {
	pushClock.mu.Lock()
	defer pushClock.mu.Unlock()
	ts := time.Now().UnixMilli()
	if ts <= pushClock.last {
		ts = pushClock.last + 1
	}
	pushClock.last = ts
	return ts
}

func newPushHTTPClient(timeoutMs int) *http.Client {
	return &http.Client{
		Timeout: time.Duration(timeoutMs) * time.Millisecond,
		CheckRedirect: func(_ *http.Request, _ []*http.Request) error {
			return errors.New("mobile: push gateway redirects are refused")
		},
	}
}

func truncatePushErrBody(body []byte) string {
	s := strings.TrimSpace(string(body))
	if len(s) > maxPushErrBodyBytes {
		return s[:maxPushErrBodyBytes] + "...(truncated)"
	}
	return s
}

func validPushDeviceID(id string) bool {
	if len(id) < 1 || len(id) > maxPushDeviceIDLen || strings.Contains(id, "..") {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		ok := (c >= 'a' && c <= 'z') ||
			(c >= 'A' && c <= 'Z') ||
			(c >= '0' && c <= '9') ||
			c == '_' || c == '-' || c == '.'
		if !ok {
			return false
		}
	}
	return true
}

func validPushBaseURL(raw string) (string, error) {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil {
		return "", fmt.Errorf("mobile: invalid push base url: %w", err)
	}
	scheme := strings.ToLower(u.Scheme)
	if (scheme != "http" && scheme != "https") || u.Host == "" {
		return "", errors.New("mobile: push base url must be https (or http for loopback)")
	}
	if scheme == "http" {
		host := u.Hostname()
		ip := net.ParseIP(host)
		loopback := strings.EqualFold(host, "localhost") || (ip != nil && ip.IsLoopback())
		if !loopback {
			return "", errors.New("mobile: plain http push base url is only allowed for loopback hosts")
		}
	}
	return strings.TrimRight(u.String(), "/"), nil
}

// PushRegisterMessage returns the canonical byte string signed by Ed25519 for
// PUT /v1/push/devices/{deviceId}.
func PushRegisterMessage(deviceID, accountID, platform, pushToken, environment string, tsMs int64) []byte {
	var b strings.Builder
	b.WriteString("pen-push/1 register\x00")
	b.WriteString(deviceID)
	b.WriteByte(0)
	b.WriteString(accountID)
	b.WriteByte(0)
	b.WriteString(platform)
	b.WriteByte(0)
	b.WriteString(pushToken)
	b.WriteByte(0)
	b.WriteString(environment)
	b.WriteByte(0)
	b.WriteString(strconv.FormatInt(tsMs, 10))
	return []byte(b.String())
}

// PushUnregisterMessage returns the canonical byte string signed by Ed25519 for
// DELETE /v1/push/devices/{deviceId}.
func PushUnregisterMessage(deviceID, accountID string, tsMs int64) []byte {
	var b strings.Builder
	b.WriteString("pen-push/1 unregister\x00")
	b.WriteString(deviceID)
	b.WriteByte(0)
	b.WriteString(accountID)
	b.WriteByte(0)
	b.WriteString(strconv.FormatInt(tsMs, 10))
	return []byte(b.String())
}

// PushRegistrationResult holds the structured outcome of RegisterPushDevice.
// All fields are gomobile-compatible.
type PushRegistrationResult struct {
	DeviceID       string
	StatusCode     int
	Registered     bool
	RegisteredAtMs int64
}

type pushRegisterRequest struct {
	DeviceID    string `json:"deviceId"`
	AccountID   string `json:"accountId"`
	Platform    string `json:"platform"`
	PushToken   string `json:"pushToken"`
	Environment string `json:"environment"`
	SignPub     string `json:"signPub"`
	NoisePub    string `json:"noisePub"`
	TS          int64  `json:"ts"`
	Proof       string `json:"proof"`
}

type pushRegisterResponse struct {
	Registered     bool  `json:"registered"`
	RegisteredAtMs int64 `json:"registeredAtMs"`
}

// RegisterPushDevice registers or refreshes deviceID at PUT /v1/push/devices/{deviceId},
// signed with id's Ed25519 key over the canonical request payload and millisecond timestamp.
func RegisterPushDevice(id *Identity, baseURL, accountID, deviceID, platform, pushToken, environment string, timeoutMs int) (*PushRegistrationResult, error) {
	return RegisterPushDeviceWithEntitlement(id, baseURL, accountID, deviceID, platform, pushToken, environment, "", timeoutMs)
}

// RegisterPushDeviceWithEntitlement is RegisterPushDevice with a relay entitlement JWT sent as
// Authorization: Bearer. A Pen relay serves push only to requests whose entitlement names
// accountID; an empty entitlement sends none.
func RegisterPushDeviceWithEntitlement(id *Identity, baseURL, accountID, deviceID, platform, pushToken, environment, entitlement string, timeoutMs int) (*PushRegistrationResult, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	base, err := validPushBaseURL(baseURL)
	if err != nil {
		return nil, err
	}
	if !validAccountID(accountID) {
		return nil, errors.New("mobile: invalid account id")
	}
	if !validPushDeviceID(deviceID) {
		return nil, errors.New("mobile: invalid push device id")
	}
	if platform != PushPlatformIOS && platform != PushPlatformAndroid {
		return nil, fmt.Errorf("mobile: unsupported push platform %q", platform)
	}
	if pushToken == "" || len(pushToken) > maxPushTokenLen {
		return nil, errors.New("mobile: invalid push token")
	}
	if environment == "" {
		environment = PushEnvProduction
	}
	if environment != PushEnvProduction && environment != PushEnvSandbox {
		return nil, fmt.Errorf("mobile: invalid push environment %q", environment)
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}

	tsMs := nextPushTsMs()
	sig := ed25519.Sign(id.id.SignPriv, PushRegisterMessage(deviceID, accountID, platform, pushToken, environment, tsMs))
	sigB64 := ident.B64.EncodeToString(sig)
	signPubB64 := ident.B64.EncodeToString(id.id.SignPub)

	payload := pushRegisterRequest{
		DeviceID:    deviceID,
		AccountID:   accountID,
		Platform:    platform,
		PushToken:   pushToken,
		Environment: environment,
		SignPub:     signPubB64,
		NoisePub:    ident.B64.EncodeToString(id.id.NoisePub),
		TS:          tsMs,
		Proof:       sigB64,
	}
	bodyBytes, err := json.Marshal(payload)
	if err != nil {
		return nil, err
	}

	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	endpoint := base + "/v1/push/devices/" + url.PathEscape(deviceID)
	req, err := http.NewRequestWithContext(ctx, http.MethodPut, endpoint, bytes.NewReader(bodyBytes))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("X-Pen-Timestamp", strconv.FormatInt(tsMs, 10))
	req.Header.Set("X-Pen-Signature", sigB64)
	req.Header.Set("X-Pen-Sign-Pub", signPubB64)
	if ent := strings.TrimSpace(entitlement); ent != "" {
		req.Header.Set("Authorization", "Bearer "+ent)
	}

	hc := newPushHTTPClient(timeoutMs)
	resp, err := hc.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	respBody, err := io.ReadAll(io.LimitReader(resp.Body, maxPushRespBytes))
	if err != nil {
		return nil, err
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return &PushRegistrationResult{
			DeviceID:   deviceID,
			StatusCode: resp.StatusCode,
			Registered: false,
		}, fmt.Errorf("mobile: push register answered %d: %s", resp.StatusCode, truncatePushErrBody(respBody))
	}
	res := &PushRegistrationResult{
		DeviceID:       deviceID,
		StatusCode:     resp.StatusCode,
		Registered:     true,
		RegisteredAtMs: tsMs,
	}
	if len(bytes.TrimSpace(respBody)) > 0 {
		var parsed pushRegisterResponse
		if json.Unmarshal(respBody, &parsed) == nil {
			if parsed.RegisteredAtMs > 0 {
				res.RegisteredAtMs = parsed.RegisteredAtMs
			}
			res.Registered = parsed.Registered || resp.StatusCode == http.StatusCreated || resp.StatusCode == http.StatusNoContent
		}
	}
	return res, nil
}

// UnregisterPushDevice removes deviceID at DELETE /v1/push/devices/{deviceId}, signed with id's
// Ed25519 key. HTTP 200, 204, and 404 (already removed) succeed idempotently.
func UnregisterPushDevice(id *Identity, baseURL, accountID, deviceID string, timeoutMs int) error {
	return UnregisterPushDeviceWithEntitlement(id, baseURL, accountID, deviceID, "", timeoutMs)
}

// UnregisterPushDeviceWithEntitlement is UnregisterPushDevice with a relay entitlement JWT sent
// as Authorization: Bearer (empty sends none).
func UnregisterPushDeviceWithEntitlement(id *Identity, baseURL, accountID, deviceID, entitlement string, timeoutMs int) error {
	if id == nil || id.id == nil {
		return errors.New("mobile: identity is required")
	}
	base, err := validPushBaseURL(baseURL)
	if err != nil {
		return err
	}
	if !validAccountID(accountID) {
		return errors.New("mobile: invalid account id")
	}
	if !validPushDeviceID(deviceID) {
		return errors.New("mobile: invalid push device id")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}

	tsMs := nextPushTsMs()
	sig := ed25519.Sign(id.id.SignPriv, PushUnregisterMessage(deviceID, accountID, tsMs))
	sigB64 := ident.B64.EncodeToString(sig)
	signPubB64 := ident.B64.EncodeToString(id.id.SignPub)

	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	endpoint := base + "/v1/push/devices/" + url.PathEscape(deviceID)
	req, err := http.NewRequestWithContext(ctx, http.MethodDelete, endpoint, nil)
	if err != nil {
		return err
	}
	req.Header.Set("X-Pen-Account-Id", accountID)
	req.Header.Set("X-Pen-Timestamp", strconv.FormatInt(tsMs, 10))
	req.Header.Set("X-Pen-Signature", sigB64)
	req.Header.Set("X-Pen-Sign-Pub", signPubB64)
	if ent := strings.TrimSpace(entitlement); ent != "" {
		req.Header.Set("Authorization", "Bearer "+ent)
	}

	hc := newPushHTTPClient(timeoutMs)
	resp, err := hc.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	respBody, err := io.ReadAll(io.LimitReader(resp.Body, maxPushRespBytes))
	if err != nil {
		return err
	}
	if resp.StatusCode == http.StatusOK || resp.StatusCode == http.StatusNoContent || resp.StatusCode == http.StatusNotFound {
		return nil
	}
	return fmt.Errorf("mobile: push unregister answered %d: %s", resp.StatusCode, truncatePushErrBody(respBody))
}

// SilentBadgeSync is the silent push contract carrying unread and needs-you badge counts.
// All fields and methods are gomobile-compatible.
type SilentBadgeSync struct {
	AccountID     string `json:"accountId"`
	UnreadCount   int    `json:"unreadCount"`
	NeedsYouCount int    `json:"needsYouCount"`
	Seq           int64  `json:"seq"`
	SentAtMs      int64  `json:"sentAtMs"`
	Silent        bool   `json:"silent"`
}

// NewSilentBadgeSync constructs and validates a SilentBadgeSync with Silent=true.
func NewSilentBadgeSync(accountID string, unreadCount, needsYouCount int, seq, sentAtMs int64) (*SilentBadgeSync, error) {
	b := &SilentBadgeSync{
		AccountID:     accountID,
		UnreadCount:   unreadCount,
		NeedsYouCount: needsYouCount,
		Seq:           seq,
		SentAtMs:      sentAtMs,
		Silent:        true,
	}
	if err := validateSilentBadgeSync(b); err != nil {
		return nil, err
	}
	return b, nil
}

// TotalCount returns UnreadCount + NeedsYouCount.
func (b *SilentBadgeSync) TotalCount() int {
	if b == nil {
		return 0
	}
	return b.UnreadCount + b.NeedsYouCount
}

func validateSilentBadgeSync(b *SilentBadgeSync) error {
	if b == nil {
		return errors.New("mobile: nil silent badge sync")
	}
	if !validAccountID(b.AccountID) {
		return errors.New("mobile: silent badge sync: invalid accountId")
	}
	if b.UnreadCount < 0 || b.UnreadCount > MaxBadgeCount {
		return errors.New("mobile: silent badge sync: unreadCount out of range")
	}
	if b.NeedsYouCount < 0 || b.NeedsYouCount > MaxBadgeCount {
		return errors.New("mobile: silent badge sync: needsYouCount out of range")
	}
	if b.Seq < 0 {
		return errors.New("mobile: silent badge sync: negative seq")
	}
	if b.SentAtMs <= 0 {
		return errors.New("mobile: silent badge sync: sentAtMs must be positive")
	}
	if !b.Silent {
		return errors.New("mobile: silent badge sync: silent must be true")
	}
	return nil
}

// EncodeSilentBadgeSync validates and encodes b as canonical JSON.
func EncodeSilentBadgeSync(b *SilentBadgeSync) ([]byte, error) {
	if err := validateSilentBadgeSync(b); err != nil {
		return nil, err
	}
	raw, err := json.Marshal(b)
	if err != nil {
		return nil, err
	}
	if len(raw) > MaxBadgeSyncBytes {
		return nil, errors.New("mobile: silent badge sync exceeds size bound")
	}
	return raw, nil
}

// ParseSilentBadgeSync strictly decodes and validates a silent badge-sync push payload.
func ParseSilentBadgeSync(raw []byte) (*SilentBadgeSync, error) {
	if len(raw) == 0 || len(raw) > MaxBadgeSyncBytes {
		return nil, errors.New("mobile: silent badge sync payload size out of bounds")
	}
	var b SilentBadgeSync
	if err := strictjson.Unmarshal(raw, &b); err != nil {
		return nil, fmt.Errorf("mobile: malformed silent badge sync: %w", err)
	}
	if err := validateSilentBadgeSync(&b); err != nil {
		return nil, err
	}
	return &b, nil
}
