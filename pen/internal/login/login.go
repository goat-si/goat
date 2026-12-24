// Package login speaks the Pen login service (contract "Accounts"): proofs, assertions, the device
// flow and the registry.
package login

import (
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/base32"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/strictjson"
)

// DefaultURL is the production GOAT 2 login service (goat-cloud). GOAT2_PEN_LOGIN or --login-url
// overrides it for staging or local test harnesses.
const DefaultURL = "https://auth.trygoat.ai"

// NoServiceYet is what login says when its login service URL was set to empty: DefaultURL names the service otherwise,
// so this is a missing setting, never a missing service (goat-si/goat#5537).
const NoServiceYet = "No login service URL is set; pass --login-url <https://...>"

// FleetResetHelpURL is where a person reaches GOAT support privately (the "Operator and contact" section of the
// privacy policy, which takes support and account requests). The login service keeps one fleet (mesh) per account and
// offers no way to reset that registration yourself (it has no reset page, and its device page only takes a user
// code; issue #6233), so a person who wants to bind another fleet asks support.
const FleetResetHelpURL = "https://trygoat.ai/privacy-policy/#operator"

// FleetResetHelp is the way on when the account's fleet registration (meshID) is in the way: ask support, from the
// account's own address, for that registration to be reset rather than for the account to be deleted.
func FleetResetHelp(meshID string) string {
	return fmt.Sprintf("email GOAT support from the account's address (contact: %s) and ask for the account's fleet registration (mesh %s) to be reset rather than the account deleted",
		FleetResetHelpURL, meshID)
}

const (
	// Supported identity providers.
	ProviderGoogle = "google"
	ProviderGitHub = "github"
	ProviderApple  = "apple"
)

// ValidProvider reports whether p is a supported identity provider.
func ValidProvider(p string) bool {
	return p == ProviderGoogle || p == ProviderGitHub || p == ProviderApple
}

func isASCIIAlphaNum(c byte) bool {
	return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9')
}

// ValidAccountID reports whether id is a valid canonical account identifier:
// 1..=128 ASCII chars, first char [A-Za-z0-9], remaining chars [A-Za-z0-9._:-], no "..".
func ValidAccountID(id string) bool {
	if len(id) < 1 || len(id) > maxAccountID {
		return false
	}
	if !isASCIIAlphaNum(id[0]) || strings.Contains(id, "..") {
		return false
	}
	for i := 1; i < len(id); i++ {
		c := id[i]
		if !isASCIIAlphaNum(c) && c != '.' && c != '_' && c != '-' && c != ':' {
			return false
		}
	}
	return true
}

const (
	startPrefix              = "pen-login/1 start"
	pollPrefix               = "pen-login/1 poll"
	forgetPrefix             = "pen-login/1 forget"
	registerPrefix           = "pen-login/1 register"
	entitlementRefreshPrefix = "pen-login/1 entitlement-refresh"
	assertionPrefix          = "pen-login/1 assertion"
	appleSignInPrefix        = "pen-login/1 apple-signin"
	deleteAccountPrefix      = "pen-login/1 delete-account"
	linkIdentityPrefix       = "pen-login/1 link-identity"
	redeemEarlyAccessPrefix  = "pen-login/1 early-access-redeem"
	fleetResetPrefix         = "pen-login/1 fleet-reset"
	// AssertionLifetime is exp - iat.
	AssertionLifetime = 600 * time.Second
	// Skew is the clock difference a member tolerates on iat and exp.
	Skew = 60 * time.Second
	// ForgetWindow is how far a forget's ts may be from the service's clock.
	ForgetWindow = 2 * time.Minute
	maxAssertion = 2048
	maxEmail     = 254
	maxAccountID = 128
)

var b32 = base32.StdEncoding.WithPadding(base32.NoPadding)

// Printable reports whether s has no C0 control character or DEL. An account's sub and email reach
// terminals (goat2-pen approve, goat2-pen ls), so they must not carry escape sequences.
func Printable(s string) bool {
	for i := 0; i < len(s); i++ {
		if s[i] < 0x20 || s[i] == 0x7f {
			return false
		}
	}
	return true
}

// Kid is lowercase base32 of SHA-256(pub)[0..5]: 8 characters.
func Kid(pub []byte) string {
	sum := sha256.Sum256(pub)
	return strings.ToLower(b32.EncodeToString(sum[:5]))
}

// Key is a login key as the service lists it.
type Key struct {
	Kid string `json:"kid"`
	Pub string `json:"pub"`
}

