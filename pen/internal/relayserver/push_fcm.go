package relayserver

import (
	"bytes"
	"context"
	"crypto"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"
)

// FCM HTTP v1 adapter. It mints its own OAuth2 access tokens from a Google service account (RS256
// JWT bearer grant) and never trusts URLs found in the credentials file.

const (
	fcmDefaultTokenURL = "https://oauth2.googleapis.com/token"
	fcmDefaultSendURL  = "https://fcm.googleapis.com"
	fcmScope           = "https://www.googleapis.com/auth/firebase.messaging"
	// fcmMaxCredentialsFile bounds a service account JSON file (a real one is about 2.3 KiB).
	fcmMaxCredentialsFile = 64 << 10
	// fcmAssertionLifetime is the JWT assertion's exp - iat (Google's maximum).
	fcmAssertionLifetime = time.Hour
	// fcmTokenEarlyRefresh: a cached access token is replaced this long before it expires.
	fcmTokenEarlyRefresh = 5 * time.Minute
	// fcmMaxTokenLifetime caps a gateway's expires_in.
	fcmMaxTokenLifetime = 24 * time.Hour
	// fcmMaxAccessToken bounds an access token taken from the token endpoint.
	fcmMaxAccessToken = 4096
	// fcmMaxDeviceToken bounds an FCM registration token.
	fcmMaxDeviceToken = 4096
	// fcmMaxTTL is FCM's limit for android.ttl (28 days).
	fcmMaxTTL = 28 * 24 * time.Hour
)

// FCMConfig configures an FCMProvider.
type FCMConfig struct {
	// CredentialsJSON is a Google service account key file.
	CredentialsJSON []byte
	// ProjectID overrides the credentials' project_id when set.
	ProjectID string
	// TokenURL is the OAuth2 token endpoint (default Google's). The credentials file's token_uri is
	// never used.
	TokenURL string
	// SendURL is the FCM API base (default https://fcm.googleapis.com).
	SendURL string
	// HTTPClient is copied and its redirects disabled; nil builds a dedicated HTTP/2 client.
	HTTPClient *http.Client
	// Now defaults to time.Now.
	Now func() time.Time
}

// FCMProvider delivers to Android devices through FCM HTTP v1. It is safe for concurrent use.
type FCMProvider struct {
	key         *rsa.PrivateKey
	keyID       string
	clientEmail string
	tokenURL    string
	sendURL     string
	client      *http.Client
	now         func() time.Time

	// fetching admits one token request at a time; waiters honor their ctx while queued.
	fetching chan struct{}
	mu       sync.Mutex
	token    string
	expires  time.Time
}

var _ PushProvider = (*FCMProvider)(nil)

// LoadFCMCredentialsFile reads a service account JSON file (at most 64 KiB).
func LoadFCMCredentialsFile(path string) ([]byte, error) {
	return pushReadBoundedFile(path, fcmMaxCredentialsFile)
}

// NewFCMProvider validates c and parses the service account.
func NewFCMProvider(c FCMConfig) (*FCMProvider, error) {
	var creds struct {
		Type         string `json:"type"`
		ProjectID    string `json:"project_id"`
		PrivateKeyID string `json:"private_key_id"`
		PrivateKey   string `json:"private_key"`
		ClientEmail  string `json:"client_email"`
	}
	if len(c.CredentialsJSON) == 0 || len(c.CredentialsJSON) > fcmMaxCredentialsFile {
		return nil, errors.New("fcm: credentials JSON is empty or larger than 64 KiB")
	}
	if err := json.Unmarshal(c.CredentialsJSON, &creds); err != nil {
		return nil, errors.New("fcm: credentials are not a valid service account JSON object")
	}
	if creds.Type != "service_account" {
		return nil, errors.New("fcm: credentials type must be service_account")
	}
	if !fcmValidEmail(creds.ClientEmail) {
		return nil, errors.New("fcm: credentials client_email is missing or invalid")
	}
	key, err := fcmParseKey(creds.PrivateKey)
	if err != nil {
		return nil, err
	}
	project := creds.ProjectID
	if c.ProjectID != "" {
		project = c.ProjectID
	}
	if !fcmValidProjectID(project) {
		return nil, errors.New("fcm: project id must be 1-63 characters of a-z, 0-9 and '-'")
	}
	tokenURL, err := pushBaseURL("fcm: token URL", c.TokenURL, fcmDefaultTokenURL)
	if err != nil {
		return nil, err
	}
	sendBase, err := pushBaseURL("fcm: send URL", c.SendURL, fcmDefaultSendURL)
	if err != nil {
		return nil, err
	}
	// private_key_id becomes the assertion's kid only when it looks like one (40 hex today).
	keyID := creds.PrivateKeyID
	if len(keyID) > 128 || !fcmAlnum(keyID) {
		keyID = ""
	}
	now := c.Now
	if now == nil {
		now = time.Now
	}
	return &FCMProvider{
		key:         key,
		keyID:       keyID,
		clientEmail: creds.ClientEmail,
		tokenURL:    tokenURL,
		sendURL:     sendBase + "/v1/projects/" + url.PathEscape(project) + "/messages:send",
		client:      pushHTTPClient(c.HTTPClient),
		now:         now,
		fetching:    make(chan struct{}, 1),
	}, nil
}

