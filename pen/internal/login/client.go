package login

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
	"strings"
	"time"
	"unicode"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// Client calls one login service.
type Client struct {
	URL  string
	HTTP *http.Client
	// After waits between polls (time.After when nil).
	After func(time.Duration) <-chan time.Time
}

// New is a client for the service at url. Redirects are refused so Bearer tokens, Ed25519 proofs,
// and invite codes are never forwarded to another origin or downgraded over plain HTTP.
func New(rawURL string) *Client {
	return &Client{
		URL: strings.TrimRight(rawURL, "/"),
		HTTP: &http.Client{
			Timeout: 30 * time.Second,
			CheckRedirect: func(*http.Request, []*http.Request) error {
				return http.ErrUseLastResponse
			},
		},
	}
}

func canSendBearerToHTTP(rawURL string) bool {
	u, err := url.Parse(strings.TrimSpace(rawURL))
	if err != nil {
		return false
	}
	switch strings.ToLower(u.Scheme) {
	case "https":
		return u.Hostname() != ""
	case "http":
		host := u.Hostname()
		if strings.EqualFold(host, "localhost") {
			return true
		}
		ip := net.ParseIP(host)
		return ip != nil && ip.IsLoopback()
	default:
		return false
	}
}

// Start is the device/start answer.
type Start struct {
	DeviceCode              string `json:"deviceCode"`
	UserCode                string `json:"userCode"`
	VerificationURI         string `json:"verificationUri"`
	VerificationURIComplete string `json:"verificationUriComplete,omitempty"`
	Provider                string `json:"provider,omitempty"`
	Interval                int    `json:"interval"`
	ExpiresIn               int    `json:"expiresIn"`
}

// What a sign-in is for. IntentFleetReset is a sign-in whose page also confirms that the account's fleet may be
// replaced; only such a sign-in may call FleetReset, and it does nothing else.
const (
	IntentLogin      = "login"
	IntentFleetReset = "fleet_reset"
)

// ValidIntent reports whether s names a sign-in intent ("" is IntentLogin).
func ValidIntent(s string) bool { return s == "" || s == IntentLogin || s == IntentFleetReset }

// AccountIdentity is one linked external identity under a canonical account.
type AccountIdentity struct {
	Provider    string `json:"provider"`
	ProviderSub string `json:"providerSub"`
	Email       string `json:"email,omitempty"`
	DisplayName string `json:"displayName,omitempty"`
	Verified    bool   `json:"verified,omitempty"`
	LinkedAt    int64  `json:"linkedAt,omitempty"`
}

// Account is the signed-in account, carrying canonical accountId and linked account_identities.
type Account struct {
	AccountID   string            `json:"accountId,omitempty"`
	Sub         string            `json:"sub"`
	Email       string            `json:"email"`
	Provider    string            `json:"provider,omitempty"`
	DisplayName string            `json:"displayName,omitempty"`
	Identities  []AccountIdentity `json:"account_identities,omitempty"`
}

// CanonicalAccountID returns AccountID when set, falling back to Sub for legacy responses.
func (a Account) CanonicalAccountID() string {
	if a.AccountID != "" {
		return a.AccountID
	}
	return a.Sub
}

// OfferedMember is a node the registry lists under the account.
type OfferedMember struct {
	NodeID   string `json:"nodeId"`
	SignPub  string `json:"signPub"`
	NoisePub string `json:"noisePub"`
	Name     string `json:"name"`
	// DeviceKind is "host" or "phone"; a service that does not say lists machines only.
	DeviceKind string `json:"deviceKind,omitempty"`
}

// IsHost reports whether the entry is a machine that can admit another one (a phone cannot).
func (m OfferedMember) IsHost() bool { return m.DeviceKind == "" || m.DeviceKind == "host" }

// Capabilities is what the login service says it can do for this sign-in. Anything it does not understand is absent.
type Capabilities struct {
	// FleetReset: the person may make another fleet the account's (POST /v1/account/fleet/reset).
	FleetReset bool `json:"fleetReset,omitempty"`
}

// UnmarshalJSON never fails: a capability of an unknown shape must not end a sign-in.
func (c *Capabilities) UnmarshalJSON(b []byte) error {
	*c = Capabilities{}
	var m map[string]json.RawMessage
	if json.Unmarshal(b, &m) == nil {
		c.FleetReset = string(bytes.TrimSpace(m["fleetReset"])) == "true"
	}
	return nil
}

// OfferedMesh is the mesh the registry holds for the account.
type OfferedMesh struct {
	MeshID  string          `json:"meshId"`
	Members []OfferedMember `json:"members"`
}

// Token is the device/token 200 answer.
type Token struct {
	Assertion   *Assertion   `json:"assertion"`
	Account     Account      `json:"account"`
	LoginKey    Key          `json:"loginKey"`
	Mesh        *OfferedMesh `json:"mesh"`
	Entitlement string       `json:"entitlement,omitempty"`
	// Capabilities is zero when the service names none.
	Capabilities Capabilities `json:"capabilities,omitzero"`
}

