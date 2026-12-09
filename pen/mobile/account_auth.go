package mobile

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/session"
)

// AccountPhoneAdmitResult describes a queued mobile OAuth phone admission request awaiting
// 1-click approval on an online Desktop member. The 6-digit Code is cryptographically bound to
// the Noise handshake hash (SAS) so the person can verify it matches Desktop before approving.
type AccountPhoneAdmitResult struct {
	RequestID   string
	Code        string
	MachineName string
	NodeID      string
	NoisePub    string
	ExpiresAt   string
}

// RequestAccountPhoneAdmit opens a kind 0x04 `account-phone` session to node, presents a signed
// Pen login assertion JSON bound to id's Noise key, verifies the 6-digit handshake SAS matches
// the desktop's queued reply, and returns the approval card details.
//
// Security invariant (T6): this call NEVER admits the phone as a mesh member or `accountVerified`
// bypass client. Once approved on Desktop, Desktop writes the phone's Noise key to `phones.json`
// and `service.clients`, and the phone connects via ordinary listed-client `Dial`.
func RequestAccountPhoneAdmit(
	id *Identity,
	node *Node,
	assertionJSON string,
	deviceName string,
	platform string,
	timeoutMs int,
) (*AccountPhoneAdmitResult, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	if node == nil {
		return nil, errors.New("mobile: node is required")
	}
	trimmedAssertion := strings.TrimSpace(assertionJSON)
	if trimmedAssertion == "" || !json.Valid([]byte(trimmedAssertion)) {
		return nil, errors.New("mobile: valid login assertion JSON is required")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	label := strings.TrimSpace(deviceName)
	if len(label) > 64 {
		label = label[:64]
	}
	if label == "" {
		label = "Phone"
	}
	plat := strings.ToLower(strings.TrimSpace(platform))
	if plat != "ios" && plat != "android" {
		plat = "mobile"
	}

	p := session.Payload{V: 1, Stream: "account-phone", Name: label}
	st, err := open(id, node, session.KindAccount, nil, p, timeoutMs)
	if err != nil {
		return nil, err
	}
	defer st.Close()

	localSAS := session.PairCode(session.PairSAS(st.sec.HandshakeHash))
	rctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()

	reqBytes, err := json.Marshal(struct {
		T          string          `json:"t"`
		Assertion  json.RawMessage `json:"assertion"`
		DeviceName string          `json:"deviceName"`
		Platform   string          `json:"platform"`
	}{
		T:          "phone-admit",
		Assertion:  json.RawMessage(trimmedAssertion),
		DeviceName: label,
		Platform:   plat,
	})
	if err != nil {
		return nil, fmt.Errorf("mobile: encode phone-admit request: %w", err)
	}
	defer zeroBytes(reqBytes)

	if err := st.sec.Send(reqBytes); err != nil {
		return nil, fmt.Errorf("mobile: write phone-admit request: %w", err)
	}

	respBytes, err := st.sec.Recv(rctx)
	if err != nil {
		return nil, fmt.Errorf("mobile: read phone-admit reply: %w", err)
	}
	if len(respBytes) > 4096 {
		return nil, errors.New("mobile: phone-admit reply too large")
	}
	var reply struct {
		T           string `json:"t"`
		ID          string `json:"id"`
		Code        string `json:"code"`
		MachineName string `json:"machineName"`
		NodeID      string `json:"nodeId"`
		NoisePub    string `json:"noisePub"`
		ExpiresAt   string `json:"expiresAt"`
	}
	if err := json.Unmarshal(respBytes, &reply); err != nil {
		return nil, fmt.Errorf("mobile: invalid phone-admit reply: %w", err)
	}
	if reply.T != "queued" || reply.ID == "" {
		return nil, errors.New("mobile: unexpected phone-admit reply")
	}
	// Verify channel binding: the desktop's 6-digit code MUST match our Noise handshake SAS.
	if subtle.ConstantTimeCompare([]byte(reply.Code), []byte(localSAS)) != 1 {
		return nil, errors.New("mobile: phone-admit SAS mismatch")
	}
	return &AccountPhoneAdmitResult{
		RequestID:   reply.ID,
		Code:        reply.Code,
		MachineName: reply.MachineName,
		NodeID:      reply.NodeID,
		NoisePub:    reply.NoisePub,
		ExpiresAt:   reply.ExpiresAt,
	}, nil
}