func fcmParseKey(keyPEM string) (*rsa.PrivateKey, error) {
	block, _ := pem.Decode([]byte(keyPEM))
	if block == nil {
		return nil, errors.New("fcm: credentials private_key is not PEM")
	}
	var key *rsa.PrivateKey
	switch block.Type {
	case "PRIVATE KEY":
		parsed, err := x509.ParsePKCS8PrivateKey(block.Bytes)
		if err != nil {
			return nil, errors.New("fcm: credentials private_key is not valid PKCS#8")
		}
		k, ok := parsed.(*rsa.PrivateKey)
		if !ok {
			return nil, errors.New("fcm: credentials private_key must be an RSA key")
		}
		key = k
	case "RSA PRIVATE KEY":
		k, err := x509.ParsePKCS1PrivateKey(block.Bytes)
		if err != nil {
			return nil, errors.New("fcm: credentials private_key is not valid PKCS#1")
		}
		key = k
	default:
		return nil, errors.New("fcm: credentials private_key must be a PEM PRIVATE KEY")
	}
	if key.N.BitLen() < 2048 {
		return nil, errors.New("fcm: credentials private_key must be at least 2048 bits")
	}
	return key, nil
}

func fcmAlnum(s string) bool {
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9') {
			return false
		}
	}
	return s != ""
}

func fcmValidEmail(s string) bool {
	if len(s) < 3 || len(s) > 320 || strings.Count(s, "@") != 1 || s[0] == '@' || s[len(s)-1] == '@' {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] <= ' ' || s[i] >= 0x7f {
			return false
		}
	}
	return true
}

func fcmValidProjectID(s string) bool {
	if s == "" || len(s) > 63 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

// fcmValidDeviceToken: a registration token is 1..=4096 printable ASCII characters without spaces;
// anything else can never be valid.
func fcmValidDeviceToken(s string) bool {
	if s == "" || len(s) > fcmMaxDeviceToken {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] <= ' ' || s[i] >= 0x7f {
			return false
		}
	}
	return true
}

func (p *FCMProvider) cachedToken() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.token != "" && p.now().Before(p.expires) {
		return p.token
	}
	return ""
}

// invalidate drops the cached token if it is still the one the gateway rejected.
func (p *FCMProvider) invalidate(rejected string) {
	p.mu.Lock()
	if p.token == rejected {
		p.token = ""
	}
	p.mu.Unlock()
}

// accessToken returns a cached access token or fetches one; concurrent callers share one fetch.
func (p *FCMProvider) accessToken(ctx context.Context) (string, error) {
	if tok := p.cachedToken(); tok != "" {
		return tok, nil
	}
	select {
	case p.fetching <- struct{}{}:
	case <-ctx.Done():
		return "", fmt.Errorf("fcm: oauth: %w", ctx.Err())
	}
	defer func() { <-p.fetching }()
	if tok := p.cachedToken(); tok != "" {
		return tok, nil
	}
	tok, lifetime, err := p.fetchToken(ctx)
	if err != nil {
		return "", err
	}
	p.mu.Lock()
	p.token, p.expires = tok, p.now().Add(lifetime)
	p.mu.Unlock()
	return tok, nil
}