// Status errors of device/token, sign-in, linking, registry, and account deletion.
var (
	ErrExpired = errors.New("the sign-in code expired; run goat2-pen login again")
	ErrDenied  = errors.New("the sign-in was denied")
	// ErrFleetResetSuperseded is ErrExpired for a sign-in that was started before the account's fleet was reset.
	ErrFleetResetSuperseded = fmt.Errorf("the account's fleet was reset after this sign-in was started; sign in again (%w)", ErrExpired)
	// ErrOtherMesh is the registry's 409: the account is registered with another mesh.
	ErrOtherMesh = errors.New("this Google account is registered with another mesh")
	// ErrAssertionUsed is the registry's 409 for an assertion that already registered.
	ErrAssertionUsed = errors.New("this sign-in was already used to register; run goat2-pen login again")
	// ErrIdentityAlreadyLinked is a 409 when a provider identity already belongs to another account.
	ErrIdentityAlreadyLinked = errors.New("this identity is already linked to another account")
	// ErrAccountDeleting is a 409 when the account is currently being deleted.
	ErrAccountDeleting = errors.New("this account is currently being deleted")
	// ErrAccountNotFound is a 404 when the target account does not exist on the login service.
	ErrAccountNotFound = errors.New("account not found")
	// ErrEmailConflict is a 409 when an email collides with another account during sign-in or linking.
	ErrEmailConflict = errors.New("this email is already associated with another account")
	// Early-access redemption errors (EA-M3.2).
	ErrInvalidEarlyAccessCode   = errors.New("invalid early-access invite code")
	ErrExpiredEarlyAccessCode   = errors.New("this early-access invite code has expired")
	ErrExhaustedEarlyAccessCode = errors.New("this early-access invite code has already reached its usage limit")
	ErrRevokedEarlyAccessCode   = errors.New("this early-access invite code has been revoked")
	ErrAlreadyRedeemedEarly     = errors.New("this account has already redeemed early access")
	ErrRateLimited              = errors.New("too many requests; try again shortly")
	ErrSignInRequired           = errors.New("sign in to redeem an early-access invite code")
)

// ConflictError is a structured HTTP 409 Conflict from the login service. It wraps its matching
// sentinel error so errors.Is works alongside errors.As.
type ConflictError struct {
	Code              string `json:"error"`
	Message           string `json:"message,omitempty"`
	ExistingAccountID string `json:"existingAccountId,omitempty"`
	ExistingMeshID    string `json:"existingMeshId,omitempty"`
	Provider          string `json:"provider,omitempty"`
	Sentinel          error  `json:"-"`
}

func (e *ConflictError) Error() string {
	if e == nil {
		return ""
	}
	if e.Message != "" {
		return e.Message
	}
	if e.Sentinel != nil {
		return e.Sentinel.Error()
	}
	if e.Code != "" {
		return fmt.Sprintf("login conflict (%s)", e.Code)
	}
	return "login conflict (409)"
}

func (e *ConflictError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Sentinel
}

func parseConflictError(body []byte, fallbackSentinel error) error {
	var raw struct {
		Error             string `json:"error"`
		Code              string `json:"code"`
		Message           string `json:"message"`
		ExistingAccountID string `json:"existingAccountId"`
		AccountID         string `json:"accountId"`
		ExistingMeshID    string `json:"existingMeshId"`
		MeshID            string `json:"meshId"`
		Provider          string `json:"provider"`
	}
	_ = json.Unmarshal(body, &raw)
	code := raw.Error
	if code == "" {
		code = raw.Code
	}
	acctID := raw.ExistingAccountID
	if acctID == "" {
		acctID = raw.AccountID
	}
	meshID := raw.ExistingMeshID
	if meshID == "" {
		meshID = raw.MeshID
	}
	sentinel := fallbackSentinel
	switch code {
	case "assertion_used":
		sentinel = ErrAssertionUsed
	case "mesh_mismatch", "other_mesh":
		sentinel = ErrOtherMesh
	case "identity_already_linked", "identity_linked":
		sentinel = ErrIdentityAlreadyLinked
	case "account_deleting", "deleting":
		sentinel = ErrAccountDeleting
	case "email_conflict", "email_in_use":
		sentinel = ErrEmailConflict
	case "already_redeemed":
		sentinel = ErrAlreadyRedeemedEarly
	case "code_exhausted":
		sentinel = ErrExhaustedEarlyAccessCode
	case "code_revoked":
		sentinel = ErrRevokedEarlyAccessCode
	case "code_expired":
		sentinel = ErrExpiredEarlyAccessCode
	}
	return &ConflictError{
		Code:              code,
		Message:           raw.Message,
		ExistingAccountID: acctID,
		ExistingMeshID:    meshID,
		Provider:          raw.Provider,
		Sentinel:          sentinel,
	}
}

// HTTPError is an unexpected answer.
type HTTPError struct {
	Status int
	Body   string
}

func (e *HTTPError) Error() string {
	return fmt.Sprintf("login service answered %d: %s", e.Status, strings.TrimSpace(e.Body))
}

