package phoneoracle

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// AccountPhoneStream is the stream of an account phone admission session (session.KindAccount).
const AccountPhoneStream = "account-phone"

// maxAdmitReply caps the node's one reply record.
const maxAdmitReply = 4096

// AdmitReply is a node's "queued" answer to an account phone admission: the request awaiting approval on the
// node, with the 6-digit code bound to the handshake (verified by ExchangeAccountPhoneAdmit).
type AdmitReply struct {
	RequestID   string
	Code        string
	MachineName string
	NodeID      string
	NoisePub    string
	ExpiresAt   string
}

// AdmitAssertion checks a signed Pen login assertion a phone presents and returns it trimmed.
func AdmitAssertion(assertionJSON string) (string, error) {
	trimmed := strings.TrimSpace(assertionJSON)
	if trimmed == "" || !json.Valid([]byte(trimmed)) {
		return "", errors.New("mobile: valid login assertion JSON is required")
	}
	return trimmed, nil
}

// AdmitLabel is the device name a phone shows the node: trimmed, at most 64 bytes, "Phone" when empty.
func AdmitLabel(deviceName string) string {
	label := strings.TrimSpace(deviceName)
	if len(label) > 64 {
		label = label[:64]
	}
	if label == "" {
		label = "Phone"
	}
	return label
}

// AdmitPlatform is "ios", "android" or "mobile" for anything else.
func AdmitPlatform(platform string) string {
	plat := strings.ToLower(strings.TrimSpace(platform))
	if plat != "ios" && plat != "android" {
		plat = "mobile"
	}
	return plat
}

// AccountPhonePayload is the payload of an account phone admission session for a phone labelled label.
func AccountPhonePayload(label string) session.Payload {
	return session.Payload{V: 1, Stream: AccountPhoneStream, Name: label}
}

// ExchangeAccountPhoneAdmit runs the phone's side of an account phone admission on an open account-phone session:
// ONE encrypted record {"t":"phone-admit","assertion","deviceName","platform"}, then ONE reply of at most 4096 bytes
// that must be {"t":"queued","id",...} with a code equal, in constant time, to the session's pairing code
// (session.PairCode of session.PairSAS of the handshake hash). assertion must already be valid JSON (AdmitAssertion).
//
// It never admits the phone: once the node's person approves, the node lists the phone's Noise key and the phone
// dials as an ordinary listed client.
func ExchangeAccountPhoneAdmit(ctx context.Context, sec *session.Secure, assertion, label, platform string) (*AdmitReply, error) {
	localSAS := session.PairCode(session.PairSAS(sec.HandshakeHash))
	reqBytes, err := json.Marshal(struct {
		T          string          `json:"t"`
		Assertion  json.RawMessage `json:"assertion"`
		DeviceName string          `json:"deviceName"`
		Platform   string          `json:"platform"`
	}{
		T:          "phone-admit",
		Assertion:  json.RawMessage(assertion),
		DeviceName: label,
		Platform:   platform,
	})
	if err != nil {
		return nil, fmt.Errorf("mobile: encode phone-admit request: %w", err)
	}
	defer zero(reqBytes)

	if err := sec.Send(reqBytes); err != nil {
		return nil, fmt.Errorf("mobile: write phone-admit request: %w", err)
	}
	respBytes, err := sec.Recv(ctx)
	if err != nil {
		return nil, fmt.Errorf("mobile: read phone-admit reply: %w", err)
	}
	if len(respBytes) > maxAdmitReply {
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
	// Channel binding: the node's 6-digit code MUST match this phone's Noise handshake SAS.
	if subtle.ConstantTimeCompare([]byte(reply.Code), []byte(localSAS)) != 1 {
		return nil, errors.New("mobile: phone-admit SAS mismatch")
	}
	return &AdmitReply{
		RequestID:   reply.ID,
		Code:        reply.Code,
		MachineName: reply.MachineName,
		NodeID:      reply.NodeID,
		NoisePub:    reply.NoisePub,
		ExpiresAt:   reply.ExpiresAt,
	}, nil
}

// RequestAccountPhoneAdmit checks its inputs as the phone does, opens a kind 0x04 account-phone session to node over
// its paths and runs ExchangeAccountPhoneAdmit on it.
func RequestAccountPhoneAdmit(ctx context.Context, id *ident.Identity, node Node, assertionJSON, deviceName, platform string) (*AdmitReply, error) {
	assertion, err := AdmitAssertion(assertionJSON)
	if err != nil {
		return nil, err
	}
	label := AdmitLabel(deviceName)
	sec, _, err := OpenSecure(ctx, id, node, session.KindAccount, nil, AccountPhonePayload(label))
	if err != nil {
		return nil, err
	}
	defer sec.Close(wire.CodeNormal)
	return ExchangeAccountPhoneAdmit(ctx, sec, assertion, label, AdmitPlatform(platform))
}
