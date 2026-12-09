package penbridge

import (
	"encoding/json"
	"errors"

	"github.com/goat-si/goat/apps/pen/mobile"
)

type accountPhoneAdmitJSON struct {
	RequestID   string `json:"requestId"`
	Code        string `json:"code"`
	MachineName string `json:"machineName"`
	NodeID      string `json:"nodeId"`
	NoisePub    string `json:"noisePub"`
	ExpiresAt   string `json:"expiresAt"`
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
	raw, err := json.Marshal(accountPhoneAdmitJSON{
		RequestID:   res.RequestID,
		Code:        res.Code,
		MachineName: res.MachineName,
		NodeID:      res.NodeID,
		NoisePub:    res.NoisePub,
		ExpiresAt:   res.ExpiresAt,
	})
	if err != nil {
		return "", err
	}
	return string(raw), nil
}
