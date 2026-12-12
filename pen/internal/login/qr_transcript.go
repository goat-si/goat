package login

import (
	"crypto/ed25519"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"net/url"
	"strconv"
	"strings"
)

const (
	// TempWebScope is the fixed least-privilege read-only scope for TempWebGrantV1.
	TempWebScope = "temporary_web_session"

	phoneBindPairPrefix    = "goat2-phone-bind-pair/v1\x00"
	phoneBindSessionPrefix = "goat2-phone-bind-session/v1\x00"
	meshJoinApprovePrefix  = "goat2-qr-mesh-join/v1\x00"
	tempWebGrantPrefix     = "goat2-temp-web-grant/v1\x00"
)

var strictB64 = base64.RawURLEncoding.Strict()

func appendLP(dst []byte, s string) []byte {
	dst = binary.BigEndian.AppendUint32(dst, uint32(len(s)))
	return append(dst, s...)
}

func decodeStrictKey32(s string) ([]byte, error) {
	if len(s) != 43 {
		return nil, errors.New("login: key must be 43 canonical base64url characters")
	}
	b, err := strictB64.DecodeString(s)
	if err != nil || len(b) != 32 {
		return nil, errors.New("login: key is not canonical 32-byte base64url")
	}
	return b, nil
}

func decodeStrictSig64(s string) ([]byte, error) {
	if len(s) != 86 {
		return nil, errors.New("login: signature must be 86 canonical base64url characters")
	}
	b, err := strictB64.DecodeString(s)
	if err != nil || len(b) != ed25519.SignatureSize {
		return nil, errors.New("login: signature is not canonical 64-byte base64url")
	}
	return b, nil
}

// DevicePubKeyHash computes base64url(SHA-256(signPub(32) || 0x00 || noisePub(32))).
func DevicePubKeyHash(signPub, noisePub []byte) (string, error) {
	if len(signPub) != 32 || len(noisePub) != 32 {
		return "", errors.New("login: signPub and noisePub must each be 32 bytes")
	}
	buf := make([]byte, 0, 65)
	buf = append(buf, signPub...)
	buf = append(buf, 0x00)
	buf = append(buf, noisePub...)
	sum := sha256.Sum256(buf)
	return strictB64.EncodeToString(sum[:]), nil
}

// PhoneBindPairV1 returns the canonical transcript for binding a phone's Ed25519 approval key
// during interactive SAS pairing:
// "goat2-phone-bind-pair/v1\x00" || noisePub(32) || handshakeHash(32) || signPub(32).
func PhoneBindPairV1(noisePub, handshakeHash, signPub []byte) ([]byte, error) {
	if len(noisePub) != 32 || len(handshakeHash) != 32 || len(signPub) != 32 {
		return nil, errors.New("login: phone bind pair inputs must each be 32 bytes")
	}
	out := make([]byte, 0, len(phoneBindPairPrefix)+96)
	out = append(out, phoneBindPairPrefix...)
	out = append(out, noisePub...)
	out = append(out, handshakeHash...)
	out = append(out, signPub...)
	return out, nil
}

// PhoneBindSessionV1 returns the canonical transcript for binding a phone's Ed25519 approval key
// on an already-paired owner phone (confirmed via LocalUiOnly Desktop prompt):
// "goat2-phone-bind-session/v1\x00" || lp(meshID) || lp(phoneID) || uint64BE(pairingGen) || noisePub(32) || signPub(32).
func PhoneBindSessionV1(meshID, phoneID string, pairingGen uint64, noisePub, signPub []byte) ([]byte, error) {
	if meshID == "" || phoneID == "" {
		return nil, errors.New("login: meshID and phoneID are required")
	}
	if len(noisePub) != 32 || len(signPub) != 32 {
		return nil, errors.New("login: noisePub and signPub must each be 32 bytes")
	}
	out := make([]byte, 0, len(phoneBindSessionPrefix)+8+len(meshID)+len(phoneID)+8+64)
	out = append(out, phoneBindSessionPrefix...)
	out = appendLP(out, meshID)
	out = appendLP(out, phoneID)
	out = binary.BigEndian.AppendUint64(out, pairingGen)
	out = append(out, noisePub...)
	out = append(out, signPub...)
	return out, nil
}