func (p *FCMProvider) assertion(now time.Time) (string, error) {
	header, err := pushJWTSegment(struct {
		Alg string `json:"alg"`
		Typ string `json:"typ"`
		Kid string `json:"kid,omitempty"`
	}{"RS256", "JWT", p.keyID})
	if err != nil {
		return "", err
	}
	claims, err := pushJWTSegment(struct {
		Iss   string `json:"iss"`
		Scope string `json:"scope"`
		Aud   string `json:"aud"`
		Iat   int64  `json:"iat"`
		Exp   int64  `json:"exp"`
	}{p.clientEmail, fcmScope, p.tokenURL, now.Unix(), now.Add(fcmAssertionLifetime).Unix()})
	if err != nil {
		return "", err
	}
	signingInput := header + "." + claims
	digest := sha256.Sum256([]byte(signingInput))
	sig, err := rsa.SignPKCS1v15(rand.Reader, p.key, crypto.SHA256, digest[:])
	if err != nil {
		return "", errors.New("fcm: signing oauth assertion failed")
	}
	return signingInput + "." + pushB64.EncodeToString(sig), nil
}

// fetchToken runs the JWT bearer grant and returns the access token and how long to cache it.
func (p *FCMProvider) fetchToken(ctx context.Context) (string, time.Duration, error) {
	assertion, err := p.assertion(p.now())
	if err != nil {
		return "", 0, err
	}
	form := url.Values{
		"grant_type": {"urn:ietf:params:oauth:grant-type:jwt-bearer"},
		"assertion":  {assertion},
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, p.tokenURL, strings.NewReader(form.Encode()))
	if err != nil {
		return "", 0, errors.New("fcm: oauth: building request failed")
	}
	req.Header.Set("content-type", "application/x-www-form-urlencoded")
	resp, err := p.client.Do(req)
	if err != nil {
		return "", 0, pushRequestError(ctx, "fcm: oauth", err, assertion)
	}
	raw := pushReadBody(resp)
	if resp.StatusCode != http.StatusOK {
		var answer struct {
			Error string `json:"error"`
		}
		_ = json.Unmarshal(raw, &answer)
		return "", 0, fmt.Errorf("fcm: oauth: status %d %s", resp.StatusCode, pushSafeCode(answer.Error))
	}
	var answer struct {
		AccessToken string `json:"access_token"`
		ExpiresIn   int64  `json:"expires_in"`
		TokenType   string `json:"token_type"`
	}
	if err := json.Unmarshal(raw, &answer); err != nil {
		return "", 0, errors.New("fcm: oauth: token response is not valid JSON")
	}
	if !strings.EqualFold(answer.TokenType, "bearer") {
		return "", 0, errors.New("fcm: oauth: token type is not bearer")
	}
	if len(answer.AccessToken) > fcmMaxAccessToken || !fcmValidDeviceToken(answer.AccessToken) {
		return "", 0, errors.New("fcm: oauth: access token is missing or malformed")
	}
	if answer.ExpiresIn <= 0 {
		return "", 0, errors.New("fcm: oauth: expires_in is not positive")
	}
	life := time.Duration(answer.ExpiresIn) * time.Second
	if answer.ExpiresIn > int64(fcmMaxTokenLifetime/time.Second) {
		life = fcmMaxTokenLifetime
	}
	// Refresh 5 minutes early; a short-lived token is kept for half its life instead.
	cache := life - fcmTokenEarlyRefresh
	if half := life / 2; cache < half {
		cache = half
	}
	return answer.AccessToken, cache, nil
}

type fcmNotification struct {
	Title string `json:"title"`
	Body  string `json:"body"`
}

type fcmAndroidNotification struct {
	ChannelID         string `json:"channel_id"`
	Tag               string `json:"tag,omitempty"`
	NotificationCount *int   `json:"notification_count,omitempty"`
}

type fcmAndroid struct {
	Priority     string                  `json:"priority"`
	TTL          string                  `json:"ttl"`
	CollapseKey  string                  `json:"collapse_key,omitempty"`
	Notification *fcmAndroidNotification `json:"notification,omitempty"`
}

type fcmMessage struct {
	Token        string            `json:"token"`
	Notification *fcmNotification  `json:"notification,omitempty"`
	Data         map[string]string `json:"data"`
	Android      fcmAndroid        `json:"android"`
}

type fcmSendBody struct {
	Message fcmMessage `json:"message"`
}

// fcmChannel maps a push kind to the Android notification channel the app creates for it.
func fcmChannel(kind string) string {
	switch kind {
	case PushKindNeedsYou:
		return "needs_you"
	case PushKindTurnCompleted, PushKindTurnFailed:
		return "turn_updates"
	default:
		return "bot_replies"
	}
}

