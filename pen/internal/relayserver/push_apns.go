package relayserver

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"sync"
	"time"
)

// APNs HTTP/2 provider API adapter with token-based (ES256 JWT) authentication.

const (
	apnsDefaultProductionURL = "https://api.push.apple.com"
	apnsDefaultSandboxURL    = "https://api.sandbox.push.apple.com"
	// apnsJWTMaxAge: Apple rejects provider tokens older than an hour and throttles refreshes more
	// often than every 20 minutes, so a token is reused for 45 minutes.
	apnsJWTMaxAge = 45 * time.Minute
	// apnsMaxKeyFile bounds a .p8 key file (a real one is about 250 bytes).
	apnsMaxKeyFile = 16 << 10
	// apnsMaxToken bounds a hex device token (Apple's are 64 hex characters today).
	apnsMaxToken = 200
	// apnsMaxPayload is APNs' limit for a regular remote notification.
	apnsMaxPayload = 4096
)

// APNsConfig configures an APNsProvider.
type APNsConfig struct {
	// KeyPEM is the .p8 signing key: PEM "PRIVATE KEY" (PKCS#8) holding an EC P-256 key.
	KeyPEM []byte
	// KeyID is the key's id and TeamID the developer team id (both 10 alphanumerics from Apple).
	KeyID, TeamID string
	// Topic is the app's bundle id (apns-topic).
	Topic string
	// ProductionURL and SandboxURL default to Apple's gateways.
	ProductionURL, SandboxURL string
	// HTTPClient is copied and its redirects disabled; nil builds a dedicated HTTP/2 client.
	HTTPClient *http.Client
	// Now defaults to time.Now.
	Now func() time.Time
}

// APNsProvider delivers to iOS devices through APNs. It is safe for concurrent use.
type APNsProvider struct {
	key           *ecdsa.PrivateKey
	keyID, teamID string
	topic         string
	productionURL string
	sandboxURL    string
	client        *http.Client
	now           func() time.Time

	mu       sync.Mutex
	jwt      string
	jwtIssue time.Time
}

var _ PushProvider = (*APNsProvider)(nil)

// LoadAPNsKeyFile reads a .p8 signing key file (at most 16 KiB).
func LoadAPNsKeyFile(path string) ([]byte, error) {
	return pushReadBoundedFile(path, apnsMaxKeyFile)
}

// NewAPNsProvider validates c and parses its signing key.
func NewAPNsProvider(c APNsConfig) (*APNsProvider, error) {
	if !apnsValidID(c.KeyID) {
		return nil, errors.New("apns: key id must be 1-64 ASCII letters or digits")
	}
	if !apnsValidID(c.TeamID) {
		return nil, errors.New("apns: team id must be 1-64 ASCII letters or digits")
	}
	if !apnsValidTopic(c.Topic) {
		return nil, errors.New("apns: topic must be 1-255 printable ASCII characters without spaces")
	}
	key, err := apnsParseKey(c.KeyPEM)
	if err != nil {
		return nil, err
	}
	prod, err := pushBaseURL("apns: production URL", c.ProductionURL, apnsDefaultProductionURL)
	if err != nil {
		return nil, err
	}
	sandbox, err := pushBaseURL("apns: sandbox URL", c.SandboxURL, apnsDefaultSandboxURL)
	if err != nil {
		return nil, err
	}
	now := c.Now
	if now == nil {
		now = time.Now
	}
	return &APNsProvider{
		key:           key,
		keyID:         c.KeyID,
		teamID:        c.TeamID,
		topic:         c.Topic,
		productionURL: prod,
		sandboxURL:    sandbox,
		client:        pushHTTPClient(c.HTTPClient),
		now:           now,
	}, nil
}