// MeshJoinApproveV1 returns the canonical length-prefixed Ed25519 transcript signed by a trusted
// phone to permanently admit a new machine into the mesh:
// "goat2-qr-mesh-join/v1\x00" || lp(meshID) || lp(accountID) || lp(approverNodeID) ||
// lp(requestID) || lp(joinChallenge) || uint64BE(qrExpiresAtMs) || newDeviceSignPub(32) ||
// newDeviceNoisePub(32) || lp(hostFingerprint) || lp(verifyCode) || lp(approverPhoneID) ||
// approverSignPub(32) || uint64BE(approvedAtMs).
func MeshJoinApproveV1(
	meshID, accountID, approverNodeID, requestID, joinChallenge string,
	qrExpiresAtMs uint64,
	newDeviceSignPub, newDeviceNoisePub []byte,
	hostFingerprint, verifyCode, approverPhoneID string,
	approverSignPub []byte,
	approvedAtMs uint64,
) ([]byte, error) {
	if meshID == "" || accountID == "" || approverNodeID == "" || requestID == "" ||
		joinChallenge == "" || hostFingerprint == "" || verifyCode == "" || approverPhoneID == "" {
		return nil, errors.New("login: mesh join approval transcript fields must be non-empty")
	}
	if len(newDeviceSignPub) != 32 || len(newDeviceNoisePub) != 32 || len(approverSignPub) != 32 {
		return nil, errors.New("login: mesh join approval public keys must each be 32 bytes")
	}
	out := make([]byte, 0, len(meshJoinApprovePrefix)+256)
	out = append(out, meshJoinApprovePrefix...)
	out = appendLP(out, meshID)
	out = appendLP(out, accountID)
	out = appendLP(out, approverNodeID)
	out = appendLP(out, requestID)
	out = appendLP(out, joinChallenge)
	out = binary.BigEndian.AppendUint64(out, qrExpiresAtMs)
	out = append(out, newDeviceSignPub...)
	out = append(out, newDeviceNoisePub...)
	out = appendLP(out, hostFingerprint)
	out = appendLP(out, verifyCode)
	out = appendLP(out, approverPhoneID)
	out = append(out, approverSignPub...)
	out = binary.BigEndian.AppendUint64(out, approvedAtMs)
	return out, nil
}

// TempWebGrantV1 is a mobile-signed, single-host-audience, read-only ephemeral web session grant.
type TempWebGrantV1 struct {
	V               int    `json:"v"`
	GrantID         string `json:"grantId"`
	AccountID       string `json:"accountId"`
	MeshID          string `json:"meshId"`
	TargetNodeID    string `json:"targetNodeId"`
	SessionID       string `json:"sessionId"`
	Nonce           string `json:"nonce"`
	Origin          string `json:"origin"`
	WebSignPub      string `json:"webSignPub"`
	WebNoisePub     string `json:"webNoisePub"`
	Scope           string `json:"scope"`
	IssuedAtMs      uint64 `json:"issuedAtMs"`
	ExpiresAtMs     uint64 `json:"expiresAtMs"`
	IdleTimeoutMs   uint64 `json:"idleTimeoutMs"`
	ApproverPhoneID string `json:"approverPhoneId"`
	ApproverSignPub string `json:"approverSignPub"`
	BrowserLabel    string `json:"browserLabel,omitempty"`
	IPRegion        string `json:"ipRegion,omitempty"`
	Sig             string `json:"sig"`
}