// Send posts one notification. Error text names the HTTP status and FCM error code only.
func (p *FCMProvider) Send(ctx context.Context, t PushTarget, m PushMessage) (PushOutcome, error) {
	if !fcmValidDeviceToken(t.Token) {
		return PushTokenGone, errors.New("fcm: registration token is empty, too long or malformed")
	}
	if err := pushValidateMessage(m); err != nil {
		return PushFailed, fmt.Errorf("fcm: %w", err)
	}
	// FCM collapses notification messages by default, so each needs_you gets its own collapse key
	// and tray tag: one approval never replaces another (stored offline, FCM keeps at most 4
	// distinct collapse keys per device; the app re-syncs pending approvals when it opens).
	collapse, tag := m.CollapseID, m.CollapseID
	if m.Kind == PushKindNeedsYou {
		collapse, tag = m.EventID, m.EventID
	}
	ttl := m.TTL
	if ttl > fcmMaxTTL {
		ttl = fcmMaxTTL
	}
	data := map[string]string{"v": "1", "kind": m.Kind, "eventId": m.EventID}
	if m.ThreadID != "" {
		data["threadId"] = m.ThreadID
	}
	if m.BotID != "" {
		data["botId"] = m.BotID
	}
	if m.EnvironmentID != "" {
		data["environmentId"] = m.EnvironmentID
	}
	msg := fcmMessage{
		Token:        t.Token,
		Notification: &fcmNotification{Title: m.Title, Body: m.Body},
		Data:         data,
		Android: fcmAndroid{
			Priority:    "HIGH",
			TTL:         strconv.FormatInt(pushTTLSeconds(ttl), 10) + "s",
			CollapseKey: collapse,
			Notification: &fcmAndroidNotification{
				ChannelID:         fcmChannel(m.Kind),
				Tag:               tag,
				NotificationCount: m.Badge,
			},
		},
	}
	if m.Kind == PushKindDismiss {
		// Data-only: nothing shows; the app syncs its badge and clears the thread's notifications.
		msg.Notification, msg.Android.Notification = nil, nil
		msg.Android.Priority = "NORMAL"
		msg.Android.CollapseKey = pushDismissCollapseID(m.ThreadID)
		if m.Badge != nil {
			data["badge"] = strconv.Itoa(*m.Badge)
		}
	}
	if m.Sealed != nil {
		msg = fcmSealedMessage(t.Token, m, ttl)
	}
	body, err := json.Marshal(fcmSendBody{Message: msg})
	if err != nil {
		return PushFailed, errors.New("fcm: encoding message failed")
	}

	for attempt := 0; ; attempt++ {
		access, err := p.accessToken(ctx)
		if err != nil {
			return PushFailed, err
		}
		req, err := http.NewRequestWithContext(ctx, http.MethodPost, p.sendURL, bytes.NewReader(body))
		if err != nil {
			return PushFailed, errors.New("fcm: building request failed")
		}
		req.Header.Set("authorization", "Bearer "+access)
		req.Header.Set("content-type", "application/json; charset=utf-8")
		resp, err := p.client.Do(req)
		if err != nil {
			return PushFailed, pushRequestError(ctx, "fcm", err, t.Token, access)
		}
		raw := pushReadBody(resp)
		if resp.StatusCode == http.StatusOK {
			return PushDelivered, nil
		}
		code := fcmErrorCode(raw)
		switch {
		// Only the structured UNREGISTERED code means a dead token; a bare 404 (wrong project or
		// endpoint) must not prune every registration.
		case code == "UNREGISTERED":
			return PushTokenGone, fmt.Errorf("fcm: status %d %s", resp.StatusCode, code)
		case resp.StatusCode == http.StatusUnauthorized && attempt == 0:
			p.invalidate(access)
			continue
		}
		return PushFailed, fmt.Errorf("fcm: status %d %s", resp.StatusCode, code)
	}
}

// fcmErrorCode returns the FcmError errorCode from an error answer, else the google.rpc status,
// else "unknown".
func fcmErrorCode(raw []byte) string {
	var answer struct {
		Error struct {
			Status  string `json:"status"`
			Details []struct {
				ErrorCode string `json:"errorCode"`
			} `json:"details"`
		} `json:"error"`
	}
	if json.Unmarshal(raw, &answer) != nil {
		return "unknown"
	}
	for _, d := range answer.Error.Details {
		if d.ErrorCode != "" {
			return pushSafeCode(d.ErrorCode)
		}
	}
	return pushSafeCode(answer.Error.Status)
}