func apnsParseKey(keyPEM []byte) (*ecdsa.PrivateKey, error) {
	block, _ := pem.Decode(keyPEM)
	if block == nil || block.Type != "PRIVATE KEY" {
		return nil, errors.New("apns: signing key must be a PEM PRIVATE KEY (.p8)")
	}
	parsed, err := x509.ParsePKCS8PrivateKey(block.Bytes)
	if err != nil {
		return nil, errors.New("apns: signing key is not valid PKCS#8")
	}
	key, ok := parsed.(*ecdsa.PrivateKey)
	if !ok || key.Curve != elliptic.P256() {
		return nil, errors.New("apns: signing key must be an EC P-256 key")
	}
	return key, nil
}

func apnsValidID(s string) bool {
	if s == "" || len(s) > 64 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9') {
			return false
		}
	}
	return true
}

func apnsValidTopic(s string) bool {
	if s == "" || len(s) > 255 {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] <= ' ' || s[i] >= 0x7f {
			return false
		}
	}
	return true
}

// apnsValidToken: a device token is 1..=200 hex characters; anything else can never be valid.
func apnsValidToken(s string) bool {
	if s == "" || len(s) > apnsMaxToken {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F') {
			return false
		}
	}
	return true
}

// providerToken returns the cached ES256 provider token, signing a new one when none is cached or
// the cached one is older than apnsJWTMaxAge.
func (p *APNsProvider) providerToken() (string, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	now := p.now()
	if p.jwt != "" && now.Sub(p.jwtIssue) < apnsJWTMaxAge {
		return p.jwt, nil
	}
	tok, err := p.signJWT(now)
	if err != nil {
		return "", err
	}
	p.jwt, p.jwtIssue = tok, now
	return tok, nil
}

// invalidate drops the cached token if it is still the one the gateway rejected, so concurrent
// senders that hit the same rejection sign only one replacement.
func (p *APNsProvider) invalidate(rejected string) {
	p.mu.Lock()
	if p.jwt == rejected {
		p.jwt = ""
	}
	p.mu.Unlock()
}

func (p *APNsProvider) signJWT(now time.Time) (string, error) {
	header, err := pushJWTSegment(struct {
		Alg string `json:"alg"`
		Kid string `json:"kid"`
	}{"ES256", p.keyID})
	if err != nil {
		return "", err
	}
	claims, err := pushJWTSegment(struct {
		Iss string `json:"iss"`
		Iat int64  `json:"iat"`
	}{p.teamID, now.Unix()})
	if err != nil {
		return "", err
	}
	signingInput := header + "." + claims
	digest := sha256.Sum256([]byte(signingInput))
	r, s, err := ecdsa.Sign(rand.Reader, p.key, digest[:])
	if err != nil {
		return "", errors.New("apns: signing provider token failed")
	}
	sig := make([]byte, 64)
	r.FillBytes(sig[:32])
	s.FillBytes(sig[32:])
	return signingInput + "." + pushB64.EncodeToString(sig), nil
}

type apnsAlert struct {
	Title string `json:"title"`
	Body  string `json:"body"`
}

type apnsAps struct {
	Alert    *apnsAlert `json:"alert,omitempty"`
	Sound    string     `json:"sound,omitempty"`
	Badge    *int       `json:"badge,omitempty"`
	ThreadID string     `json:"thread-id,omitempty"`
	// InterruptionLevel: time-sensitive for needs_you, active for other alerts. Without the app's
	// time-sensitive entitlement iOS delivers time-sensitive as active.
	InterruptionLevel string `json:"interruption-level,omitempty"`
}

// apnsInterruptionLevel is the iOS 15+ interruption level of an alert kind.
func apnsInterruptionLevel(kind string) string {
	if kind == PushKindNeedsYou {
		return "time-sensitive"
	}
	return "active"
}

type apnsPayload struct {
	Aps           apnsAps `json:"aps"`
	V             int     `json:"v"`
	Kind          string  `json:"kind"`
	EventID       string  `json:"eventId"`
	ThreadID      string  `json:"threadId,omitempty"`
	BotID         string  `json:"botId,omitempty"`
	EnvironmentID string  `json:"environmentId,omitempty"`
}

