package penbridge

import (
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
// and returns the JSON-encoded MobileDeviceTokenResult.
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
	raw, err := json.Marshal(res)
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