// TempWebGrantV1Transcript builds the canonical length-prefixed Ed25519 transcript for g:
// "goat2-temp-web-grant/v1\x00" || lp(accountId) || lp(meshId) || lp(targetNodeId) ||
// lp(grantId) || lp(sessionId) || lp(nonce) || lp(origin) || webSignPub(32) || webNoisePub(32) ||
// lp("temporary_web_session") || uint64BE(issuedAtMs) || uint64BE(expiresAtMs) ||
// uint64BE(idleTimeoutMs) || lp(approverPhoneId) || approverSignPub(32).
func TempWebGrantV1Transcript(g *TempWebGrantV1) ([]byte, error) {
	if g == nil {
		return nil, errors.New("login: temp web grant is nil")
	}
	if g.V != 1 {
		return nil, fmt.Errorf("login: unsupported temp web grant version %d", g.V)
	}
	if g.Scope != TempWebScope {
		return nil, fmt.Errorf("login: invalid temp web grant scope %q", g.Scope)
	}
	if g.AccountID == "" || g.MeshID == "" || g.TargetNodeID == "" || g.GrantID == "" ||
		g.SessionID == "" || g.Nonce == "" || g.Origin == "" || g.ApproverPhoneID == "" {
		return nil, errors.New("login: temp web grant required fields must be non-empty")
	}
	webSignPub, err := decodeStrictKey32(g.WebSignPub)
	if err != nil {
		return nil, fmt.Errorf("login: webSignPub: %w", err)
	}
	webNoisePub, err := decodeStrictKey32(g.WebNoisePub)
	if err != nil {
		return nil, fmt.Errorf("login: webNoisePub: %w", err)
	}
	approverSignPub, err := decodeStrictKey32(g.ApproverSignPub)
	if err != nil {
		return nil, fmt.Errorf("login: approverSignPub: %w", err)
	}
	out := make([]byte, 0, len(tempWebGrantPrefix)+320)
	out = append(out, tempWebGrantPrefix...)
	out = appendLP(out, g.AccountID)
	out = appendLP(out, g.MeshID)
	out = appendLP(out, g.TargetNodeID)
	out = appendLP(out, g.GrantID)
	out = appendLP(out, g.SessionID)
	out = appendLP(out, g.Nonce)
	out = appendLP(out, g.Origin)
	out = append(out, webSignPub...)
	out = append(out, webNoisePub...)
	out = appendLP(out, TempWebScope)
	out = binary.BigEndian.AppendUint64(out, g.IssuedAtMs)
	out = binary.BigEndian.AppendUint64(out, g.ExpiresAtMs)
	out = binary.BigEndian.AppendUint64(out, g.IdleTimeoutMs)
	out = appendLP(out, g.ApproverPhoneID)
	out = append(out, approverSignPub...)
	return out, nil
}

// VerifyTempWebGrantV1Signature verifies g's Ed25519 signature against the authoritative pinned
// phone signPub (rejecting substituted approverSignPub values and malformed signatures).
func VerifyTempWebGrantV1Signature(g *TempWebGrantV1, pinnedSignPub []byte) error {
	if g == nil {
		return errors.New("login: temp web grant is nil")
	}
	if len(pinnedSignPub) != ed25519.PublicKeySize {
		return errors.New("login: pinned approver signPub must be 32 bytes")
	}
	claimedSignPub, err := decodeStrictKey32(g.ApproverSignPub)
	if err != nil {
		return fmt.Errorf("login: approverSignPub: %w", err)
	}
	if subtle.ConstantTimeCompare(claimedSignPub, pinnedSignPub) != 1 {
		return errors.New("login: approverSignPub does not match pinned phone key")
	}
	sig, err := decodeStrictSig64(g.Sig)
	if err != nil {
		return err
	}
	transcript, err := TempWebGrantV1Transcript(g)
	if err != nil {
		return err
	}
	if !ed25519.Verify(ed25519.PublicKey(pinnedSignPub), transcript, sig) {
		return errors.New("login: temp web grant signature invalid")
	}
	return nil
}

// ValidTempWebOrigin reports whether origin is in the strict canonical hosted-web origin allowlist
// ("https://app.trygoat.ai", "https://nightly.app.trygoat.ai", or explicit loopback http when
// allowLoopback is true). It also guarantees pure printable ASCII with no quotes/backslashes/spaces.
func ValidTempWebOrigin(origin string, allowLoopback bool) bool {
	if len(origin) == 0 || len(origin) > 128 {
		return false
	}
	for i := 0; i < len(origin); i++ {
		c := origin[i]
		if c <= 0x20 || c >= 0x7f || c == '"' || c == '\\' || c == '\'' {
			return false
		}
	}
	if origin == "https://app.trygoat.ai" || origin == "https://nightly.app.trygoat.ai" {
		return true
	}
	if !allowLoopback {
		return false
	}
	u, err := url.Parse(origin)
	if err != nil || u.Scheme != "http" || u.User != nil || u.Path != "" || u.RawPath != "" ||
		u.RawQuery != "" || u.Fragment != "" || u.ForceQuery {
		return false
	}
	host := u.Hostname()
	if host != "127.0.0.1" && host != "localhost" && host != "::1" {
		return false
	}
	if port := u.Port(); port != "" {
		if len(port) > 1 && port[0] == '0' {
			return false
		}
		p, err := strconv.Atoi(port)
		if err != nil || p < 1 || p > 65535 {
			return false
		}
		var canonical string
		if strings.Contains(host, ":") {
			canonical = fmt.Sprintf("http://[%s]:%d", host, p)
		} else {
			canonical = fmt.Sprintf("http://%s:%d", host, p)
		}
		return origin == canonical
	}
	if strings.Contains(host, ":") {
		return origin == "http://["+host+"]"
	}
	return origin == "http://"+host
}
