package logintest

import (
	"crypto/ed25519"
	"crypto/rand"
	"crypto/subtle"
	"fmt"
	"math/big"
	"net/http"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
)

const (
	webQRChallengeTTL    = 60 * time.Second
	webQRRateLimitMax    = 5
	webQRRateLimitWindow = 5 * time.Minute
	maxWebQRLabelLen     = 96
)

type webQRChallenge struct {
	sessionID     string
	nonce         string
	origin        string
	webSignPub    []byte
	webSignPubB64 string
	webNoisePub   string
	webPubKeyHash string
	browserLabel  string
	ipRegion      string
	numberMatch   string
	expiresAtMs   int64
	state         string // "pending", "approved", "burned", "redeemed"
	grant         *login.TempWebGrantV1
}

func randWebQRID128() (string, error) {
	var raw [16]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", err
	}
	return ident.B64.EncodeToString(raw[:]), nil
}

func randNumberMatch2() (string, error) {
	n, err := rand.Int(rand.Reader, big.NewInt(100))
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%02d", n.Int64()), nil
}

func (s *Server) webQRStart(w http.ResponseWriter, r *http.Request, body interface{ Read([]byte) (int, error) }) {
	var in login.WebQRStartRequest
	if !decode(body, &in) || len(in.Nonce) < 16 || len(in.Nonce) > 64 {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	if !login.ValidTempWebOrigin(in.Origin, s.AllowLoopbackWebQROrigin) {
		reply(w, http.StatusForbidden, map[string]string{"error": "origin_not_allowed"})
		return
	}
	sp, err1 := ident.DecodeKey(in.WebSignPub)
	np, err2 := ident.DecodeKey(in.WebNoisePub)
	if err1 != nil || err2 != nil {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_keys"})
		return
	}
	pubHash, err := login.DevicePubKeyHash(sp, np)
	if err != nil {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_keys"})
		return
	}
	label := strings.TrimSpace(in.BrowserLabel)
	if len(label) > maxWebQRLabelLen {
		label = label[:maxWebQRLabelLen]
	}
	now := s.now()
	nowMs := now.UnixMilli()

	s.mu.Lock()
	defer s.mu.Unlock()
	cutoff := nowMs - webQRRateLimitWindow.Milliseconds()
	kept := s.webQRIssued[:0]
	for _, ts := range s.webQRIssued {
		if ts > cutoff {
			kept = append(kept, ts)
		}
	}
	s.webQRIssued = kept
	if len(s.webQRIssued) >= webQRRateLimitMax {
		reply(w, http.StatusTooManyRequests, map[string]string{"error": "rate_limited"})
		return
	}
	qrSessionID, err := randWebQRID128()
	if err != nil {
		reply(w, http.StatusInternalServerError, map[string]string{"error": "rng_failed"})
		return
	}
	num, err := randNumberMatch2()
	if err != nil {
		reply(w, http.StatusInternalServerError, map[string]string{"error": "rng_failed"})
		return
	}
	expMs := now.Add(webQRChallengeTTL).UnixMilli()
	s.webQRIssued = append(s.webQRIssued, nowMs)
	s.webQR[qrSessionID] = &webQRChallenge{
		sessionID:     qrSessionID,
		nonce:         in.Nonce,
		origin:        in.Origin,
		webSignPub:    sp,
		webSignPubB64: in.WebSignPub,
		webNoisePub:   in.WebNoisePub,
		webPubKeyHash: pubHash,
		browserLabel:  label,
		ipRegion:      r.RemoteAddr,
		numberMatch:   num,
		expiresAtMs:   expMs,
		state:         "pending",
	}
	reply(w, http.StatusOK, login.WebQRStartResponse{
		QRSessionID:   qrSessionID,
		Nonce:         in.Nonce,
		NumberMatch:   num,
		ExpiresAtMs:   expMs,
		Origin:        in.Origin,
		WebPubKeyHash: pubHash,
	})
}

func (s *Server) webQRInspect(w http.ResponseWriter, body interface{ Read([]byte) (int, error) }) {
	var in login.WebQRInspectRequest
	if !decode(body, &in) || in.QRSessionID == "" || in.Nonce == "" || in.WebPubKeyHash == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	nowMs := s.now().UnixMilli()
	s.mu.Lock()
	defer s.mu.Unlock()
	ch := s.webQR[in.QRSessionID]
	if ch == nil {
		reply(w, http.StatusNotFound, map[string]string{"error": "not_found"})
		return
	}
	if len(in.Nonce) != len(ch.nonce) || subtle.ConstantTimeCompare([]byte(in.Nonce), []byte(ch.nonce)) != 1 ||
		len(in.WebPubKeyHash) != len(ch.webPubKeyHash) || subtle.ConstantTimeCompare([]byte(in.WebPubKeyHash), []byte(ch.webPubKeyHash)) != 1 {
		reply(w, http.StatusForbidden, map[string]string{"error": "challenge_mismatch"})
		return
	}
	if ch.state != "pending" {
		reply(w, http.StatusConflict, map[string]string{"error": "challenge_burned"})
		return
	}
	if nowMs >= ch.expiresAtMs {
		reply(w, http.StatusConflict, map[string]string{"error": "challenge_expired"})
		return
	}
	// NEVER return NumberMatch here (C4 T3 invariant).
	reply(w, http.StatusOK, login.WebQRInspectResponse{
		QRSessionID:   ch.sessionID,
		Origin:        ch.origin,
		BrowserLabel:  ch.browserLabel,
		IPRegion:      ch.ipRegion,
		WebSignPub:    ch.webSignPubB64,
		WebNoisePub:   ch.webNoisePub,
		WebPubKeyHash: ch.webPubKeyHash,
		ExpiresAtMs:   ch.expiresAtMs,
	})
}

func (s *Server) webQRApprove(w http.ResponseWriter, body interface{ Read([]byte) (int, error) }) {
	var in login.WebQRApproveRequest
	if !decode(body, &in) || in.QRSessionID == "" || in.Nonce == "" || in.Grant == nil {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	nowMs := s.now().UnixMilli()
	s.mu.Lock()
	defer s.mu.Unlock()
	ch := s.webQR[in.QRSessionID]
	if ch == nil {
		reply(w, http.StatusNotFound, map[string]string{"error": "not_found"})
		return
	}
	if len(in.Nonce) != len(ch.nonce) || subtle.ConstantTimeCompare([]byte(in.Nonce), []byte(ch.nonce)) != 1 {
		reply(w, http.StatusForbidden, map[string]string{"error": "challenge_mismatch"})
		return
	}
	if ch.state != "pending" {
		reply(w, http.StatusConflict, map[string]string{"error": "challenge_burned"})
		return
	}
	if nowMs >= ch.expiresAtMs {
		reply(w, http.StatusConflict, map[string]string{"error": "challenge_expired"})
		return
	}
	// 1 wrong 2-digit number immediately burns the challenge (C4 T3).
	if len(in.NumberMatch) != len(ch.numberMatch) ||
		subtle.ConstantTimeCompare([]byte(in.NumberMatch), []byte(ch.numberMatch)) != 1 {
		ch.state = "burned"
		reply(w, http.StatusConflict, map[string]string{"error": "challenge_burned"})
		return
	}
	g := in.Grant
	if g.Nonce != ch.nonce || g.Origin != ch.origin || g.WebSignPub != ch.webSignPubB64 || g.WebNoisePub != ch.webNoisePub {
		reply(w, http.StatusBadRequest, map[string]string{"error": "grant_binding_mismatch"})
		return
	}
	approverPub, err := ident.DecodeKey(g.ApproverSignPub)
	if err != nil || login.VerifyTempWebGrantV1Signature(g, approverPub) != nil {
		reply(w, http.StatusForbidden, map[string]string{"error": "invalid_signature"})
		return
	}
	cp := *g
	ch.grant = &cp
	ch.state = "approved"
	reply(w, http.StatusOK, login.WebQRApproveResponse{
		OK:        true,
		GrantID:   cp.GrantID,
		SessionID: cp.SessionID,
	})
}

func (s *Server) webQRPoll(w http.ResponseWriter, body interface{ Read([]byte) (int, error) }) {
	var in login.WebQRPollRequest
	if !decode(body, &in) || in.QRSessionID == "" || in.Nonce == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	nowMs := s.now().UnixMilli()
	s.mu.Lock()
	defer s.mu.Unlock()
	ch := s.webQR[in.QRSessionID]
	if ch == nil {
		reply(w, http.StatusNotFound, map[string]string{"error": "not_found"})
		return
	}
	if len(in.Nonce) != len(ch.nonce) || subtle.ConstantTimeCompare([]byte(in.Nonce), []byte(ch.nonce)) != 1 ||
		in.WebSignPub != ch.webSignPubB64 {
		reply(w, http.StatusForbidden, map[string]string{"error": "bad_proof"})
		return
	}
	proof, err := ident.B64.DecodeString(in.Proof)
	if err != nil || !ed25519.Verify(ch.webSignPub, login.WebQRPollMessage(in.QRSessionID, in.Nonce), proof) {
		reply(w, http.StatusForbidden, map[string]string{"error": "bad_proof"})
		return
	}
	switch ch.state {
	case "pending":
		if nowMs >= ch.expiresAtMs {
			reply(w, http.StatusGone, map[string]string{"status": "expired"})
			return
		}
		reply(w, http.StatusPreconditionRequired, login.WebQRPollResponse{Status: "pending"})
	case "burned":
		reply(w, http.StatusConflict, map[string]string{"error": "challenge_burned"})
	case "redeemed":
		reply(w, http.StatusGone, map[string]string{"status": "expired"})
	case "approved":
		ch.state = "redeemed"
		reply(w, http.StatusOK, login.WebQRPollResponse{Status: "approved", Grant: ch.grant})
	default:
		reply(w, http.StatusGone, map[string]string{"status": "expired"})
	}
}

func (s *Server) webSessionsRevoke(w http.ResponseWriter, body interface{ Read([]byte) (int, error) }) {
	var in login.WebSessionRevokeRequest
	if !decode(body, &in) || in.AccountID == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	by, err1 := ident.DecodeKey(in.By)
	proof, err2 := ident.B64.DecodeString(in.Proof)
	now := s.now()
	skew := now.Sub(time.UnixMilli(int64(in.TS)))
	if err1 != nil || err2 != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow ||
		!ed25519.Verify(by, login.WebSessionRevokeMessage(in.AccountID, in.SessionID, in.GrantID, in.All, in.TS), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_proof_or_stale_ts"})
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	e := s.registry[in.AccountID]
	if e == nil {
		reply(w, http.StatusForbidden, map[string]string{"error": "forbidden"})
		return
	}
	if _, ok := e.nodes[ident.NodeID(by)]; !ok {
		reply(w, http.StatusForbidden, map[string]string{"error": "forbidden"})
		return
	}
	count := 0
	if in.SessionID != "" {
		s.webRevoked["session:"+in.SessionID] = true
		count++
	}
	if in.GrantID != "" {
		s.webRevoked["grant:"+in.GrantID] = true
		count++
	}
	if in.All {
		s.webRevoked["all:"+in.AccountID] = true
		count++
	}
	reply(w, http.StatusOK, login.WebSessionRevokeResponse{OK: true, Revoked: count})
}

// IsWebSessionRevoked reports whether the fake server recorded a revocation for key ("session:<id>", "grant:<id>", or "all:<accountId>").
func (s *Server) IsWebSessionRevoked(key string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.webRevoked[key]
}