func (c *Client) sendJSON(ctx context.Context, method, path string, in any) (int, []byte, error) {
	b, err := json.Marshal(in)
	if err != nil {
		return 0, nil, err
	}
	req, err := http.NewRequestWithContext(ctx, method, c.URL+path, bytes.NewReader(b))
	if err != nil {
		return 0, nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	return c.do(req)
}

func (c *Client) post(ctx context.Context, path string, in any) (int, []byte, error) {
	return c.sendJSON(ctx, http.MethodPost, path, in)
}

func (c *Client) do(req *http.Request) (int, []byte, error) {
	hc := c.HTTP
	if hc == nil {
		hc = http.DefaultClient
	}
	res, err := hc.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer res.Body.Close()
	body, err := io.ReadAll(io.LimitReader(res.Body, 1<<20))
	return res.StatusCode, body, err
}

// Start begins a Google device flow for id under name.
func (c *Client) Start(ctx context.Context, id *ident.Identity, name string) (Start, error) {
	return c.startDeviceFlow(ctx, id, name, "", IntentLogin)
}

// StartWithProvider begins a device flow for provider ("google" or "github").
// Apple Sign-In does not use device flow; call SignInApple instead.
func (c *Client) StartWithProvider(ctx context.Context, id *ident.Identity, name, provider string) (Start, error) {
	return c.StartWithIntent(ctx, id, name, provider, IntentLogin)
}

// StartWithIntent is StartWithProvider for a sign-in with intent. The service is told only of IntentFleetReset: one that
// does not know the member may refuse a request that carries it.
func (c *Client) StartWithIntent(ctx context.Context, id *ident.Identity, name, provider, intent string) (Start, error) {
	if !ValidIntent(intent) {
		return Start{}, fmt.Errorf("login: unknown sign-in intent %q", intent)
	}
	if provider == "" {
		provider = ProviderGoogle
	}
	if provider == ProviderApple {
		return Start{}, errors.New("login: apple sign-in uses SignInApple, not device flow")
	}
	if !ValidProvider(provider) {
		return Start{}, fmt.Errorf("login: unsupported provider %q", provider)
	}
	return c.startDeviceFlow(ctx, id, name, provider, intent)
}

// StartGitHub begins a GitHub device flow for id under name.
func (c *Client) StartGitHub(ctx context.Context, id *ident.Identity, name string) (Start, error) {
	return c.StartWithProvider(ctx, id, name, ProviderGitHub)
}

func (c *Client) startDeviceFlow(ctx context.Context, id *ident.Identity, name, provider, intent string) (Start, error) {
	if id == nil {
		return Start{}, errors.New("login: identity is required")
	}
	proof := ed25519.Sign(id.SignPriv, StartMessage(id.SignPub, id.NoisePub, name))
	reqBody := map[string]string{
		"signPub":  ident.B64.EncodeToString(id.SignPub),
		"noisePub": ident.B64.EncodeToString(id.NoisePub),
		"name":     name,
		"proof":    ident.B64.EncodeToString(proof),
	}
	if provider != "" {
		reqBody["provider"] = provider
	}
	if intent == IntentFleetReset {
		reqBody["intent"] = intent
	}
	code, body, err := c.post(ctx, "/v1/device/start", reqBody)
	if err != nil {
		return Start{}, err
	}
	if code == http.StatusConflict {
		return Start{}, parseConflictError(body, ErrAccountDeleting)
	}
	// A throttled start reaches the person as the readable rate-limit error (the host answers it 429 rate_limited),
	// not as the service's raw body (#5588).
	if code == http.StatusTooManyRequests {
		return Start{}, ErrRateLimited
	}
	if code != http.StatusOK {
		return Start{}, &HTTPError{Status: code, Body: string(body)}
	}
	var s Start
	if err := json.Unmarshal(body, &s); err != nil || s.DeviceCode == "" || s.UserCode == "" {
		return Start{}, errors.New("login: malformed device/start answer")
	}
	if s.Provider == "" && provider != "" {
		s.Provider = provider
	}
	if s.Interval < 1 {
		s.Interval = 2
	}
	return s, nil
}

// SignInApple completes an Apple Sign-In exchange at POST /v1/apple/signin with an Ed25519 node
// proof, verifying the returned assertion against LoginKey, id's keys, issuer, and account.
func (c *Client) SignInApple(ctx context.Context, id *ident.Identity, name, identityToken, authorizationCode, nonce string) (*Token, error) {
	if id == nil {
		return nil, errors.New("login: identity is required")
	}
	if !ident.ValidName(name) {
		return nil, fmt.Errorf("login: invalid node name %q", name)
	}
	if strings.TrimSpace(identityToken) == "" {
		return nil, errors.New("login: apple identityToken is required")
	}
	proof := ed25519.Sign(id.SignPriv, AppleSignInMessage(id.SignPub, id.NoisePub, name, identityToken, nonce))
	reqBody := map[string]string{
		"signPub":       ident.B64.EncodeToString(id.SignPub),
		"noisePub":      ident.B64.EncodeToString(id.NoisePub),
		"name":          name,
		"identityToken": identityToken,
		"proof":         ident.B64.EncodeToString(proof),
	}
	if authorizationCode != "" {
		reqBody["authorizationCode"] = authorizationCode
	}
	if nonce != "" {
		reqBody["nonce"] = nonce
	}
	code, body, err := c.post(ctx, "/v1/apple/signin", reqBody)
	if err != nil {
		return nil, err
	}
	switch code {
	case http.StatusOK:
		var t Token
		if err := json.Unmarshal(body, &t); err != nil || t.Assertion == nil {
			return nil, fmt.Errorf("login: malformed apple/signin answer: %v", err)
		}
		if err := c.verifyToken(id, &t); err != nil {
			return nil, err
		}
		return &t, nil
	case http.StatusForbidden:
		return nil, ErrDenied
	case http.StatusConflict:
		return nil, parseConflictError(body, ErrIdentityAlreadyLinked)
	}
	return nil, &HTTPError{Status: code, Body: string(body)}
}

// LinkIdentity links an additional identity provider to the account asserted by a.
func (c *Client) LinkIdentity(ctx context.Context, id *ident.Identity, a *Assertion, provider, identityToken, authorizationCode, nonce string) (*Account, error) {
	if id == nil || a == nil {
		return nil, errors.New("login: identity and assertion are required")
	}
	if !ValidProvider(provider) {
		return nil, fmt.Errorf("login: unsupported provider %q", provider)
	}
	if strings.TrimSpace(identityToken) == "" {
		return nil, errors.New("login: identityToken is required")
	}
	proof := ed25519.Sign(id.SignPriv, LinkIdentityMessage(a.Body, provider, identityToken))
	reqBody := map[string]any{
		"assertion":     a,
		"provider":      provider,
		"identityToken": identityToken,
		"proof":         ident.B64.EncodeToString(proof),
	}
	if authorizationCode != "" {
		reqBody["authorizationCode"] = authorizationCode
	}
	if nonce != "" {
		reqBody["nonce"] = nonce
	}
	code, body, err := c.post(ctx, "/v1/account/identities/link", reqBody)
	if err != nil {
		return nil, err
	}
	switch code {
	case http.StatusOK:
		var out struct {
			Account Account `json:"account"`
		}
		if err := json.Unmarshal(body, &out); err != nil {
			return nil, fmt.Errorf("login: malformed link answer: %v", err)
		}
		return &out.Account, nil
	case http.StatusConflict:
		return nil, parseConflictError(body, ErrIdentityAlreadyLinked)
	}
	return nil, &HTTPError{Status: code, Body: string(body)}
}

// Poll asks once; it returns the token, or pending (false, nil), or an error. slowDown reports 429.
func (c *Client) Poll(ctx context.Context, id *ident.Identity, deviceCode string) (tok *Token, slowDown bool, err error) {
	proof := ed25519.Sign(id.SignPriv, PollMessage(deviceCode))
	code, body, err := c.post(ctx, "/v1/device/token", map[string]string{"deviceCode": deviceCode, "proof": ident.B64.EncodeToString(proof)})
	if err != nil {
		return nil, false, err
	}
	switch code {
	case http.StatusOK:
		var t Token
		if err := json.Unmarshal(body, &t); err != nil || t.Assertion == nil {
			return nil, false, fmt.Errorf("login: malformed token answer: %v", err)
		}
		return &t, false, nil
	case http.StatusPreconditionRequired:
		return nil, false, nil
	case http.StatusTooManyRequests:
		return nil, true, nil
	case http.StatusGone:
		if serviceError(body) == "fleet_reset_superseded" {
			return nil, false, ErrFleetResetSuperseded
		}
		return nil, false, ErrExpired
	case http.StatusForbidden:
		return nil, false, ErrDenied
	case http.StatusConflict:
		return nil, false, parseConflictError(body, ErrEmailConflict)
	}
	return nil, false, &HTTPError{Status: code, Body: string(body)}
}

func (c *Client) verifyToken(id *ident.Identity, tok *Token) error {
	if err := tok.Assertion.Verify(tok.LoginKey); err != nil {
		return fmt.Errorf("login: the service's assertion does not verify: %w", err)
	}
	acctMatches := tok.Assertion.A.Sub == tok.Account.Sub ||
		(tok.Account.CanonicalAccountID() != "" && tok.Assertion.A.CanonicalAccountID() == tok.Account.CanonicalAccountID())
	if !tok.Assertion.ForKeys(id.SignPub, id.NoisePub) || tok.Assertion.A.Iss != c.URL || !acctMatches {
		return errors.New("login: the service's assertion is not for this node, service or account")
	}
	return nil
}

func (c *Client) after(d time.Duration) <-chan time.Time {
	if c.After != nil {
		return c.After(d)
	}
	return time.After(d)
}

// Wait polls at the start's interval (adding 5 s after a slow_down, as RFC 8628 says) until the
// person finishes the sign-in, and checks the assertion names id's keys under the returned key.
// ctx bounds the waiting, never a poll already sent: see pollOnce.
func (c *Client) Wait(ctx context.Context, id *ident.Identity, s Start) (*Token, error) {
	interval := time.Duration(s.Interval) * time.Second
	for {
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-c.after(interval):
		}
		if err := ctx.Err(); err != nil {
			return nil, err // the wait ended as the timer fired: send no poll that could redeem the code unread
		}
		tok, slow, err := c.pollOnce(ctx, id, s.DeviceCode)
		if err != nil {
			return nil, err
		}
		if slow {
			interval += 5 * time.Second
			continue
		}
		if tok == nil {
			continue
		}
		if err := c.verifyToken(id, tok); err != nil {
			return nil, err
		}
		return tok, nil
	}
}

