package relayserver

import (
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"io"
	"mime"
	"net/http"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// DefaultWSTicketTTL is the single-use lifetime of a browser /v2/ws-ticket.
	DefaultWSTicketTTL = 30 * time.Second
	// DefaultMaxWSTickets caps unexpired in-memory WS tickets globally to bound memory under floods.
	DefaultMaxWSTickets = 16384
	// DefaultMaxWSTicketsPerAccount caps unexpired in-memory WS tickets per account so one account
	// cannot exhaust the global table and DoS other accounts.
	DefaultMaxWSTicketsPerAccount = 64
	// DefaultWSTicketRatePerIP and DefaultWSTicketBurstPerIP bound pre-auth POST /v2/ws-ticket
	// requests per source IP before Ed25519 signature verification or JSON decoding.
	DefaultWSTicketRatePerIP  = 30.0
	DefaultWSTicketBurstPerIP = 100.0
	// WSTunnelSubprotocol is the sole WebSocket subprotocol echoed on browser /v2/tunnel upgrades.
	WSTunnelSubprotocol = "pen-v2"
	// WSTicketSubprotocolPrefix prefixes the single-use opaque ticket in Sec-WebSocket-Protocol.
	// The relay consumes this token during upgrade and MUST NEVER echo it in the response header.
	WSTicketSubprotocolPrefix = "pen-ticket."

	wsTicketBytes         = 32
	maxWSTicketBodyBytes  = 4096
	maxWSTicketTokenChars = 256
	maxWSTicketSrcBuckets = 16384
)

// DefaultWSTicketAllowedOrigins lists the production and nightly browser workspace origins allowed
// to exchange an entitlement JWT for a short-lived /v2/tunnel/<nodeId> WebSocket ticket.
var DefaultWSTicketAllowedOrigins = []string{
	"https://nightly.app.trygoat.ai",
	"https://app.trygoat.ai",
}

type wsTicketEntry struct {
	accountID string
	nodeID    string
	jti       string
	origin    string
	ent       *Entitlement
	expiresAt time.Time
}

type wsTicketRequest struct {
	NodeID          string `json:"nodeId"`
	AllowProxy      *bool  `json:"allowProxy,omitempty"`
	AllowProxySnake *bool  `json:"allow_proxy,omitempty"`
}

type wsTicketResponse struct {
	Ticket      string `json:"ticket"`
	ExpiresAtMs int64  `json:"expiresAtMs"`
	TunnelPath  string `json:"tunnelPath"`
}

func (s *Server) wsTicketTTL() time.Duration {
	if s.WSTicketTTL > 0 {
		return s.WSTicketTTL
	}
	return DefaultWSTicketTTL
}

func (s *Server) maxWSTickets() int {
	return orDefault(s.MaxWSTickets, DefaultMaxWSTickets)
}

func (s *Server) maxWSTicketsPerAccount() int {
	return orDefault(s.MaxWSTicketsPerAccount, DefaultMaxWSTicketsPerAccount)
}

func (s *Server) wsTicketRatePerIP() float64 {
	if s.WSTicketRatePerIP > 0 {
		return s.WSTicketRatePerIP
	}
	return DefaultWSTicketRatePerIP
}

func (s *Server) wsTicketBurstPerIP() float64 {
	if s.WSTicketBurstPerIP > 0 {
		return s.WSTicketBurstPerIP
	}
	return DefaultWSTicketBurstPerIP
}

// allowWSTicketSource enforces pre-auth per-source-IP token-bucket rate limiting on
// POST /v2/ws-ticket before Bearer Ed25519 verification or JSON body decoding.
func (s *Server) allowWSTicketSource(r *http.Request) bool {
	src := s.clientSourceKey(r)
	now := s.entitlementNow()
	rate := s.wsTicketRatePerIP()
	burst := s.wsTicketBurstPerIP()
	s.wsTicketSrcMu.Lock()
	defer s.wsTicketSrcMu.Unlock()
	if s.wsTicketSrcs == nil {
		s.wsTicketSrcs = make(map[string]*pushBucket)
	}
	return takeKeyed(s.wsTicketSrcs, src, now, rate, burst, maxWSTicketSrcBuckets)
}

