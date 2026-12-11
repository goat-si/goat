package login

import (
	"context"
	"crypto/ed25519"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// VouchResult is the registry's answer to a mesh member registration.
type VouchResult struct {
	OK                bool   `json:"ok"`
	NodeID            string `json:"nodeId"`
	MeshID            string `json:"meshId"`
	DeviceKind        string `json:"deviceKind"`
	Vouched           bool   `json:"vouched"`
	AlreadyRegistered bool   `json:"alreadyRegistered"`
	ActiveHosts       int    `json:"activeHosts"`
	MaxHosts          int    `json:"maxHosts"`
}

// DeviceLimitError reports the registry's host-slot limit.
type DeviceLimitError struct {
	Limit       int    `json:"limit"`
	ActiveHosts int    `json:"activeHosts"`
	DeviceKind  string `json:"deviceKind"`
}

func (e *DeviceLimitError) Error() string {
	return fmt.Sprintf("login: device limit reached (%d/%d)", e.ActiveHosts, e.Limit)
}

// VouchError preserves the server's denial code for retry policy.
type VouchError struct {
	Code          string `json:"error"`
	RetryAfterSec int    `json:"retryAfterSec,omitempty"`
	Status        int    `json:"-"`
}

func (e *VouchError) Error() string {
	return fmt.Sprintf("login: vouch denied (%d: %s)", e.Status, e.Code)
}

// Vouch registers a mesh member with a voucher's signed proof.
func (c *Client) Vouch(ctx context.Context, id *ident.Identity, accountID, meshID string, memberSignPub, memberNoisePub []byte, name string, now time.Time) (*VouchResult, error) {
	if id == nil || len(id.SignPriv) != ed25519.PrivateKeySize || len(id.SignPub) != ed25519.PublicKeySize || len(memberSignPub) != 32 || len(memberNoisePub) != 32 || strings.TrimSpace(accountID) == "" || strings.TrimSpace(meshID) == "" {
		return nil, errors.New("login: invalid vouch identity, account, mesh or member keys")
	}
	ts := uint64(now.UnixMilli())
	proof := ed25519.Sign(id.SignPriv, VouchMessage(accountID, meshID, memberSignPub, memberNoisePub, ts))
	status, body, err := c.post(ctx, "/v1/mesh/vouch", map[string]any{
		"accountId": accountID, "meshId": meshID, "memberSignPub": ident.B64.EncodeToString(memberSignPub),
		"memberNoisePub": ident.B64.EncodeToString(memberNoisePub), "name": name,
		"by": ident.B64.EncodeToString(id.SignPub), "ts": ts, "proof": ident.B64.EncodeToString(proof),
	})
	if err != nil {
		return nil, err
	}
	if status == http.StatusOK {
		var result VouchResult
		if err := json.Unmarshal(body, &result); err != nil {
			return nil, fmt.Errorf("login: malformed vouch answer: %w", err)
		}
		if !result.OK || result.NodeID == "" {
			return nil, errors.New("login: invalid vouch answer")
		}
		return &result, nil
	}
	var denied VouchError
	if err := json.Unmarshal(body, &denied); err == nil && denied.Code != "" {
		if status == http.StatusConflict && denied.Code == "DEVICE_LIMIT_REACHED" {
			var limit DeviceLimitError
			if err := json.Unmarshal(body, &limit); err != nil {
				return nil, fmt.Errorf("login: malformed limit answer: %w", err)
			}
			return nil, &limit
		}
		denied.Status = status
		return nil, &denied
	}
	return nil, &HTTPError{Status: status, Body: string(body)}
}