// pollAnswerTimeout bounds one poll whose wait deadline passed while it was out.
const pollAnswerTimeout = 30 * time.Second

// pollOnce is Poll whose answer is read even when ctx's deadline passes meanwhile: the service redeems the code
// when the poll reaches it and answers 410 to every later poll, so dropping that answer loses the sign-in (#4131).
// Only a cancel of ctx (the caller is going away) aborts the request; pollAnswerTimeout bounds it otherwise.
func (c *Client) pollOnce(ctx context.Context, id *ident.Identity, deviceCode string) (*Token, bool, error) {
	pctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), pollAnswerTimeout)
	defer cancel()
	stop := context.AfterFunc(ctx, func() {
		if errors.Is(ctx.Err(), context.Canceled) {
			cancel()
		}
	})
	defer stop()
	return c.Poll(pctx, id, deviceCode)
}

// Keys lists the service's current login keys.
func (c *Client) Keys(ctx context.Context) ([]Key, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, c.URL+"/v1/keys", nil)
	if err != nil {
		return nil, err
	}
	code, body, err := c.do(req)
	if err != nil {
		return nil, err
	}
	if code != http.StatusOK {
		return nil, &HTTPError{Status: code, Body: string(body)}
	}
	var k struct {
		Keys []Key `json:"keys"`
	}
	if err := json.Unmarshal(body, &k); err != nil {
		return nil, err
	}
	return k.Keys, nil
}