func (s *Server) wsTicketAllowedOrigins() []string {
	if len(s.WSTicketAllowedOrigins) > 0 {
		return s.WSTicketAllowedOrigins
	}
	return DefaultWSTicketAllowedOrigins
}

func (s *Server) isAllowedWSTicketOrigin(origin string) bool {
	if origin == "" {
		return false
	}
	for _, allowed := range s.wsTicketAllowedOrigins() {
		if origin == allowed {
			return true
		}
	}
	return false
}

func extractBearerAuthorization(r *http.Request) string {
	auth := strings.TrimSpace(r.Header.Get("Authorization"))
	if len(auth) > 7 && strings.EqualFold(auth[:7], "bearer ") {
		return strings.TrimSpace(auth[7:])
	}
	return ""
}

// hasForbiddenAuthQuery reports whether the request URL carries any secret-like query parameter.
// Entitlement JWTs and WS tickets MUST NEVER be accepted in URL query strings.
func hasForbiddenAuthQuery(r *http.Request) bool {
	if r == nil || r.URL == nil || r.URL.RawQuery == "" {
		return false
	}
	for key := range r.URL.Query() {
		switch strings.ToLower(strings.TrimSpace(key)) {
		case "ticket", "ws_ticket", "wsticket", "token", "entitlement", "authorization", "auth", "jwt", "access_token":
			return true
		}
	}
	return false
}

// parseTunnelSubprotocols inspects Sec-WebSocket-Protocol headers for "pen-v2" and at most one
// "pen-ticket.<opaque>" token.
func parseTunnelSubprotocols(r *http.Request) (hasPenV2 bool, ticket string, errReason string) {
	if r == nil {
		return false, "", ""
	}
	seenTicket := false
	for _, hdr := range r.Header.Values("Sec-WebSocket-Protocol") {
		for _, part := range strings.Split(hdr, ",") {
			tok := strings.TrimSpace(part)
			if tok == "" {
				continue
			}
			if tok == WSTunnelSubprotocol {
				hasPenV2 = true
				continue
			}
			if raw, ok := strings.CutPrefix(tok, WSTicketSubprotocolPrefix); ok {
				if seenTicket {
					return hasPenV2, "", "duplicate ws ticket"
				}
				seenTicket = true
				if raw == "" || len(raw) > maxWSTicketTokenChars {
					return hasPenV2, "", "invalid ws ticket"
				}
				ticket = raw
			}
		}
	}
	return hasPenV2, ticket, ""
}

func cloneEntitlement(e *Entitlement) *Entitlement {
	if e == nil {
		return nil
	}
	cp := *e
	if len(e.Scopes) > 0 {
		cp.Scopes = append([]string(nil), e.Scopes...)
	}
	return &cp
}

func (s *Server) mintWSTicket(ent *Entitlement, nodeID, origin string, now time.Time) (string, time.Time, int, string) {
	ttl := s.wsTicketTTL()
	expiresAt := now.UTC().Add(ttl)
	if ent.ExpiresAt > 0 {
		entExp := time.Unix(ent.ExpiresAt, 0).UTC()
		if entExp.Before(expiresAt) {
			expiresAt = entExp
		}
	}
	if !now.UTC().Before(expiresAt) {
		return "", time.Time{}, http.StatusUnauthorized, "relay entitlement expired"
	}
	var raw [wsTicketBytes]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", time.Time{}, http.StatusInternalServerError, "ticket generation failed"
	}
	ticket := rawURLB64.EncodeToString(raw[:])
	digest := sha256.Sum256([]byte(ticket))
	entry := &wsTicketEntry{
		accountID: ent.AccountID,
		nodeID:    nodeID,
		jti:       ent.JTI,
		origin:    origin,
		ent:       cloneEntitlement(ent),
		expiresAt: expiresAt,
	}

	s.wsTicketMu.Lock()
	defer s.wsTicketMu.Unlock()
	if s.wsTickets == nil {
		s.wsTickets = make(map[[32]byte]*wsTicketEntry)
	}
	accountCount := 0
	for k, v := range s.wsTickets {
		if !now.UTC().Before(v.expiresAt) {
			delete(s.wsTickets, k)
			continue
		}
		if v.accountID == ent.AccountID {
			accountCount++
		}
	}
	if accountCount >= s.maxWSTicketsPerAccount() {
		return "", time.Time{}, http.StatusTooManyRequests, "too many pending ws tickets for account"
	}
	if len(s.wsTickets) >= s.maxWSTickets() {
		return "", time.Time{}, http.StatusTooManyRequests, "too many pending ws tickets"
	}
	s.wsTickets[digest] = entry
	return ticket, expiresAt, 0, ""
}

