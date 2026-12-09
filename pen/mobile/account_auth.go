package mobile

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"errors"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// PhoneAccountStreamName is the dedicated KindAccount (0x04) stream name for zero-trust
	// Mobile OAuth phone admission. Never routed to mesh.AdmitAccount or accountVerified.
	PhoneAccountStreamName = "account-phone"

	phoneAdmissionMaxFrameBytes = 4096
	phoneAdmissionDefaultWait   = 5 * time.Minute
	phoneAdmissionDialTimeout   = 20 * time.Second
)

// Closed allowlisted error codes returned across the Go -> Swift/Kotlin -> JS boundary.
// Never pass raw server bodies, JWTs, or assertion payloads across this boundary.
const (
	ErrCodeAdmissionOffline         = "admission_offline"
	ErrCodeAdmissionDenied          = "admission_denied"
	ErrCodeAdmissionExpired         = "admission_expired"
	ErrCodeAdmissionFull            = "admission_full"
	ErrCodeAdmissionBusy            = "admission_busy"
	ErrCodeAdmissionChannelMismatch = "admission_channel_mismatch"
	ErrCodeAdmissionSASMismatch     = "admission_sas_mismatch"
	ErrCodeAdmissionCancelled       = "admission_cancelled"
	ErrCodeAdmissionFailed          = "admission_failed"
	ErrCodeAuthInvalidToken         = "auth_invalid_token"
	ErrCodeAuthExpired              = "auth_expired"
	ErrCodeAuthKeyUntrusted         = "auth_key_untrusted"
)

