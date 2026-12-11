package login

import (
	"context"
	"crypto/ed25519"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

const (
	webQRPollPrefix        = "goat2-web-qr-poll/v1\x00"
	webSessionRevokePrefix = "goat2-web-session-revoke/v1\x00"
)

// Web QR rendezvous sentinel errors.
var (
	ErrWebQRChallengeBurned  = errors.New("web qr challenge burned")
	ErrWebQRChallengeExpired = errors.New("web qr challenge expired")
	ErrWebQROriginForbidden  = errors.New("web qr origin not allowed")
)

// WebQRStartRequest registers an ephemeral browser keypair for a 60s single-use QR login challenge.
type WebQRStartRequest struct {
	Nonce        string `json:"nonce"`
	Origin       string `json:"origin"`
	WebSignPub   string `json:"webSignPub"`
	WebNoisePub  string `json:"webNoisePub"`
	BrowserLabel string `json:"browserLabel,omitempty"`
}

// WebQRStartResponse is returned ONLY to the requesting browser; NumberMatch is never placed in QR
// and never returned by inspect.
type WebQRStartResponse struct {
	QRSessionID   string `json:"qrSessionId"`
	Nonce         string `json:"nonce"`
	NumberMatch   string `json:"numberMatch"`
	ExpiresAtMs   int64  `json:"expiresAtMs"`
	Origin        string `json:"origin"`
	WebPubKeyHash string `json:"webPubKeyHash"`
}

// WebQRInspectRequest is sent by the owner's mobile app after scanning goat2-approve:web/v1?...
type WebQRInspectRequest struct {
	QRSessionID   string `json:"qrSessionId"`
	Nonce         string `json:"nonce"`
	WebPubKeyHash string `json:"webPubKeyHash"`
}

// WebQRInspectResponse returns sanitized Quishing-defense metadata for Mobile (NEVER NumberMatch).
type WebQRInspectResponse struct {
	QRSessionID   string `json:"qrSessionId"`
	Origin        string `json:"origin"`
	BrowserLabel  string `json:"browserLabel,omitempty"`
	IPRegion      string `json:"ipRegion,omitempty"`
	WebSignPub    string `json:"webSignPub"`
	WebNoisePub   string `json:"webNoisePub"`
	WebPubKeyHash string `json:"webPubKeyHash"`
	ExpiresAtMs   int64  `json:"expiresAtMs"`
}

// WebQRApproveRequest submits the owner-entered 2-digit numberMatch and mobile-signed TempWebGrantV1.
type WebQRApproveRequest struct {
	QRSessionID string          `json:"qrSessionId"`
	Nonce       string          `json:"nonce"`
	NumberMatch string          `json:"numberMatch"`
	Grant       *TempWebGrantV1 `json:"grant"`
}

// WebQRApproveResponse acknowledges mobile approval on the rendezvous broker.
type WebQRApproveResponse struct {
	OK        bool   `json:"ok"`
	GrantID   string `json:"grantId,omitempty"`
	SessionID string `json:"sessionId,omitempty"`
}

// WebQRPollRequest polls for approval using a browser PoP signature bound to qrSessionId + nonce.
type WebQRPollRequest struct {
	QRSessionID string `json:"qrSessionId"`
	Nonce       string `json:"nonce"`
	WebSignPub  string `json:"webSignPub"`
	Proof       string `json:"proof"`
}

// WebQRPollResponse is the browser's poll answer.
type WebQRPollResponse struct {
	Status string          `json:"status"` // "pending", "approved", "denied", "expired", "burned"
	Grant  *TempWebGrantV1 `json:"grant,omitempty"`
}

// WebSessionRevokeRequest requests cloud-brokered revocation tracking for a temporary web session.
type WebSessionRevokeRequest struct {
	AccountID string `json:"accountId"`
	SessionID string `json:"sessionId,omitempty"`
	GrantID   string `json:"grantId,omitempty"`
	All       bool   `json:"all,omitempty"`
	By        string `json:"by"`
	TS        uint64 `json:"ts"`
	Proof     string `json:"proof"`
}

// WebSessionRevokeResponse acknowledges revocation on the cloud broker.
type WebSessionRevokeResponse struct {
	OK      bool `json:"ok"`
	Revoked int  `json:"revoked"`
}

// WebQRPollMessage is the canonical transcript signed by the browser's ephemeral Ed25519 key when
// polling /v1/web/qr/poll.
func WebQRPollMessage(qrSessionID, nonce string) []byte {
	out := make([]byte, 0, len(webQRPollPrefix)+8+len(qrSessionID)+len(nonce))
	out = append(out, webQRPollPrefix...)
	out = appendLP(out, qrSessionID)
	out = appendLP(out, nonce)
	return out
}

// WebSessionRevokeMessage is the canonical transcript signed for POST /v1/web/sessions/revoke.
func WebSessionRevokeMessage(accountID, sessionID, grantID string, all bool, ts uint64) []byte {
	out := make([]byte, 0, len(webSessionRevokePrefix)+16+len(accountID)+len(sessionID)+len(grantID)+9)
	out = append(out, webSessionRevokePrefix...)
	out = appendLP(out, accountID)
	out = appendLP(out, sessionID)
	out = appendLP(out, grantID)
	if all {
		out = append(out, 1)
	} else {
		out = append(out, 0)
	}
	return binary.BigEndian.AppendUint64(out, ts)
}

func mapWebQRError(code int, body []byte) error {
	switch code {
	case http.StatusTooManyRequests:
		return ErrRateLimited
	case http.StatusForbidden:
		if strings.Contains(string(body), "origin") {
			return ErrWebQROriginForbidden
		}
		return ErrDenied
	case http.StatusGone:
		return ErrWebQRChallengeExpired
	case http.StatusConflict:
		var raw struct {
			Error string `json:"error"`
		}
		_ = json.Unmarshal(body, &raw)
		switch raw.Error {
		case "challenge_burned", "number_match_mismatch":
			return ErrWebQRChallengeBurned
		case "challenge_expired":
			return ErrWebQRChallengeExpired
		}
		return parseConflictError(body, ErrWebQRChallengeBurned)
	}
	return &HTTPError{Status: code, Body: string(body)}
}

// WebQRStart calls POST /v1/web/qr/start.
func (c *Client) WebQRStart(ctx context.Context, req WebQRStartRequest) (WebQRStartResponse, error) {
	code, body, err := c.post(ctx, "/v1/web/qr/start", req)
	if err != nil {
		return WebQRStartResponse{}, err
	}
	if code != http.StatusOK {
		return WebQRStartResponse{}, mapWebQRError(code, body)
	}
	var out WebQRStartResponse
	if err := json.Unmarshal(body, &out); err != nil || out.QRSessionID == "" || out.NumberMatch == "" {
		return WebQRStartResponse{}, fmt.Errorf("login: malformed web/qr/start answer: %v", err)
	}
	return out, nil
}

// WebQRInspect calls POST /v1/web/qr/inspect.
func (c *Client) WebQRInspect(ctx context.Context, req WebQRInspectRequest) (WebQRInspectResponse, error) {
	code, body, err := c.post(ctx, "/v1/web/qr/inspect", req)
	if err != nil {
		return WebQRInspectResponse{}, err
	}
	if code != http.StatusOK {
		return WebQRInspectResponse{}, mapWebQRError(code, body)
	}
	var out WebQRInspectResponse
	if err := json.Unmarshal(body, &out); err != nil || out.QRSessionID == "" {
		return WebQRInspectResponse{}, fmt.Errorf("login: malformed web/qr/inspect answer: %v", err)
	}
	return out, nil
}

// WebQRApprove calls POST /v1/web/qr/approve.
func (c *Client) WebQRApprove(ctx context.Context, req WebQRApproveRequest) (WebQRApproveResponse, error) {
	code, body, err := c.post(ctx, "/v1/web/qr/approve", req)
	if err != nil {
		return WebQRApproveResponse{}, err
	}
	if code != http.StatusOK {
		return WebQRApproveResponse{}, mapWebQRError(code, body)
	}
	var out WebQRApproveResponse
	if err := json.Unmarshal(body, &out); err != nil || !out.OK {
		return WebQRApproveResponse{}, fmt.Errorf("login: malformed web/qr/approve answer: %v", err)
	}
	return out, nil
}

// WebQRPoll calls POST /v1/web/qr/poll, signing the poll proof with webSignPriv.
func (c *Client) WebQRPoll(ctx context.Context, qrSessionID, nonce string, webSignPriv ed25519.PrivateKey) (WebQRPollResponse, error) {
	if len(webSignPriv) != ed25519.PrivateKeySize {
		return WebQRPollResponse{}, errors.New("login: webSignPriv is required")
	}
	pub := webSignPriv.Public().(ed25519.PublicKey)
	proof := ed25519.Sign(webSignPriv, WebQRPollMessage(qrSessionID, nonce))
	req := WebQRPollRequest{
		QRSessionID: qrSessionID,
		Nonce:       nonce,
		WebSignPub:  ident.B64.EncodeToString(pub),
		Proof:       ident.B64.EncodeToString(proof),
	}
	code, body, err := c.post(ctx, "/v1/web/qr/poll", req)
	if err != nil {
		return WebQRPollResponse{}, err
	}
	if code != http.StatusOK && code != http.StatusPreconditionRequired {
		return WebQRPollResponse{}, mapWebQRError(code, body)
	}
	var out WebQRPollResponse
	if err := json.Unmarshal(body, &out); err != nil || out.Status == "" {
		return WebQRPollResponse{}, fmt.Errorf("login: malformed web/qr/poll answer: %v", err)
	}
	return out, nil
}

// RevokeWebSessions calls POST /v1/web/sessions/revoke signed by id.
func (c *Client) RevokeWebSessions(ctx context.Context, id *ident.Identity, accountID, sessionID, grantID string, all bool, now time.Time) (WebSessionRevokeResponse, error) {
	if id == nil {
		return WebSessionRevokeResponse{}, errors.New("login: identity is required")
	}
	if strings.TrimSpace(accountID) == "" {
		return WebSessionRevokeResponse{}, errors.New("login: accountId is required")
	}
	ts := uint64(now.UnixMilli())
	proof := ed25519.Sign(id.SignPriv, WebSessionRevokeMessage(accountID, sessionID, grantID, all, ts))
	req := WebSessionRevokeRequest{
		AccountID: accountID,
		SessionID: sessionID,
		GrantID:   grantID,
		All:       all,
		By:        ident.B64.EncodeToString(id.SignPub),
		TS:        ts,
		Proof:     ident.B64.EncodeToString(proof),
	}
	code, body, err := c.post(ctx, "/v1/web/sessions/revoke", req)
	if err != nil {
		return WebSessionRevokeResponse{}, err
	}
	if code != http.StatusOK {
		return WebSessionRevokeResponse{}, mapWebQRError(code, body)
	}
	var out WebSessionRevokeResponse
	if err := json.Unmarshal(body, &out); err != nil {
		return WebSessionRevokeResponse{}, fmt.Errorf("login: malformed web/sessions/revoke answer: %v", err)
	}
	return out, nil
}