// RegisterResult is the 200 OK JSON body returned by POST /v1/mesh/register.
// Entitlement holds the freshly minted post-register relay entitlement JWT (relayAllowed: true).
type RegisterResult struct {
	OK          bool   `json:"ok,omitempty"`
	NodeID      string `json:"nodeId,omitempty"`
	MeshID      string `json:"meshId,omitempty"`
	DeviceKind  string `json:"deviceKind,omitempty"`
	Label       string `json:"label,omitempty"`
	Entitlement string `json:"entitlement,omitempty"`
}

// Register lists id, the asserted node, under the assertion's account and meshID; id signs the
// register proof.
func (c *Client) Register(ctx context.Context, id *ident.Identity, a *Assertion, meshID string) error {
	_, err := c.RegisterWithResult(ctx, id, a, meshID)
	return err
}

// RegisterWithResult registers id under the assertion's account and meshID and parses the
// post-register response (including the newly minted relay-authorized Entitlement JWT).
func (c *Client) RegisterWithResult(ctx context.Context, id *ident.Identity, a *Assertion, meshID string) (*RegisterResult, error) {
	proof := ed25519.Sign(id.SignPriv, RegisterMessage(a.Body, meshID))
	code, body, err := c.post(ctx, "/v1/mesh/register", map[string]any{"assertion": a, "meshId": meshID, "proof": ident.B64.EncodeToString(proof)})
	if err != nil {
		return nil, err
	}
	switch code {
	case http.StatusOK:
		res := &RegisterResult{OK: true}
		if len(bytes.TrimSpace(body)) > 0 {
			_ = json.Unmarshal(body, res)
			res.Entitlement = strings.TrimSpace(res.Entitlement)
		}
		return res, nil
	case http.StatusConflict:
		return nil, parseConflictError(body, ErrOtherMesh)
	}
	return nil, &HTTPError{Status: code, Body: string(body)}
}

// EntitlementRefreshResult is the 200 OK JSON body returned by POST /v1/entitlement/refresh.
type EntitlementRefreshResult struct {
	Entitlement  string   `json:"entitlement"`
	ExpiresAt    int64    `json:"expiresAt,omitempty"`
	DeviceKind   string   `json:"deviceKind,omitempty"`
	Scopes       []string `json:"scopes,omitempty"`
	Tier         string   `json:"tier,omitempty"`
	RelayAllowed bool     `json:"relayAllowed"`
	CapBytes     uint64   `json:"capBytes,omitempty"`
	Unmetered    bool     `json:"unmetered,omitempty"`
	MaxHosts     *int     `json:"maxHosts,omitempty"`
	MaxPhones    *int     `json:"maxPhones,omitempty"`
	ActiveHosts  *int     `json:"activeHosts,omitempty"`
	ActivePhones *int     `json:"activePhones,omitempty"`
	AllowProxy   bool     `json:"allowProxy"`
	MaxRateMibS  int      `json:"maxRateMibS,omitempty"`
}

// RefreshEntitlement requests a fresh short-lived Ed25519 relay entitlement JWT via
// POST /v1/entitlement/refresh using node Ed25519 PoP (strictly WITHOUT an Authorization Bearer
// header so expired, pre-register, or soft-revoked nodes recover cleanly).
func (c *Client) RefreshEntitlement(ctx context.Context, id *ident.Identity, accountID string, now time.Time) (*EntitlementRefreshResult, error) {
	if id == nil {
		return nil, errors.New("login: identity is required")
	}
	accountID = strings.TrimSpace(accountID)
	if accountID == "" {
		return nil, errors.New("login: accountId is required")
	}
	ts := uint64(now.UnixMilli())
	proof := ed25519.Sign(id.SignPriv, EntitlementRefreshMessage(accountID, ts))
	code, body, err := c.post(ctx, "/v1/entitlement/refresh", map[string]any{
		"accountId": accountID,
		"by":        ident.B64.EncodeToString(id.SignPub),
		"ts":        ts,
		"proof":     ident.B64.EncodeToString(proof),
	})
	if err != nil {
		return nil, err
	}
	if code == http.StatusForbidden {
		if e := parseDisplaced(body); e != nil {
			return nil, e
		}
	}
	if code != http.StatusOK {
		return nil, &HTTPError{Status: code, Body: string(body)}
	}
	var res EntitlementRefreshResult
	if err := json.Unmarshal(body, &res); err != nil {
		return nil, fmt.Errorf("login: malformed entitlement refresh answer: %v", err)
	}
	res.Entitlement = strings.TrimSpace(res.Entitlement)
	if res.Entitlement == "" {
		return nil, errors.New("login: entitlement refresh returned empty token")
	}
	return &res, nil
}

// DisplacedError is the refresh answer to a machine that a fleet reset on another machine took off the account.
type DisplacedError struct {
	DisplacedAtMs int64
	// ActorNodeName is the machine that did it, as text for a person: at most 64 printable characters.
	ActorNodeName string
}

func (e *DisplacedError) Error() string {
	return "this machine was removed from its account by a fleet reset on another machine"
}

