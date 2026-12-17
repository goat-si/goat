package mobile

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// MobileDeviceLoginStart is returned by StartMobileDeviceLogin (canonical Ed25519-signed
// POST /v1/device/start via pen/internal/login).
type MobileDeviceLoginStart struct {
	Provider        string `json:"provider"`
	DeviceCode      string `json:"deviceCode"`
	UserCode        string `json:"userCode"`
	VerificationURI string `json:"verificationUri"`
	ExpiresInSec    int    `json:"expiresInSec"`
	IntervalSec     int    `json:"intervalSec"`
}

// MobileDeviceTokenResult is returned by PollMobileDeviceToken (canonical Ed25519-signed
// POST /v1/device/token via pen/internal/login). All exported fields are gomobile-compatible
// primitives; MembersJSON holds the JSON array of offered mesh members with channel relays.
type MobileDeviceTokenResult struct {
	Pending       bool   `json:"pending"`
	SlowDown      bool   `json:"slowDown,omitempty"`
	AccountID     string `json:"accountId,omitempty"`
	Sub           string `json:"sub,omitempty"`
	Email         string `json:"email,omitempty"`
	Provider      string `json:"provider,omitempty"`
	AssertionJSON string `json:"assertionJson,omitempty"`
	Entitlement   string `json:"entitlement,omitempty"`
	MeshID        string `json:"meshId,omitempty"`
	MembersJSON   string `json:"membersJson,omitempty"`
}

// AccountRoomKeyFetchResult is returned by FetchAccountRoomKey purely in memory (never written
// to a filesystem cache sink) over a listed-client Noise_IK session to `/api/account/room-key`.
type AccountRoomKeyFetchResult struct {
	Status    int    `json:"status"`
	AccountID string `json:"accountId,omitempty"`
	MeshID    string `json:"meshId,omitempty"`
	RoomKey   string `json:"roomKey,omitempty"`
	RelayURL  string `json:"relayUrl,omitempty"`
}

// AccountPhoneAdmitResult describes a queued mobile OAuth phone admission request awaiting
// 1-click approval on an online Desktop member. The 6-digit Code is cryptographically bound to
// the Noise handshake hash (SAS) so the person can verify it matches Desktop before approving.
type AccountPhoneAdmitResult struct {
	RequestID   string `json:"requestId"`
	Code        string `json:"code"`
	MachineName string `json:"machineName"`
	NodeID      string `json:"nodeId"`
	NoisePub    string `json:"noisePub"`
	ExpiresAt   string `json:"expiresAt"`
}

func slugDeviceNameForLogin(raw string) string { return phoneoracle.LoginDeviceName(raw) }

// StartMobileDeviceLogin starts a canonical Ed25519-signed Pen device login flow against
// loginURL (defaulting to login.DefaultURL) bound to id's SignPub + NoisePub.
func StartMobileDeviceLogin(
	id *Identity,
	loginURL string,
	provider string,
	deviceName string,
	timeoutMs int,
) (*MobileDeviceLoginStart, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()

	client := login.New(strings.TrimSpace(loginURL))
	prov := strings.ToLower(strings.TrimSpace(provider))
	if prov == "" {
		prov = login.ProviderGoogle
	}
	s, err := client.StartWithProvider(ctx, id.id, slugDeviceNameForLogin(deviceName), prov)
	if err != nil {
		return nil, err
	}
	verifyURI := strings.TrimSpace(s.VerificationURIComplete)
	if verifyURI == "" {
		verifyURI = strings.TrimSpace(s.VerificationURI)
	}
	if verifyURI == "" {
		verifyURI = strings.TrimRight(client.URL, "/") + "/device?code=" + s.UserCode
	}
	expiresIn := s.ExpiresIn
	if expiresIn <= 0 {
		expiresIn = 600
	}
	interval := s.Interval
	if interval < 2 {
		interval = 5
	}
	return &MobileDeviceLoginStart{
		Provider:        prov,
		DeviceCode:      s.DeviceCode,
		UserCode:        s.UserCode,
		VerificationURI: verifyURI,
		ExpiresInSec:    expiresIn,
		IntervalSec:     interval,
	}, nil
}