// PubKey decodes the key and checks its kid.
func (k Key) PubKey() (ed25519.PublicKey, error) {
	pub, err := ident.DecodeKey(k.Pub)
	if err != nil {
		return nil, err
	}
	if Kid(pub) != k.Kid {
		return nil, errors.New("login: key id does not match the key")
	}
	return pub, nil
}

// StartMessage is what a device/start proof signs.
func StartMessage(signPub, noisePub []byte, name string) []byte {
	m := append([]byte(startPrefix), signPub...)
	m = append(m, noisePub...)
	return append(m, name...)
}

// PollMessage is what a device/token proof signs: the prefix and the device code's 32 raw bytes
// (deviceCode is their base64url form). A code that does not decode signs its text, which the
// service refuses.
func PollMessage(deviceCode string) []byte {
	raw, err := ident.B64.DecodeString(deviceCode)
	if err != nil {
		raw = []byte(deviceCode)
	}
	return append([]byte(pollPrefix), raw...)
}

// ForgetMessage is what a mesh/forget proof signs; ts is in milliseconds.
func ForgetMessage(nodeID string, ts uint64) []byte {
	m := append([]byte(forgetPrefix), nodeID...)
	return binary.BigEndian.AppendUint64(m, ts)
}

// RegisterMessage is what a mesh/register proof signs: the prefix, SHA-256 of the assertion body
// and the mesh id (ASCII), so only the asserted node can use its assertion.
func RegisterMessage(assertionBody []byte, meshID string) []byte {
	sum := sha256.Sum256(assertionBody)
	m := append([]byte(registerPrefix), sum[:]...)
	return append(m, meshID...)
}

// FleetResetMessage is what a POST /v1/account/fleet/reset proof signs: "pen-login/1 fleet-reset" ||
// SHA-256(assertion body) || accountID || 0x00 || oldMeshID || 0x00 || newMeshID || uint64BE(ts), ts in milliseconds.
// oldMeshID is "" when the account has no registered mesh.
func FleetResetMessage(assertionBody []byte, accountID, oldMeshID, newMeshID string, ts uint64) []byte {
	sum := sha256.Sum256(assertionBody)
	m := append([]byte(fleetResetPrefix), sum[:]...)
	m = append(m, accountID...)
	m = append(m, 0)
	m = append(m, oldMeshID...)
	m = append(m, 0)
	m = append(m, newMeshID...)
	return binary.BigEndian.AppendUint64(m, ts)
}

// AppleSignInMessage is what an /v1/apple/signin proof signs.
func AppleSignInMessage(signPub, noisePub []byte, name, identityToken, nonce string) []byte {
	tokSum := sha256.Sum256([]byte(identityToken))
	nonceSum := sha256.Sum256([]byte(nonce))
	m := append([]byte(appleSignInPrefix), signPub...)
	m = append(m, noisePub...)
	m = append(m, tokSum[:]...)
	m = append(m, nonceSum[:]...)
	return append(m, name...)
}

// DeleteAccountMessage is what a DELETE /v1/account proof signs; ts is in milliseconds.
func DeleteAccountMessage(accountID string, ts uint64) []byte {
	m := append([]byte(deleteAccountPrefix), accountID...)
	return binary.BigEndian.AppendUint64(m, ts)
}

// EntitlementRefreshMessage is what a POST /v1/entitlement/refresh PoP proof signs; ts is in
// milliseconds. Matches goat-cloud/src/crypto.ts entitlementRefreshMessage byte-for-byte:
// "pen-login/1 entitlement-refresh" || UTF8(accountID) || uint64BE(tsMs).
func EntitlementRefreshMessage(accountID string, ts uint64) []byte {
	m := append([]byte(entitlementRefreshPrefix), accountID...)
	return binary.BigEndian.AppendUint64(m, ts)
}

// VouchMessage is the proof for a member registration, with raw public keys and a millisecond timestamp.
func VouchMessage(accountID, meshID string, signPub, noisePub []byte, ts uint64) []byte {
	m := append([]byte("pen-login/1 mesh-vouch"), accountID...)
	m = append(m, 0)
	m = append(m, meshID...)
	m = append(m, 0)
	m = append(m, signPub...)
	m = append(m, noisePub...)
	return binary.BigEndian.AppendUint64(m, ts)
}