// NormalizePenDeviceName converts an arbitrary device display name (e.g. "Jun's iPhone") into a
// valid Pen node/stream name matching ident.ValidName (`[a-z0-9][a-z0-9._-]{0,31}`).
func NormalizePenDeviceName(raw string) string {
	lower := strings.ToLower(strings.TrimSpace(raw))
	var b strings.Builder
	prevDash := false
	for i := 0; i < len(lower) && b.Len() < 32; i++ {
		c := lower[i]
		isAlnum := (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9')
		if isAlnum {
			b.WriteByte(c)
			prevDash = false
		} else if (c == '-' || c == '_' || c == '.' || c == ' ') && b.Len() > 0 && !prevDash {
			b.WriteByte('-')
			prevDash = true
		}
	}
	out := strings.TrimRight(b.String(), "-_.")
	if ident.ValidName(out) {
		return out
	}
	return "phone"
}

// SignDeviceStartProof produces the base64url Ed25519 proof required by POST /v1/device/start.
func SignDeviceStartProof(id *Identity, name string) (string, error) {
	if id == nil || id.id == nil {
		return "", errors.New("mobile: identity is required")
	}
	trimmed := strings.TrimSpace(name)
	if !ident.ValidName(trimmed) {
		return "", errors.New("mobile: invalid device name")
	}
	sig := ed25519.Sign(id.id.SignPriv, login.StartMessage(id.id.SignPub, id.id.NoisePub, trimmed))
	return ident.B64.EncodeToString(sig), nil
}

// SignDevicePollProof produces the base64url Ed25519 proof required by POST /v1/device/token.
func SignDevicePollProof(id *Identity, deviceCode string) (string, error) {
	if id == nil || id.id == nil {
		return "", errors.New("mobile: identity is required")
	}
	if strings.TrimSpace(deviceCode) == "" {
		return "", errors.New("mobile: device code is required")
	}
	sig := ed25519.Sign(id.id.SignPriv, login.PollMessage(deviceCode))
	return ident.B64.EncodeToString(sig), nil
}

type verifiedMobileMember struct {
	NodeID   string `json:"nodeId"`
	NoisePub string `json:"noisePub"`
	Name     string `json:"name"`
}

type verifiedMobileTokenSummary struct {
	AccountID   string                 `json:"accountId"`
	Sub         string                 `json:"sub"`
	Email       string                 `json:"email,omitempty"`
	DisplayName string                 `json:"displayName,omitempty"`
	Provider    string                 `json:"provider"`
	MeshID      string                 `json:"meshId,omitempty"`
	Members     []verifiedMobileMember `json:"members"`
	// RosterUnverified is always true for /v1/device/token responses because login.AssertionBody
	// does not sign tok.Mesh; clients MUST treat these entries as unverified bootstrap hints only
	// (requiring 6-digit SAS + 1-click Desktop approval) and MUST validate E2EE presence exclusively
	// against the desktop-authenticated member list returned by GET /api/account/room-key.
	RosterUnverified bool  `json:"rosterUnverified"`
	ExpiresAtSec     int64 `json:"expiresAtSec"`
}

// VerifyLoginToken cryptographically verifies a raw /v1/device/token JSON response against an
// anchored keyset fetched from GET {loginURL}/v1/keys, enforcing signature validity, exact key
// pinning (never trusting a self-asserted LoginKey), issuer/account binding, phone key binding,
// and current-time assertion validity (Iat/Exp with login.Skew).
// Returns a sanitized JSON summary (zero raw tokens or assertions).
func VerifyLoginToken(id *Identity, loginURL, provider, keysJSON, tokenJSON string, nowUnixSec int64) (string, error) {
	if id == nil || id.id == nil {
		return "", errors.New(ErrCodeAuthInvalidToken)
	}
	normURL := strings.TrimRight(strings.TrimSpace(loginURL), "/")
	if normURL == "" {
		return "", errors.New(ErrCodeAuthInvalidToken)
	}
	var keysPayload struct {
		Keys []login.Key `json:"keys"`
	}
	if err := json.Unmarshal([]byte(keysJSON), &keysPayload); err != nil || len(keysPayload.Keys) == 0 {
		return "", errors.New(ErrCodeAuthKeyUntrusted)
	}
	var tok login.Token
	if err := json.Unmarshal([]byte(tokenJSON), &tok); err != nil || tok.Assertion == nil {
		return "", errors.New(ErrCodeAuthInvalidToken)
	}
	defer func() {
		if tok.Assertion != nil {
			zeroBytes(tok.Assertion.Body)
			zeroBytes(tok.Assertion.Sig)
		}
		tok.Entitlement = ""
	}()

	// Anchor tok.LoginKey strictly against the externally fetched /v1/keys keyset.
	var anchored *login.Key
	for i := range keysPayload.Keys {
		k := keysPayload.Keys[i]
		if k.Kid != "" && k.Kid == tok.LoginKey.Kid && k.Pub != "" && k.Pub == tok.LoginKey.Pub {
			if _, err := k.PubKey(); err == nil {
				cp := k
				anchored = &cp
				break
			}
		}
	}
	if anchored == nil {
		return "", errors.New(ErrCodeAuthKeyUntrusted)
	}

	now := time.Unix(nowUnixSec, 0)
	if nowUnixSec <= 0 {
		now = time.Now()
	}
	canonicalAccountID := tok.Account.CanonicalAccountID()
	b := login.Binding{
		LoginURL:  normURL,
		Key:       *anchored,
		Sub:       tok.Account.Sub,
		AccountID: canonicalAccountID,
		Provider:  strings.TrimSpace(provider),
	}
	if err := tok.Assertion.Check(b, now); err != nil {
		if strings.Contains(strings.ToLower(err.Error()), "expired") {
			return "", errors.New(ErrCodeAuthExpired)
		}
		return "", errors.New(ErrCodeAuthInvalidToken)
	}
	if !tok.Assertion.ForKeys(id.id.SignPub, id.id.NoisePub) {
		return "", errors.New(ErrCodeAuthInvalidToken)
	}

	members := make([]verifiedMobileMember, 0)
	var meshID string
	if tok.Mesh != nil {
		meshID = strings.TrimSpace(tok.Mesh.MeshID)
		for _, m := range tok.Mesh.Members {
			if !ident.ValidNodeID(m.NodeID) {
				continue
			}
			if _, err := ident.DecodeKey(m.NoisePub); err != nil {
				continue
			}
			members = append(members, verifiedMobileMember{
				NodeID:   m.NodeID,
				NoisePub: m.NoisePub,
				Name:     strings.TrimSpace(m.Name),
			})
		}
	}
	prov := strings.TrimSpace(tok.Account.Provider)
	if prov == "" {
		prov = strings.TrimSpace(provider)
	}
	if prov == "" {
		prov = login.ProviderGoogle
	}
	out := verifiedMobileTokenSummary{
		AccountID:        canonicalAccountID,
		Sub:              tok.Account.Sub,
		Email:            tok.Account.Email,
		DisplayName:      tok.Account.DisplayName,
		Provider:         prov,
		MeshID:           meshID,
		Members:          members,
		RosterUnverified: true,
		ExpiresAtSec:     tok.Assertion.A.Exp,
	}
	raw, err := json.Marshal(out)
	if err != nil {
		return "", errors.New(ErrCodeAuthInvalidToken)
	}
	return string(raw), nil
}

// PhoneAdmissionListener receives lifecycle updates for a zero-trust mobile account admission request.
// All parameter types are gomobile-compatible.
type PhoneAdmissionListener interface {
	OnQueued(queuedJSON string)
	OnAdmitted(admittedJSON string)
	OnDenied(reason string)
	OnError(code string)
}

// PhoneAdmission tracks an in-flight KindAccount (account-phone) admission stream.
type PhoneAdmission struct {
	ctx    context.Context
	cancel context.CancelFunc
	done   chan struct{}
	once   sync.Once
}

// Cancel aborts the admission stream immediately. Safe to call multiple times.
func (a *PhoneAdmission) Cancel() {
	if a == nil {
		return
	}
	a.once.Do(func() {
		a.cancel()
	})
}

// Wait blocks until the admission goroutine exits (primarily for Go tests).
func (a *PhoneAdmission) Wait() {
	if a == nil {
		return
	}
	<-a.done
}

type phoneAssertionMsg struct {
	T           string          `json:"t"`
	Assertion   json.RawMessage `json:"assertion"`
	DisplayName string          `json:"displayName,omitempty"`
	Platform    string          `json:"platform"`
	AppVersion  string          `json:"appVersion,omitempty"`
}

type phoneAdmissionReply struct {
	T             string `json:"t"`
	RequestID     string `json:"requestId,omitempty"`
	SAS           string `json:"sas,omitempty"`
	Fingerprint   string `json:"fingerprint,omitempty"`
	ExpiresAt     int64  `json:"expiresAt,omitempty"`
	DeviceID      string `json:"deviceId,omitempty"`
	EnvironmentID string `json:"environmentId,omitempty"`
	Label         string `json:"label,omitempty"`
	Reason        string `json:"reason,omitempty"`
}

func sanitizeAdmissionName(raw string) string {
	return NormalizePenDeviceName(raw)
}

func sanitizeDisplayName(raw string) string {
	var b strings.Builder
	for _, r := range strings.TrimSpace(raw) {
		if r < 0x20 || r == 0x7f || r == '\u2028' || r == '\u2029' {
			continue
		}
		if b.Len() >= 64 {
			break
		}
		b.WriteRune(r)
	}
	out := strings.TrimSpace(b.String())
	if out == "" {
		return "Phone"
	}
	return out
}

func sanitizeAdmissionPlatform(raw string) string {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "ios":
		return "ios"
	case "android":
		return "android"
	default:
		return "mobile"
	}
}