func parseDisplaced(body []byte) *DisplacedError {
	var in struct {
		Error         string `json:"error"`
		DisplacedAtMs int64  `json:"displacedAtMs"`
		ActorNodeName string `json:"actorNodeName"`
	}
	if json.Unmarshal(body, &in) != nil || in.Error != "fleet_reset_displaced" {
		return nil
	}
	name := make([]rune, 0, 64)
	for _, r := range strings.TrimSpace(in.ActorNodeName) {
		if unicode.IsPrint(r) && len(name) < cap(name) {
			name = append(name, r)
		}
	}
	return &DisplacedError{DisplacedAtMs: max(in.DisplacedAtMs, 0), ActorNodeName: string(name)}
}

// serviceError is the "error" member of a refusal, "" when it has none.
func serviceError(body []byte) string {
	var in struct {
		Error string `json:"error"`
	}
	if json.Unmarshal(body, &in) != nil {
		return ""
	}
	return in.Error
}

// FleetResetConfirmPhrase is what a person types to replace the account's fleet; the service asks for it too.
const FleetResetConfirmPhrase = "RESET FLEET"

// The codes of a FleetResetError.
const (
	FleetResetIntentRequired       = "reset_intent_required"
	FleetResetRecoveryCodeRequired = "recovery_code_required"
	FleetResetInvalidRecoveryCode  = "invalid_recovery_code"
	FleetResetMeshMismatch         = "mesh_mismatch"
	FleetResetRateLimited          = "fleet_reset_rate_limited"
	FleetResetCodeRateLimited      = "recovery_code_rate_limited"
	// FleetResetAssertionStale: the sign-in is more than five minutes old or was overtaken by another reset.
	FleetResetAssertionStale = "assertion_stale"
	// FleetResetApplied: the account's fleet is the new mesh, but this machine is not registered with it yet. An ordinary
	// sign-in does that.
	FleetResetApplied = "reset_applied_sign_in_again"
)

// FleetResetError is the service's refusal of a fleet reset: nothing changed there, except with FleetResetApplied.
type FleetResetError struct{ Code string }

func (e *FleetResetError) Error() string {
	switch e.Code {
	case FleetResetIntentRequired:
		return "this sign-in may not replace the account's fleet; start the reset again"
	case FleetResetRecoveryCodeRequired:
		return "this account needs a recovery code to replace its fleet"
	case FleetResetInvalidRecoveryCode:
		return "the recovery code is not valid"
	case FleetResetMeshMismatch:
		return "the account's fleet changed meanwhile; start the reset again"
	case FleetResetRateLimited:
		return "too many fleet resets; try again later"
	case FleetResetCodeRateLimited:
		return "too many wrong recovery codes; try again later"
	case FleetResetAssertionStale:
		return "this sign-in is too old to replace the account's fleet; start the reset again"
	case FleetResetApplied:
		return "the account's fleet is this one now; sign in on this machine once more to finish"
	}
	return "the login service refused the fleet reset"
}

// FleetResetResult is the 200 answer of POST /v1/account/fleet/reset.
type FleetResetResult struct {
	OK             bool   `json:"ok"`
	MeshID         string `json:"meshId"`
	NodeID         string `json:"nodeId"`
	DisplacedCount int    `json:"displacedCount"`
	Entitlement    string `json:"entitlement"`
}

// FleetReset makes newMeshID the account's fleet instead of oldMeshID ("" for none) and id its first machine. The machines
// of the old fleet lose the account. The two meshes must differ. A *FleetResetError or an *HTTPError below 500 means nothing changed; any other error
// leaves open whether the service did it.
func (c *Client) FleetReset(ctx context.Context, id *ident.Identity, a *Assertion, oldMeshID, newMeshID, name, recoveryCode string, now time.Time) (*FleetResetResult, error) {
	if id == nil || a == nil {
		return nil, errors.New("login: identity and assertion are required")
	}
	if a.A.AccountID == "" {
		return nil, errors.New("login: the sign-in names no account id, so its fleet cannot be reset")
	}
	ts := uint64(now.UnixMilli())
	proof := ed25519.Sign(id.SignPriv, FleetResetMessage(a.Body, a.A.AccountID, oldMeshID, newMeshID, ts))
	in := map[string]any{
		"assertion": a, "oldMeshId": oldMeshID, "newMeshId": newMeshID, "name": name, "ts": ts,
		"proof": ident.B64.EncodeToString(proof), "confirmPhrase": FleetResetConfirmPhrase,
	}
	if recoveryCode != "" {
		in["recoveryCode"] = recoveryCode
	}
	code, body, err := c.post(ctx, "/v1/account/fleet/reset", in)
	if err != nil {
		return nil, err
	}
	if code == http.StatusOK {
		var res FleetResetResult
		if err := json.Unmarshal(body, &res); err != nil || !res.OK || res.MeshID != newMeshID || res.NodeID != id.NodeID() {
			return nil, errors.New("login: malformed fleet reset answer")
		}
		res.Entitlement = strings.TrimSpace(res.Entitlement)
		return &res, nil
	}
	switch e := serviceError(body); e {
	case FleetResetIntentRequired, FleetResetRecoveryCodeRequired, FleetResetInvalidRecoveryCode, FleetResetMeshMismatch,
		FleetResetRateLimited, FleetResetCodeRateLimited, FleetResetAssertionStale, FleetResetApplied:
		return nil, &FleetResetError{Code: e}
	case "assertion_superseded":
		return nil, &FleetResetError{Code: FleetResetAssertionStale}
	case "fleet_changed":
		return nil, &FleetResetError{Code: FleetResetMeshMismatch}
	case "assertion_used":
		// An earlier request with this sign-in arrived: whether it did the reset is what the caller does not know.
		return nil, ErrAssertionUsed
	}
	return nil, &HTTPError{Status: code, Body: string(body)}
}