// LinkIdentityMessage is what an /v1/account/identities/link proof signs.
func LinkIdentityMessage(assertionBody []byte, provider, identityToken string) []byte {
	aSum := sha256.Sum256(assertionBody)
	tSum := sha256.Sum256([]byte(identityToken))
	m := append([]byte(linkIdentityPrefix), aSum[:]...)
	m = append(m, provider...)
	m = append(m, 0)
	return append(m, tSum[:]...)
}

// NormalizeEarlyAccessCode trims surrounding whitespace and uppercases an early-access invite code.
func NormalizeEarlyAccessCode(code string) string {
	return strings.ToUpper(strings.TrimSpace(code))
}

// ValidEarlyAccessCode reports whether code matches the canonical GOAT-XXXX-XXXX format
// (case-insensitive on input; 4 + 4 ASCII alphanumerics).
func ValidEarlyAccessCode(code string) bool {
	c := NormalizeEarlyAccessCode(code)
	if len(c) != 14 || !strings.HasPrefix(c, "GOAT-") || c[9] != '-' {
		return false
	}
	for i := 5; i < 9; i++ {
		if !isASCIIAlphaNum(c[i]) {
			return false
		}
	}
	for i := 10; i < 14; i++ {
		if !isASCIIAlphaNum(c[i]) {
			return false
		}
	}
	return true
}

// RedeemEarlyAccessMessage is what a POST /v1/early-access/redeem proof signs; ts is in milliseconds.
// Matches goat-cloud/src/crypto.ts redeemEarlyAccessMessage byte-for-byte:
// "pen-login/1 early-access-redeem" || accountID || 0x00 || sha256(normalizedCode) || uint64BE(ts).
func RedeemEarlyAccessMessage(accountID, code string, ts uint64) []byte {
	sum := sha256.Sum256([]byte(NormalizeEarlyAccessCode(code)))
	m := append([]byte(redeemEarlyAccessPrefix), accountID...)
	m = append(m, 0)
	m = append(m, sum[:]...)
	return binary.BigEndian.AppendUint64(m, ts)
}

// AssertionBody is an assertion's signed content.
type AssertionBody struct {
	V         int    `json:"v"`
	Iss       string `json:"iss"`
	Kid       string `json:"kid"`
	Sub       string `json:"sub"`
	Email     string `json:"email"`
	SignPub   string `json:"signPub"`
	NoisePub  string `json:"noisePub"`
	Iat       int64  `json:"iat"`
	Exp       int64  `json:"exp"`
	AccountID string `json:"accountId,omitempty"`
	Provider  string `json:"provider,omitempty"`
}

// CanonicalAccountID returns AccountID when present, falling back to Sub for legacy assertions.
func (b AssertionBody) CanonicalAccountID() string {
	if b.AccountID != "" {
		return b.AccountID
	}
	return b.Sub
}

// Assertion is the login service's statement that a node key belongs to a Google account.
type Assertion struct {
	Body []byte
	Sig  []byte
	A    AssertionBody
}

type signedJSON struct {
	Body string `json:"body"`
	Sig  string `json:"sig"`
}

func (a *Assertion) MarshalJSON() ([]byte, error) {
	return json.Marshal(signedJSON{Body: ident.B64.EncodeToString(a.Body), Sig: ident.B64.EncodeToString(a.Sig)})
}

// UnmarshalJSON decodes the wire form and parses the body; call Check before trusting it.
func (a *Assertion) UnmarshalJSON(b []byte) error {
	var s signedJSON
	if err := strictjson.Unmarshal(b, &s); err != nil {
		return fmt.Errorf("login: assertion: %w", err)
	}
	body, err1 := ident.B64.DecodeString(s.Body)
	sig, err2 := ident.B64.DecodeString(s.Sig)
	if err1 != nil || err2 != nil || len(sig) != ed25519.SignatureSize || len(body) > maxAssertion {
		return errors.New("login: assertion encoding")
	}
	var ab AssertionBody
	if err := strictjson.Unmarshal(body, &ab); err != nil {
		return fmt.Errorf("login: assertion body: %w", err)
	}
	a.Body, a.Sig, a.A = body, sig, ab
	return nil
}

// Hash is base64url SHA-256 of the body (what an admit's "assertion" names).
func (a *Assertion) Hash() string {
	sum := sha256.Sum256(a.Body)
	return ident.B64.EncodeToString(sum[:])
}

func assertionDigest(body []byte) []byte {
	sum := sha256.Sum256(body)
	return append([]byte(assertionPrefix), sum[:]...)
}