func mapAdmissionDialError(err error) string {
	if err == nil {
		return ErrCodeAdmissionFailed
	}
	if errors.Is(err, context.Canceled) {
		return ErrCodeAdmissionCancelled
	}
	if errors.Is(err, context.DeadlineExceeded) {
		return ErrCodeAdmissionExpired
	}
	switch relay.CodeOf(err) {
	case wire.CodeOffline:
		return ErrCodeAdmissionOffline
	case wire.CodeNotAdmitted:
		return ErrCodeAdmissionDenied
	case wire.CodeCaps:
		return ErrCodeAdmissionBusy
	}
	if errors.Is(err, ErrNodeOffline) {
		return ErrCodeAdmissionOffline
	}
	if errors.Is(err, ErrNotAdmitted) || errors.Is(err, ErrNotListed) {
		return ErrCodeAdmissionDenied
	}
	if errors.Is(err, ErrNodeBusy) {
		return ErrCodeAdmissionBusy
	}
	return ErrCodeAdmissionFailed
}

func mapAdmissionDenyReason(reason string) string {
	switch strings.ToLower(strings.TrimSpace(reason)) {
	case "declined", "denied":
		return ErrCodeAdmissionDenied
	case "expired":
		return ErrCodeAdmissionExpired
	case "full":
		return ErrCodeAdmissionFull
	case "channel_mismatch":
		return ErrCodeAdmissionChannelMismatch
	default:
		return ErrCodeAdmissionDenied
	}
}