// PollMobileDeviceToken polls POST /v1/device/token once with canonical Ed25519 PollMessage proof,
// verifies the returned login assertion against LoginKey and id's keys, and populates each offered
// mesh member with the channel's canonical allowed relays.
func PollMobileDeviceToken(
	id *Identity,
	loginURL string,
	deviceCode string,
	timeoutMs int,
) (*MobileDeviceTokenResult, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	code := strings.TrimSpace(deviceCode)
	if code == "" {
		return nil, errors.New("mobile: device code is required")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()

	client := login.New(strings.TrimSpace(loginURL))
	tok, slowDown, err := client.Poll(ctx, id.id, code)
	if err != nil {
		return nil, err
	}
	if tok == nil {
		return &MobileDeviceTokenResult{Pending: true, SlowDown: slowDown}, nil
	}
	return mobileSignInResult(id, client, tok)
}

// SignInWithApple exchanges a native Apple credential using a proof bound to the phone identity.
func SignInWithApple(id *Identity, loginURL, deviceName, identityToken, authorizationCode, nonce string, timeoutMs int) (*MobileDeviceTokenResult, error) {
	if id == nil || id.id == nil || strings.TrimSpace(nonce) == "" {
		return nil, errors.New("mobile: Apple sign-in requires the phone identity and nonce")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()

	client := login.New(strings.TrimSpace(loginURL))
	tok, err := client.SignInApple(ctx, id.id, slugDeviceNameForLogin(deviceName), identityToken, authorizationCode, nonce)
	if err != nil || tok.Account.Provider != login.ProviderApple {
		// Provider responses can contain credentials. Keep the raw error inside the login client.
		return nil, errors.New("mobile: Apple sign-in could not be verified")
	}
	return mobileSignInResult(id, client, tok)
}

func mobileSignInResult(id *Identity, client *login.Client, tok *login.Token) (*MobileDeviceTokenResult, error) {
	in, err := phoneoracle.VerifySignIn(id.id, client.URL, tok, fallbackRelays())
	if err != nil {
		return nil, err
	}
	membersBytes, err := json.Marshal(in.Members)
	if err != nil {
		return nil, err
	}
	return &MobileDeviceTokenResult{
		Pending:       false,
		AccountID:     in.AccountID,
		Sub:           in.Sub,
		Email:         in.Email,
		Provider:      in.Provider,
		AssertionJSON: in.AssertionJSON,
		Entitlement:   in.Entitlement,
		MeshID:        in.MeshID,
		MembersJSON:   string(membersBytes),
	}, nil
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
	trimmedAssertion, err := phoneoracle.AdmitAssertion(assertionJSON)
	if err != nil {
		return nil, err
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	label := phoneoracle.AdmitLabel(deviceName)

	rctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()

	sec, _, err := openSecure(rctx, id, node, session.KindAccount, nil, phoneoracle.AccountPhonePayload(label))
	if err != nil {
		return nil, err
	}
	defer sec.Close(wire.CodeNormal)

	reply, err := phoneoracle.ExchangeAccountPhoneAdmit(rctx, sec, trimmedAssertion, label, phoneoracle.AdmitPlatform(platform))
	if err != nil {
		return nil, err
	}
	return &AccountPhoneAdmitResult{
		RequestID:   reply.RequestID,
		Code:        reply.Code,
		MachineName: reply.MachineName,
		NodeID:      reply.NodeID,
		NoisePub:    reply.NoisePub,
		ExpiresAt:   reply.ExpiresAt,
	}, nil
}

// FetchAccountRoomKey fetches `GET /api/account/room-key` strictly in memory over an admitted
// listed-client Noise_IK session (`KindSession`, `stream=service`). The 32-byte E2EE room key
// never touches an unencrypted filesystem cache file and raw HTTP buffers are zeroed before return.
func FetchAccountRoomKey(
	id *Identity,
	node *Node,
	service string,
	timeoutMs int,
) (*AccountRoomKeyFetchResult, error) {
	if id == nil || id.id == nil {
		return nil, errors.New("mobile: identity is required")
	}
	if node == nil {
		return nil, errors.New("mobile: node is required")
	}
	svc := strings.TrimSpace(service)
	if svc == "" {
		svc = "goat2"
	}
	if timeoutMs <= 0 {
		timeoutMs = 10000
	}
	rctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()

	p := session.Payload{V: 1, Stream: "service", Name: svc, Refusal: 1}
	sec, _, err := openSecure(rctx, id, node, session.KindSession, nil, p)
	if err != nil {
		return nil, err
	}
	defer sec.Close(wire.CodeNormal)

	reqStr := fmt.Sprintf(
		"GET /api/account/room-key HTTP/1.1\r\nHost: %s\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
		node.nodeID,
	)
	if err := sec.Send([]byte(reqStr)); err != nil {
		return nil, fmt.Errorf("mobile: write room-key request: %w", err)
	}

	const maxRespBytes = 8192
	var rawBuf bytes.Buffer
	defer func() {
		zeroBytes(rawBuf.Bytes())
		rawBuf.Reset()
	}()
	for rawBuf.Len() < maxRespBytes {
		chunk, rerr := sec.Recv(rctx)
		if len(chunk) > 0 {
			if rawBuf.Len()+len(chunk) > maxRespBytes {
				zeroBytes(chunk)
				return nil, errors.New("mobile: room-key response too large")
			}
			rawBuf.Write(chunk)
			zeroBytes(chunk)
		}
		if rerr != nil {
			if rawBuf.Len() == 0 {
				return nil, fmt.Errorf("mobile: read room-key response: %w", rerr)
			}
			break
		}
	}
	reqForParse, _ := http.NewRequest(http.MethodGet, "http://"+node.nodeID+"/api/account/room-key", nil)
	resp, err := http.ReadResponse(bufio.NewReader(bytes.NewReader(rawBuf.Bytes())), reqForParse)
	if err != nil {
		return nil, fmt.Errorf("mobile: parse room-key response: %w", err)
	}
	defer resp.Body.Close()

	body, err := io.ReadAll(io.LimitReader(resp.Body, maxRespBytes))
	if err != nil {
		return nil, fmt.Errorf("mobile: read room-key body: %w", err)
	}
	defer zeroBytes(body)

	if resp.StatusCode != http.StatusOK {
		return &AccountRoomKeyFetchResult{Status: resp.StatusCode}, nil
	}
	var parsed struct {
		AccountID string `json:"accountId"`
		MeshID    string `json:"meshId"`
		RoomKey   string `json:"roomKey"`
		RelayURL  string `json:"relayUrl"`
	}
	if err := json.Unmarshal(body, &parsed); err != nil {
		return nil, fmt.Errorf("mobile: decode room-key json: %w", err)
	}
	return &AccountRoomKeyFetchResult{
		Status:    resp.StatusCode,
		AccountID: parsed.AccountID,
		MeshID:    parsed.MeshID,
		RoomKey:   parsed.RoomKey,
		RelayURL:  parsed.RelayURL,
	}, nil
}