func (s *Server) consumeWSTicket(r *http.Request, rawTicket, nodeID string) (*Entitlement, uint16, string) {
	digest := sha256.Sum256([]byte(rawTicket))
	now := s.entitlementNow().UTC()

	s.wsTicketMu.Lock()
	var entry *wsTicketEntry
	if s.wsTickets != nil {
		entry = s.wsTickets[digest]
		if entry != nil {
			// Always single-use: delete immediately on first presentation regardless of outcome.
			delete(s.wsTickets, digest)
		}
	}
	s.wsTicketMu.Unlock()

	if entry == nil {
		return nil, wire.CodeRelayAuth, "invalid or used ws ticket"
	}
	if !now.Before(entry.expiresAt) {
		return nil, wire.CodeRelayAuth, "ws ticket expired"
	}
	if entry.nodeID != nodeID {
		return nil, wire.CodeRelayAuth, "ws ticket node mismatch"
	}
	if reqOrigin := strings.TrimSpace(r.Header.Get("Origin")); reqOrigin != "" && entry.origin != "" && reqOrigin != entry.origin {
		return nil, wire.CodeRelayAuth, "ws ticket origin mismatch"
	}
	if entry.ent == nil || !entry.ent.CanRelay() || entry.ent.HasForbiddenProxyClaim() {
		return nil, wire.CodeRelayAuth, "ws ticket entitlement denied"
	}
	if entry.ent.NodeID != "" && entry.ent.NodeID != nodeID {
		return nil, wire.CodeRelayAuth, "entitlement node mismatch"
	}
	if s.Entitlements != nil && s.Entitlements.isRevokedAt(entry.ent, now) {
		return nil, wire.CodeRelayAuth, "relay entitlement revoked"
	}
	if entry.ent.ExpiresAt > 0 {
		skew := DefaultEntitlementSkew
		if s.Entitlements != nil {
			skew = s.Entitlements.skew()
		}
		if !now.Before(time.Unix(entry.ent.ExpiresAt, 0).UTC().Add(skew)) {
			return nil, wire.CodeRelayAuth, "relay entitlement expired"
		}
	}
	return entry.ent, 0, ""
}