// RequestPhoneAccountAdmission opens a dedicated Noise_IK KindAccount (0x04, stream "account-phone")
// session to node, sends the verified login assertion exclusively inside the E2EE Noise channel,
// verifies the returned 6-digit SAS against the local Noise handshake hash, and waits for explicit
// 1-click Desktop approval before returning admitted device metadata.
func RequestPhoneAccountAdmission(
	id *Identity,
	node *Node,
	assertionJSON string,
	phoneName string,
	platform string,
	appVersion string,
	timeoutMs int,
	listener PhoneAdmissionListener,
) (*PhoneAdmission, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	if node == nil {
		return nil, errors.New("mobile: node is required")
	}
	assertionBytes := bytes.TrimSpace([]byte(assertionJSON))
	if len(assertionBytes) == 0 || len(assertionBytes) > phoneAdmissionMaxFrameBytes-256 {
		return nil, errors.New(ErrCodeAuthInvalidToken)
	}
	var checkObj map[string]any
	if err := json.Unmarshal(assertionBytes, &checkObj); err != nil || checkObj == nil {
		return nil, errors.New(ErrCodeAuthInvalidToken)
	}
	waitDur := phoneAdmissionDefaultWait
	if timeoutMs > 0 {
		waitDur = time.Duration(timeoutMs) * time.Millisecond
		if waitDur > phoneAdmissionDefaultWait {
			waitDur = phoneAdmissionDefaultWait
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), waitDur)
	adm := &PhoneAdmission{
		ctx:    ctx,
		cancel: cancel,
		done:   make(chan struct{}),
	}

	safeName := sanitizeAdmissionName(phoneName)
	safeDisplayName := sanitizeDisplayName(phoneName)
	safePlatform := sanitizeAdmissionPlatform(platform)
	safeVersion := strings.TrimSpace(appVersion)
	if len(safeVersion) > 32 {
		safeVersion = safeVersion[:32]
	}
	assertionCopy := append([]byte(nil), assertionBytes...)

	go func() {
		defer close(adm.done)
		defer zeroBytes(assertionCopy)
		defer cancel()

		emitError := func(code string) {
			if listener != nil {
				listener.OnError(code)
			}
		}
		emitDenied := func(reason string) {
			if listener != nil {
				listener.OnDenied(reason)
			}
		}

		dialTimeout := min(phoneAdmissionDialTimeout, waitDur)
		dctx, dcancel := context.WithTimeout(ctx, dialTimeout)
		sec, _, err := openSecure(dctx, id, node, session.KindAccount, nil, session.Payload{
			V:      1,
			Stream: PhoneAccountStreamName,
			Name:   safeName,
		})
		dcancel()
		if err != nil {
			emitError(mapAdmissionDialError(err))
			return
		}
		defer sec.Close(wire.CodeNormal)

		localSAS := session.PairCode(session.PairSAS(sec.HandshakeHash))
		localFP := ident.Fingerprint(id.id.NoisePub)

		msgBytes, err := json.Marshal(phoneAssertionMsg{
			T:           "phone-assertion",
			Assertion:   json.RawMessage(assertionCopy),
			DisplayName: safeDisplayName,
			Platform:    safePlatform,
			AppVersion:  safeVersion,
		})
		if err != nil || len(msgBytes) > phoneAdmissionMaxFrameBytes {
			emitError(ErrCodeAuthInvalidToken)
			return
		}
		if err := sec.Send(msgBytes); err != nil {
			emitError(mapAdmissionDialError(err))
			return
		}
		zeroBytes(msgBytes)

		queuedSeen := false
		for {
			raw, err := sec.Recv(ctx)
			if err != nil {
				if ctx.Err() != nil {
					if errors.Is(ctx.Err(), context.Canceled) {
						emitError(ErrCodeAdmissionCancelled)
					} else {
						emitError(ErrCodeAdmissionExpired)
					}
					return
				}
				emitError(mapAdmissionDialError(err))
				return
			}
			if len(raw) == 0 || len(raw) > phoneAdmissionMaxFrameBytes {
				emitError(ErrCodeAdmissionFailed)
				return
			}
			var rep phoneAdmissionReply
			if err := json.Unmarshal(raw, &rep); err != nil {
				emitError(ErrCodeAdmissionFailed)
				return
			}
			switch rep.T {
			case "queued":
				if queuedSeen {
					continue
				}
				// Cryptographic SAS binding check: desktop's SAS MUST equal our local Noise HandshakeHash SAS.
				if strings.TrimSpace(rep.SAS) != localSAS {
					emitError(ErrCodeAdmissionSASMismatch)
					return
				}
				queuedSeen = true
				if listener != nil {
					out, _ := json.Marshal(map[string]any{
						"requestId":   rep.RequestID,
						"sas":         localSAS,
						"fingerprint": localFP,
						"expiresAt":   rep.ExpiresAt,
					})
					listener.OnQueued(string(out))
				}
			case "admitted":
				if strings.TrimSpace(rep.DeviceID) == "" || strings.TrimSpace(rep.EnvironmentID) == "" {
					emitError(ErrCodeAdmissionFailed)
					return
				}
				if listener != nil {
					out, _ := json.Marshal(map[string]any{
						"deviceId":      strings.TrimSpace(rep.DeviceID),
						"environmentId": strings.TrimSpace(rep.EnvironmentID),
						"label":         strings.TrimSpace(rep.Label),
					})
					listener.OnAdmitted(string(out))
				}
				return
			case "denied":
				emitDenied(mapAdmissionDenyReason(rep.Reason))
				return
			default:
				emitError(ErrCodeAdmissionFailed)
				return
			}
		}
	}()

	return adm, nil
}