// Send posts one alert notification. Error text names the HTTP status and APNs reason only.
func (p *APNsProvider) Send(ctx context.Context, t PushTarget, m PushMessage) (PushOutcome, error) {
	if !apnsValidToken(t.Token) {
		return PushTokenGone, errors.New("apns: device token is not 1-200 hex characters")
	}
	if err := pushValidateMessage(m); err != nil {
		return PushFailed, fmt.Errorf("apns: %w", err)
	}
	apnsThreadID := m.ThreadID
	if m.EnvironmentID != "" && m.ThreadID != "" {
		apnsThreadID = m.EnvironmentID + ":" + m.ThreadID
	}
	dismiss := m.Sealed == nil && m.Kind == PushKindDismiss
	// A dismiss is badge-only: aps holds just the badge (no alert, sound or content-available), so
	// iOS updates the icon without showing anything.
	aps := apnsAps{Badge: m.Badge}
	if !dismiss {
		aps = apnsAps{Alert: &apnsAlert{Title: m.Title, Body: m.Body}, Sound: "default", Badge: m.Badge,
			ThreadID: apnsThreadID, InterruptionLevel: apnsInterruptionLevel(m.Kind)}
	}
	body, err := json.Marshal(apnsPayload{
		Aps:           aps,
		V:             1,
		Kind:          m.Kind,
		EventID:       m.EventID,
		ThreadID:      m.ThreadID,
		BotID:         m.BotID,
		EnvironmentID: m.EnvironmentID,
	})
	clear := m.Sealed != nil && m.Sealed.clear()
	if m.Sealed != nil {
		body, err = apnsSealedBody(m)
	}
	if err != nil {
		return PushFailed, errors.New("apns: encoding payload failed")
	}
	if len(body) > apnsMaxPayload {
		return PushFailed, errors.New("apns: payload larger than 4096 bytes")
	}
	base := p.productionURL
	if t.Environment == PushEnvSandbox {
		base = p.sandboxURL
	}
	endpoint := base + "/3/device/" + t.Token

	for attempt := 0; ; attempt++ {
		jwt, err := p.providerToken()
		if err != nil {
			return PushFailed, err
		}
		req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(body))
		if err != nil {
			return PushFailed, errors.New("apns: building request failed")
		}
		req.Header.Set("authorization", "bearer "+jwt)
		req.Header.Set("apns-topic", p.topic)
		req.Header.Set("apns-push-type", "alert")
		if dismiss {
			// Low priority, delivered now or never (expiration 0), one badge slot per device.
			req.Header.Set("apns-priority", "5")
			req.Header.Set("apns-expiration", "0")
			req.Header.Set("apns-collapse-id", "goat-badge")
		} else {
			req.Header.Set("apns-priority", "10")
			if clear {
				req.Header.Set("apns-priority", "5")
			}
			req.Header.Set("apns-expiration", strconv.FormatInt(p.now().Add(m.TTL).Unix(), 10))
			if m.CollapseID != "" {
				req.Header.Set("apns-collapse-id", m.CollapseID)
			}
		}
		req.Header.Set("content-type", "application/json")

		resp, err := p.client.Do(req)
		if err != nil {
			return PushFailed, pushRequestError(ctx, "apns", err, t.Token, jwt)
		}
		raw := pushReadBody(resp)
		if resp.StatusCode == http.StatusOK {
			return PushDelivered, nil
		}
		var answer struct {
			Reason string `json:"reason"`
		}
		_ = json.Unmarshal(raw, &answer)
		reason := pushSafeCode(answer.Reason)

		switch {
		case resp.StatusCode == http.StatusGone:
			return PushTokenGone, fmt.Errorf("apns: status 410 %s", reason)
		case resp.StatusCode == http.StatusBadRequest &&
			(reason == "BadDeviceToken" || reason == "Unregistered"):
			return PushTokenGone, fmt.Errorf("apns: status 400 %s", reason)
		case resp.StatusCode == http.StatusForbidden && attempt == 0 &&
			(reason == "ExpiredProviderToken" || reason == "InvalidProviderToken"):
			p.invalidate(jwt)
			continue
		}
		return PushFailed, fmt.Errorf("apns: status %d %s", resp.StatusCode, reason)
	}
}