// DeleteAccountResponse is the outcome of DELETE /v1/account.
type DeleteAccountResponse struct {
	Deleted   bool   `json:"deleted"`
	AccountID string `json:"accountId,omitempty"`
	Already   bool   `json:"alreadyDeleted,omitempty"`
}

// DeleteAccount sends a signed DELETE /v1/account request for accountID.
// Only HTTP 200 and 204 return Deleted=true; HTTP 404 returns ErrAccountNotFound (never treated as
// deleted); HTTP 409 returns a *ConflictError wrapping ErrAccountDeleting.
func (c *Client) DeleteAccount(ctx context.Context, id *ident.Identity, accountID string, now time.Time) (DeleteAccountResponse, error) {
	if id == nil {
		return DeleteAccountResponse{}, errors.New("login: identity is required")
	}
	if strings.TrimSpace(accountID) == "" {
		return DeleteAccountResponse{}, errors.New("login: accountId is required")
	}
	ts := uint64(now.UnixMilli())
	proof := ed25519.Sign(id.SignPriv, DeleteAccountMessage(accountID, ts))
	code, body, err := c.sendJSON(ctx, http.MethodDelete, "/v1/account", map[string]any{
		"accountId": accountID,
		"by":        ident.B64.EncodeToString(id.SignPub),
		"ts":        ts,
		"proof":     ident.B64.EncodeToString(proof),
	})
	if err != nil {
		return DeleteAccountResponse{}, err
	}
	switch code {
	case http.StatusOK, http.StatusNoContent:
		res := DeleteAccountResponse{Deleted: true, AccountID: accountID}
		if code == http.StatusOK && len(bytes.TrimSpace(body)) > 0 {
			_ = json.Unmarshal(body, &res)
			res.Deleted = true
			if res.AccountID == "" {
				res.AccountID = accountID
			}
		}
		return res, nil
	case http.StatusNotFound:
		return DeleteAccountResponse{}, ErrAccountNotFound
	case http.StatusConflict:
		return DeleteAccountResponse{}, parseConflictError(body, ErrAccountDeleting)
	}
	return DeleteAccountResponse{}, &HTTPError{Status: code, Body: string(body)}
}

// Forget removes nodeID from the registry, signed by id (that node or another under the account).
func (c *Client) Forget(ctx context.Context, id *ident.Identity, nodeID string, now time.Time) error {
	ts := uint64(now.UnixMilli())
	proof := ed25519.Sign(id.SignPriv, ForgetMessage(nodeID, ts))
	code, body, err := c.post(ctx, "/v1/mesh/forget", map[string]any{"nodeId": nodeID,
		"by": ident.B64.EncodeToString(id.SignPub), "ts": ts, "proof": ident.B64.EncodeToString(proof)})
	if err != nil {
		return err
	}
	if code != http.StatusOK {
		return &HTTPError{Status: code, Body: string(body)}
	}
	return nil
}

// EarlyAccessStatus is the outcome of POST /v1/early-access/redeem and GET /v1/early-access/status.
// Matches goat-cloud/src/worker.ts canonical JSON fields. Nil MaxHosts/MaxPhones with RelayAllowed=true
// (e.g. tier "ultra" phones) indicates unlimited slots; CapBytes == 0 with Unmetered/RelayAllowed=true
// indicates an unmetered monthly relay quota.
type EarlyAccessStatus struct {
	Redeemed       bool   `json:"redeemed,omitempty"`
	AccountID      string `json:"accountId,omitempty"`
	Status         string `json:"status,omitempty"`
	RelayAllowed   bool   `json:"relayAllowed"`
	Tier           string `json:"tier,omitempty"`
	CapGibPerMonth *int   `json:"capGibPerMonth,omitempty"`
	CapBytes       uint64 `json:"capBytes,omitempty"`
	Unmetered      bool   `json:"unmetered,omitempty"`
	MaxHosts       *int   `json:"maxHosts,omitempty"`
	MaxPhones      *int   `json:"maxPhones,omitempty"`
	AllowProxy     bool   `json:"allowProxy,omitempty"`
	MaxRateMibS    int    `json:"maxRateMibS,omitempty"`
	ActiveHosts    *int   `json:"activeHosts,omitempty"`
	ActivePhones   *int   `json:"activePhones,omitempty"`
	RedeemedAt     int64  `json:"redeemedAt,omitempty"`
	Entitlement    string `json:"entitlement,omitempty"`
}

func normalizeEarlyAccessStatus(out *EarlyAccessStatus) {
	if !out.RelayAllowed || strings.EqualFold(out.Tier, "waitlist") {
		out.Status = "waitlist"
		return
	}
	if out.Status == "" {
		out.Status = "early_access"
	}
}