// handleWSTicket serves POST /v2/ws-ticket (and CORS preflight OPTIONS) for browser /v2/tunnel/<nodeId>
// upgrades. Disallowed/missing Origin -> 403; never echoes or accepts tokens in URL query strings.
func (s *Server) handleWSTicket(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Vary", "Origin")

	if !s.EnableV2Tunnel {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}

	origin := strings.TrimSpace(r.Header.Get("Origin"))
	if !s.isAllowedWSTicketOrigin(origin) {
		http.Error(w, "origin not allowed", http.StatusForbidden)
		return
	}
	w.Header().Set("Access-Control-Allow-Origin", origin)
	w.Header().Set("Access-Control-Allow-Methods", "POST, OPTIONS")
	w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type")
	w.Header().Set("Access-Control-Max-Age", "600")

	if r.Method == http.MethodOptions {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if r.Method != http.MethodPost {
		w.Header().Set("Allow", "POST, OPTIONS")
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	if !s.allowWSTicketSource(r) {
		w.Header().Set("Retry-After", "1")
		http.Error(w, "too many requests", http.StatusTooManyRequests)
		return
	}
	if r.URL.RawQuery != "" {
		http.Error(w, "query parameters not allowed", http.StatusBadRequest)
		return
	}

	token := extractBearerAuthorization(r)
	if token == "" {
		http.Error(w, "authorization bearer required", http.StatusUnauthorized)
		return
	}
	if s.Entitlements == nil {
		http.Error(w, "relay entitlement verifier not configured", http.StatusForbidden)
		return
	}
	ent, err := s.verifyEntitlementToken(r, token)
	if err != nil {
		if errors.Is(err, ErrEntitlementRevoked) {
			http.Error(w, "relay entitlement revoked", http.StatusUnauthorized)
			return
		}
		http.Error(w, "invalid relay entitlement", http.StatusUnauthorized)
		return
	}
	if ent.Onboarding() || !ent.CanRelay() {
		http.Error(w, "relay disabled for entitlement", http.StatusForbidden)
		return
	}
	if s.multiTenantEntitlement() {
		if !ent.HasClientScope() {
			http.Error(w, "entitlement scope denied", http.StatusForbidden)
			return
		}
	} else if !ent.AllowsScope("relay", "client", "relay:client", "tunnel", "relay:tunnel", "uplink", "relay:uplink", "control", "relay:control") {
		http.Error(w, "entitlement scope denied", http.StatusForbidden)
		return
	}
	if ent.HasForbiddenProxyClaim() {
		http.Error(w, "proxy relay disabled", http.StatusForbidden)
		return
	}
	if s.RequireBrowserWorkspaceClaim && !ent.BrowserWorkspace {
		http.Error(w, "browser workspace entitlement required", http.StatusForbidden)
		return
	}

	mediaType, _, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
	if err != nil || !strings.EqualFold(mediaType, "application/json") {
		http.Error(w, "application/json content-type required", http.StatusUnsupportedMediaType)
		return
	}

	r.Body = http.MaxBytesReader(w, r.Body, maxWSTicketBodyBytes)
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	var req wsTicketRequest
	if err := dec.Decode(&req); err != nil {
		http.Error(w, "invalid json body", http.StatusBadRequest)
		return
	}
	if err := dec.Decode(&struct{}{}); !errors.Is(err, io.EOF) {
		http.Error(w, "invalid json body", http.StatusBadRequest)
		return
	}
	if (req.AllowProxy != nil && *req.AllowProxy) || (req.AllowProxySnake != nil && *req.AllowProxySnake) {
		http.Error(w, "proxy relay disabled", http.StatusForbidden)
		return
	}
	if !ident.ValidNodeID(req.NodeID) {
		http.Error(w, "bad node id", http.StatusBadRequest)
		return
	}
	if ent.NodeID != "" && ent.NodeID != req.NodeID {
		http.Error(w, "entitlement node mismatch", http.StatusForbidden)
		return
	}

	ticket, expiresAt, errStatus, errMsg := s.mintWSTicket(ent, req.NodeID, origin, s.entitlementNow())
	if errStatus != 0 {
		http.Error(w, errMsg, errStatus)
		return
	}

	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(http.StatusOK)
	_ = json.NewEncoder(w).Encode(wsTicketResponse{
		Ticket:      ticket,
		ExpiresAtMs: expiresAt.UTC().UnixMilli(),
		TunnelPath:  "/v2/tunnel/" + req.NodeID,
	})
}

func (s *Server) verifyClientOrTunnelAuth(r *http.Request, role, nodeID string) (ent *Entitlement, offeredPenV2 bool, rejectCode uint16, rejectReason string) {
	hasPenV2, rawTicket, protoErr := parseTunnelSubprotocols(r)
	if hasForbiddenAuthQuery(r) {
		return nil, hasPenV2, wire.CodeRelayAuth, "query auth forbidden"
	}
	if protoErr != "" {
		return nil, hasPenV2, wire.CodeRelayAuth, protoErr
	}
	if rawTicket != "" {
		if role != "tunnel" {
			return nil, false, wire.CodeRelayAuth, "ws ticket only valid on tunnel"
		}
		ent, code, reason := s.consumeWSTicket(r, rawTicket, nodeID)
		return ent, hasPenV2, code, reason
	}
	ent, code, reason := s.verifyClientEntitlement(r)
	return ent, hasPenV2, code, reason
}