// Issue signs an assertion (the login service's side; the Go fake uses it).
func Issue(priv ed25519.PrivateKey, iss, sub, email string, signPub, noisePub []byte, now time.Time) (*Assertion, error) {
	return IssueWithAccount(priv, iss, sub, email, "", "", signPub, noisePub, now)
}

// IssueWithAccount signs an assertion with optional canonical accountId and identity provider.
func IssueWithAccount(priv ed25519.PrivateKey, iss, sub, email, accountID, provider string, signPub, noisePub []byte, now time.Time) (*Assertion, error) {
	ab := AssertionBody{V: 1, Iss: iss, Kid: Kid(priv.Public().(ed25519.PublicKey)), Sub: sub, Email: email,
		SignPub: ident.B64.EncodeToString(signPub), NoisePub: ident.B64.EncodeToString(noisePub),
		Iat: now.Unix(), Exp: now.Add(AssertionLifetime).Unix(), AccountID: accountID, Provider: provider}
	body, err := json.Marshal(ab)
	if err != nil {
		return nil, err
	}
	return &Assertion{Body: body, Sig: ed25519.Sign(priv, assertionDigest(body)), A: ab}, nil
}

// Binding is a mesh's account binding: which login service, key, and account it trusts.
type Binding struct {
	LoginURL  string
	Key       Key
	Sub       string
	AccountID string
	Provider  string
}

// ErrClockSkew marks a refusal for time, so a person can fix their clock.
var ErrClockSkew = errors.New("clock skew")

// Verify checks the signature under key and the body's form (the joining side's check of its own
// assertion and the registry's).
func (a *Assertion) Verify(key Key) error {
	pub, err := key.PubKey()
	if err != nil {
		return err
	}
	b := a.A
	if b.V != 1 || b.Kid != key.Kid {
		return errors.New("login: assertion is not signed by this login key")
	}
	if !ed25519.Verify(pub, assertionDigest(a.Body), a.Sig) {
		return errors.New("login: assertion signature")
	}
	if b.Sub == "" || len(b.Email) > maxEmail || !Printable(b.Sub) || !Printable(b.Email) || b.Exp-b.Iat != int64(AssertionLifetime/time.Second) {
		return errors.New("login: assertion body")
	}
	if b.AccountID != "" && !ValidAccountID(b.AccountID) {
		return errors.New("login: assertion accountId")
	}
	if b.Provider != "" && !ValidProvider(b.Provider) {
		return errors.New("login: assertion provider")
	}
	if _, err := ident.DecodeKey(b.SignPub); err != nil {
		return err
	}
	if _, err := ident.DecodeKey(b.NoisePub); err != nil {
		return err
	}
	return nil
}

// Check is a member's full check against its mesh binding (contract "Account join"): the key id
// names the binding's key and the signature verifies, iss is the binding's login URL, the account
// matches (by canonical AccountID when bound, or by provider+Sub otherwise, never cross-matching
// AccountID against Sub), and now is within [iat - 60 s, exp + 60 s).
func (a *Assertion) Check(b Binding, now time.Time) error {
	if err := a.Verify(b.Key); err != nil {
		return err
	}
	if a.A.Iss != b.LoginURL {
		return errors.New("login: assertion from another login service")
	}
	if b.AccountID != "" {
		if a.A.AccountID == "" || a.A.AccountID != b.AccountID {
			return errors.New("login: assertion for another account")
		}
	} else {
		aProv := a.A.Provider
		if aProv == "" {
			aProv = ProviderGoogle
		}
		bProv := b.Provider
		if bProv == "" {
			bProv = ProviderGoogle
		}
		if a.A.Sub != b.Sub || aProv != bProv {
			return errors.New("login: assertion for another Google account")
		}
	}
	if time.Unix(a.A.Iat, 0).After(now.Add(Skew)) {
		return fmt.Errorf("%w: the assertion was issued in the future; check this machine's clock", ErrClockSkew)
	}
	if !now.Before(time.Unix(a.A.Exp, 0).Add(Skew)) {
		return fmt.Errorf("%w or an expired sign-in: the assertion expired; sign in again or check the clocks", ErrClockSkew)
	}
	return nil
}

// ForKeys reports whether the assertion names exactly these node keys.
func (a *Assertion) ForKeys(signPub, noisePub []byte) bool {
	return a.A.SignPub == ident.B64.EncodeToString(signPub) && a.A.NoisePub == ident.B64.EncodeToString(noisePub)
}
