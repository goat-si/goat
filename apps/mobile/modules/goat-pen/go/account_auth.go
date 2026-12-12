package penbridge

import (
	"encoding/base64"
	"encoding/json"
	"errors"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// StartMobileDeviceLogin runs canonical Ed25519-signed POST /v1/device/start via pen/mobile
// and returns the JSON-encoded MobileDeviceLoginStart.
func StartMobileDeviceLogin(
	id *mobile.Identity,
	loginURL string,
	provider string,
	deviceName string,
	timeoutMs int,
) (string, error) {
	if id == nil {
		return "", errors.New("penbridge: identity is required")
	}
	res, err := mobile.StartMobileDeviceLogin(id, loginURL, provider, deviceName, timeoutMs)
	if err != nil {
		return "", err
	}
	raw, err := json.Marshal(res)
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// PollMobileDeviceToken polls POST /v1/device/token once with canonical Ed25519 PollMessage proof
// and returns the JSON-encoded MobileDeviceTokenResult with decoded `members` array for JS callers.
func PollMobileDeviceToken(
	id *mobile.Identity,
	loginURL string,
	deviceCode string,
	timeoutMs int,
) (string, error) {
	if id == nil {
		return "", errors.New("penbridge: identity is required")
	}
	res, err := mobile.PollMobileDeviceToken(id, loginURL, deviceCode, timeoutMs)
	if err != nil {
		return "", err
	}
	return encodeMobileDeviceTokenResult(res)
}

// SignInWithApple exchanges a native Apple credential and returns the verified mobile sign-in result.
func SignInWithApple(noiseKey, loginURL, deviceName, identityToken, authorizationCode, nonce string, timeoutMs int) (string, error) {
	key, err := base64.RawURLEncoding.DecodeString(noiseKey)
	if err != nil {
		return "", errors.New("penbridge: invalid phone identity")
	}
	defer clear(key)
	makePhoneIdentity := MakeIdentity
	if len(key) == 64 {
		makePhoneIdentity = MakeIdentityFromSecret
	}
	id, err := makePhoneIdentity(key)
	if err != nil {
		return "", errors.New("penbridge: invalid phone identity")
	}
	res, err := mobile.SignInWithApple(id, loginURL, deviceName, identityToken, authorizationCode, nonce, timeoutMs)
	if err != nil {
		return "", err
	}
	return encodeMobileDeviceTokenResult(res)
}

func encodeMobileDeviceTokenResult(res *mobile.MobileDeviceTokenResult) (string, error) {
	var membersRaw json.RawMessage
	if res.MembersJSON != "" && json.Valid([]byte(res.MembersJSON)) {
		membersRaw = json.RawMessage(res.MembersJSON)
	}
	raw, err := json.Marshal(struct {
		Pending       bool            `json:"pending"`
		SlowDown      bool            `json:"slowDown,omitempty"`
		AccountID     string          `json:"accountId,omitempty"`
		Sub           string          `json:"sub,omitempty"`
		Email         string          `json:"email,omitempty"`
		Provider      string          `json:"provider,omitempty"`
		AssertionJSON string          `json:"assertionJson,omitempty"`
		Entitlement   string          `json:"entitlement,omitempty"`
		MeshID        string          `json:"meshId,omitempty"`
		Members       json.RawMessage `json:"members,omitempty"`
	}{
		Pending:       res.Pending,
		SlowDown:      res.SlowDown,
		AccountID:     res.AccountID,
		Sub:           res.Sub,
		Email:         res.Email,
		Provider:      res.Provider,
		AssertionJSON: res.AssertionJSON,
		Entitlement:   res.Entitlement,
		MeshID:        res.MeshID,
		Members:       membersRaw,
	})
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// RequestAccountPhoneAdmit sends a mobile OAuth phone admission request over kind 0x04
// `account-phone` and returns the verified 6-digit SAS approval card as JSON.
func RequestAccountPhoneAdmit(
	id *mobile.Identity,
	node *mobile.Node,
	assertionJSON string,
	deviceName string,
	platform string,
	timeoutMs int,
) (string, error) {
	if id == nil || node == nil {
		return "", errors.New("penbridge: identity and node are required")
	}
	res, err := mobile.RequestAccountPhoneAdmit(id, node, assertionJSON, deviceName, platform, timeoutMs)
	if err != nil {
		return "", classifyOpen(err)
	}
	raw, err := json.Marshal(res)
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// FetchAccountRoomKey fetches GET /api/account/room-key strictly in memory over an admitted
// listed-client Noise_IK session, so the 32-byte E2EE room key never touches a filesystem cache.
func FetchAccountRoomKey(
	id *mobile.Identity,
	node *mobile.Node,
	service string,
	timeoutMs int,
) (string, error) {
	if id == nil || node == nil {
		return "", errors.New("penbridge: identity and node are required")
	}
	res, err := mobile.FetchAccountRoomKey(id, node, service, timeoutMs)
	if err != nil {
		return "", classifyOpen(err)
	}
	raw, err := json.Marshal(res)
	if err != nil {
		return "", err
	}
	return string(raw), nil
}