func (c *Client) sendJSONWithHeaders(ctx context.Context, method, path string, body any, headers http.Header) (int, []byte, error) {
	b, err := json.Marshal(body)
	if err != nil {
		return 0, nil, err
	}
	req, err := http.NewRequestWithContext(ctx, method, c.URL+path, bytes.NewReader(b))
	if err != nil {
		return 0, nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	for k, vals := range headers {
		for _, v := range vals {
			req.Header.Add(k, v)
		}
	}
	return c.do(req)
}

// RedeemEarlyAccessCode redeems a GOAT-XXXX-XXXX invite code via POST /v1/early-access/redeem.
// Authenticates with Authorization: Bearer <bearerToken> when provided (required for unregistered
// waitlist accounts) and/or Ed25519 node PoP (accountId + RedeemEarlyAccessMessage(accountID, code, ts)).
// If Bearer returns 401 (e.g. expired JWT) and valid node PoP credentials are available, it retries once with PoP.
func (c *Client) RedeemEarlyAccessCode(ctx context.Context, id *ident.Identity, accountID, bearerToken, code string, now time.Time) (EarlyAccessStatus, error) {
	normalized := NormalizeEarlyAccessCode(code)
	if !ValidEarlyAccessCode(normalized) {
		return EarlyAccessStatus{}, ErrInvalidEarlyAccessCode
	}
	bearer := strings.TrimSpace(bearerToken)
	acctID := strings.TrimSpace(accountID)
	hasPop := id != nil && ValidAccountID(acctID)
	if bearer == "" && !hasPop {
		return EarlyAccessStatus{}, errors.New("login: bearer entitlement token or signed-in node identity is required")
	}
	if bearer != "" && !canSendBearerToHTTP(c.URL) {
		return EarlyAccessStatus{}, errors.New("login: bearer auth requires https (or loopback http)")
	}
	buildBody := func() map[string]any {
		reqBody := map[string]any{"code": normalized}
		if hasPop {
			ts := uint64(now.UnixMilli())
			proof := ed25519.Sign(id.SignPriv, RedeemEarlyAccessMessage(acctID, normalized, ts))
			reqBody["accountId"] = acctID
			reqBody["by"] = ident.B64.EncodeToString(id.SignPub)
			reqBody["ts"] = ts
			reqBody["proof"] = ident.B64.EncodeToString(proof)
		}
		return reqBody
	}

	var hdr http.Header
	if bearer != "" {
		hdr = http.Header{"Authorization": {"Bearer " + bearer}}
	}
	status, body, err := c.sendJSONWithHeaders(ctx, http.MethodPost, "/v1/early-access/redeem", buildBody(), hdr)
	if err != nil {
		return EarlyAccessStatus{}, err
	}
	if status == http.StatusUnauthorized && bearer != "" && hasPop {
		status, body, err = c.sendJSONWithHeaders(ctx, http.MethodPost, "/v1/early-access/redeem", buildBody(), nil)
		if err != nil {
			return EarlyAccessStatus{}, err
		}
	}
	switch status {
	case http.StatusOK:
		var out EarlyAccessStatus
		if err := json.Unmarshal(body, &out); err != nil || (!out.Redeemed && out.Status == "" && out.Tier == "") {
			return EarlyAccessStatus{}, fmt.Errorf("login: malformed early-access answer: %v", err)
		}
		normalizeEarlyAccessStatus(&out)
		return out, nil
	case http.StatusBadRequest, http.StatusNotFound:
		return EarlyAccessStatus{}, ErrInvalidEarlyAccessCode
	case http.StatusUnauthorized:
		return EarlyAccessStatus{}, ErrSignInRequired
	case http.StatusTooManyRequests:
		return EarlyAccessStatus{}, ErrRateLimited
	case http.StatusGone:
		var raw struct {
			Error string `json:"error"`
			Code  string `json:"code"`
		}
		_ = json.Unmarshal(body, &raw)
		code := raw.Error
		if code == "" {
			code = raw.Code
		}
		switch code {
		case "code_revoked":
			return EarlyAccessStatus{}, ErrRevokedEarlyAccessCode
		case "code_exhausted":
			return EarlyAccessStatus{}, ErrExhaustedEarlyAccessCode
		}
		return EarlyAccessStatus{}, ErrExpiredEarlyAccessCode
	case http.StatusConflict:
		return EarlyAccessStatus{}, parseConflictError(body, ErrAlreadyRedeemedEarly)
	}
	return EarlyAccessStatus{}, &HTTPError{Status: status, Body: string(body)}
}

// EarlyAccessStatus queries GET /v1/early-access/status authenticated via Authorization: Bearer <token>,
// matching goat-cloud/src/worker.ts authenticateBearerAccount (never placing tokens in URL query params
// and refusing cleartext non-loopback http:// URLs).
func (c *Client) EarlyAccessStatus(ctx context.Context, bearerToken string) (EarlyAccessStatus, error) {
	bearer := strings.TrimSpace(bearerToken)
	if bearer == "" {
		return EarlyAccessStatus{}, errors.New("login: bearer entitlement token is required")
	}
	if !canSendBearerToHTTP(c.URL) {
		return EarlyAccessStatus{}, errors.New("login: bearer auth requires https (or loopback http)")
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, c.URL+"/v1/early-access/status", nil)
	if err != nil {
		return EarlyAccessStatus{}, err
	}
	req.Header.Set("Authorization", "Bearer "+bearer)
	status, body, err := c.do(req)
	if err != nil {
		return EarlyAccessStatus{}, err
	}
	switch status {
	case http.StatusOK:
		var out EarlyAccessStatus
		if err := json.Unmarshal(body, &out); err != nil || (out.Status == "" && out.Tier == "") {
			return EarlyAccessStatus{}, fmt.Errorf("login: malformed early-access status: %v", err)
		}
		normalizeEarlyAccessStatus(&out)
		return out, nil
	case http.StatusNotFound:
		return EarlyAccessStatus{}, ErrAccountNotFound
	}
	return EarlyAccessStatus{}, &HTTPError{Status: status, Body: string(body)}
}
