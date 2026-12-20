// Package relayserver is the Pen relay in Go: the same contract as infra/pen-relay (uplink auth with
// origin binding, the session mux, caps, timeouts, backpressure and acks), for running a relay on
// any machine with "goat2-pen relay serve".
package relayserver

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"net/http"
	"net/netip"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Contract limits.
const (
	MessageMax   = 1 << 20
	SocketWindow = 4 << 20
	LightSession = 16 << 10
	// FirstMessageMax is the largest first message a client sends on a session (contract "Sessions").
	FirstMessageMax = 4096
	RelayHeadroom   = 64 << 10
	PendingMax      = 128
	ActiveMax       = 512
	challengeLen    = 32
	answerLen       = 96
	// closePolicyViolation is the WebSocket close for a rejected Noise ephemeral (1008).
	closePolicyViolation uint16 = 1008
	// queueSlack is what a socket's outbound queue may hold past the contract windows (pongs).
	queueSlack = 64 << 10
	// maxQueuedPongs caps pongs waiting behind a slow write; more pings get no pong until it drains.
	maxQueuedPongs = 8
)

// Close codes the relay sends besides the wire package's.
const (
	CodeUnsupported uint16 = 1003
	CodeTooBig      uint16 = 1009
)

// Version is what /healthz reports.
const Version = "pen-relay/1.0"

// Limits are the relay's timeouts.
type Limits struct {
	AuthTimeout    time.Duration
	PendingTimeout time.Duration
	IdleTimeout    time.Duration
	// WriteTimeout bounds one write and a closing handshake; a socket that stalls longer is dropped.
	WriteTimeout time.Duration
}

// DefaultLimits are the contract's: 10 s auth, 10 s pending, 90 s idle.
func DefaultLimits() Limits {
	return Limits{AuthTimeout: 10 * time.Second, PendingTimeout: 10 * time.Second, IdleTimeout: 90 * time.Second, WriteTimeout: 10 * time.Second}
}

// Hooks let tests and wrappers observe the relay.
type Hooks struct {
	// OnUplink is called after an uplink authenticates.
	OnUplink func(nodeID string)
	// OnAck is called with every accepted ack on an uplink.
	OnAck func(nodeID string, total uint64)
	// OnBadAck is called when an ack closes a socket 4402.
	OnBadAck func()
	// OnSocketDone is called when a socket's handler, reader and writer have all ended.
	OnSocketDone func(nodeID, role string)
	// OnMessage is called with each message a socket sent (role "node" or "client"), before the
	// relay handles it; blocking here holds that socket's later messages too (tests hold forwarding
	// or pongs).
	OnMessage func(nodeID, role string, text bool)
	// OnSocketStart is called when an upgraded socket joins its node's room (role "node" or "client";
	// control is a client's declared control channel), and OnRead with each message a socket sent, after
	// OnMessage and under the room's lock: its size, the session id (a client's own, or an uplink frame's;
	// 0 when none) and its kind: "text", "auth" (an uplink's answer), "data" (a client's), or an uplink
	// frame's "open", "data", "close" or "frame<n>" (relaytest's event log counts sessions, bytes and
	// round trips with them).
	OnSocketStart func(nodeID, role string, control bool)
	OnRead        func(nodeID, role string, text bool, n int, sid uint32, kind string)
	// OnEnd is called when the relay ends a socket with a close code (role "node" or "client"),
	// and OnWriteFailed when a socket's write failed or timed out (tests count exit paths).
	OnEnd         func(role string, code uint16)
	OnWriteFailed func(role string)
	// failWrite, when set, is asked before each data write to a socket (role, and for a client its
	// node id and session id) and fails that write as a timed-out one when it returns an error.
	failWrite func(nodeID, role string, sid uint32) error
	// counted, when set, is called once a session's bytes are in the traffic totals.
	counted func()
	// afterAccept, when set, runs right after websocket.Accept returns and before s.mu.Lock()
	// registers the socket (lets internal tests reproduce handshake-window races deterministically).
	afterAccept func(nodeID, role string)
	// beforeAuthSwap, when set, runs in an in-band entitlement renewal after the token was verified and before the
	// revocation recheck and swap under s.mu (rm.mu held), so internal tests can revoke in that window.
	beforeAuthSwap func()
}

// Server is a relay. It is an http.Handler.
type Server struct {
	entitlementObserve entitlementCounters
	Limits             Limits
	// PublicOrigin is the origin uplinks sign (wss://host); requests for any other Host get 421.
	// Empty only for loopback and tests, where the origin follows each request.
	PublicOrigin string
	Hooks        Hooks
	// MaxSockets, MaxPerIP and MaxUnauthPerNode cap all sockets, one source address's sockets and
	// one node id's unauthenticated uplinks; past them a request gets HTTP 429 (0 means the default).
	MaxSockets       int
	MaxPerIP         int
	MaxUnauthPerNode int
	// MaxActivePerNode overrides ActiveMax per node when > 0.
	MaxActivePerNode int
	// MaxPendingPerNode overrides PendingMax per node when > 0.
	MaxPendingPerNode int
	// EnableV2Tunnel enables the multiplexed /v2/tunnel/<nodeId> endpoint. Default false (returns 404).
	EnableV2Tunnel bool
	// WSTicketAllowedOrigins overrides DefaultWSTicketAllowedOrigins for POST /v2/ws-ticket CORS.
	WSTicketAllowedOrigins []string
	// RequireBrowserWorkspaceClaim gates POST /v2/ws-ticket on ent.BrowserWorkspace == true.
	RequireBrowserWorkspaceClaim bool
	// WSTicketTTL overrides DefaultWSTicketTTL (30s) for single-use /v2/ws-ticket tokens.
	WSTicketTTL time.Duration
	// MaxWSTickets bounds unexpired in-memory WS tickets globally (0 defaults to DefaultMaxWSTickets).
	MaxWSTickets int
	// MaxWSTicketsPerAccount bounds unexpired in-memory WS tickets per account (0 defaults to DefaultMaxWSTicketsPerAccount).
	MaxWSTicketsPerAccount int
	// WSTicketRatePerIP and WSTicketBurstPerIP rate-limit pre-auth POST /v2/ws-ticket requests per
	// source IP before token verification (0 defaults to DefaultWSTicketRatePerIP / DefaultWSTicketBurstPerIP).
	WSTicketRatePerIP  float64
	WSTicketBurstPerIP float64
	// MaxTunnelStreams caps concurrent logical streams per /v2/tunnel/<nodeId> socket (0 defaults
	// to max(DefaultMaxTunnelStreams, MaxActivePerNode)).
	MaxTunnelStreams int
	// MaxTunnelRejectedOpens sets the decaying-bucket burst of rejected/self-evicted stream opens
	// per /v2/tunnel/<nodeId> socket before the tunnel closes 4429 (0 defaults to
	// DefaultMaxTunnelRejectedOpens).
	MaxTunnelRejectedOpens int
	// TunnelOpensPerSec and TunnelOpenBurst rate-limit logical stream OPEN frames per tunnel
	// socket (0 uses DefaultTunnelOpensPerSec / DefaultTunnelOpenBurst).
	TunnelOpensPerSec float64
	TunnelOpenBurst   float64
	// MaxQueued caps the memory all sockets' queued and partly read messages hold together, so
	// slow readers on many sockets cannot grow the process past its memory limit (0 means
	// DefaultMaxQueued). MaxQueuedPerSource caps one source address's part of it, so the
	// sockets of one source that stop reading cannot fill it for everyone (0 means
	// DefaultMaxQueuedPerSource, never more than MaxQueued).
	MaxQueued          int
	MaxQueuedPerSource int
	// MaxReading caps what messages being read hold past each socket's read allowance (0 means
	// DefaultMaxReading); one source holds at most an eighth of it.
	MaxReading int
	// TrafficLog receives one line per session the node answered and the byte totals every
	// SummaryEvery (traffic.go); nil writes nothing. Set it before the relay serves.
	TrafficLog io.Writer
	// TrafficNodes are the node ids (full) that get totals and session lines in TrafficLog; the
	// relay-wide totals count every session. Set it before the relay serves.
	TrafficNodes map[string]bool
	// Meter meters sessions per account (meter.go); the zero value meters nothing. Set it before
	// the relay serves.
	Meter Meter
	// Entitlements verifies Ed25519 JWT entitlements on uplinks and account rooms (entitlement.go).
	// Set it before the relay serves.
	Entitlements *EntitlementVerifier
	// RequireEntitlement refuses uplinks, clients and tunnels without a verified relay-allowed entitlement.
	RequireEntitlement bool
	// RequireRouteToken requires a valid "rt-*" X-GOAT-Route-Token preimage on every /v1/node/<nodeId> uplink
	// upgrade. False (default) preserves rollout compatibility while still protecting any live publisher that
	// registered with a route token or entitlement routeTokenHash.
	RequireRouteToken bool
	// NoAuthRefresh turns the in-band entitlement renewal off (authrefresh.go): the relay then neither advertises
	// AuthRefreshCap nor takes a renewal, as a relay from before contract v1.21 (tests of the node's fallback).
	NoAuthRefresh bool
	// Quota enforces post-auth per-account / per-node byte, frame and session rate limits (quota.go);
	// the zero value disables quota enforcement. Set it before the relay serves.
	Quota Quota
	// Now overrides the wall clock for revocation TTLs and owner slot leases (tests).
	Now func() time.Time
	// JWTVerifier optionally verifies revocation/owner-lineage bearer JWTs carried in
	// X-GOAT-Revocation-Authorization on WebSocket upgrade requests (revocation.go).
	// When nil, existing upgrades work unchanged and Authorization: Bearer remains exclusively
	// for relay entitlements.
	JWTVerifier JWTVerifier
	// JWTRequired rejects WebSocket upgrades that omit X-GOAT-Revocation-Authorization when JWTVerifier is set.
	JWTRequired bool
	// RevocationAdminToken gates /revocations/push and /owner-slot* admin HTTP endpoints via
	// constant-time X-GOAT-Revocation-Authorization (or Authorization) Bearer comparison.
	// Empty disables those endpoints (HTTP 404). Never accepted by GET /revocations/stream.
	RevocationAdminToken string
	// RevocationStreamToken gates GET /revocations/stream via constant-time
	// X-GOAT-Revocation-Authorization (or Authorization) Bearer comparison.
	// Empty disables the stream endpoint (HTTP 404). Never accepted by admin endpoints.
	RevocationStreamToken string
	// RevocationKeepalive sets the keepalive interval on GET /revocations/stream (0 means DefaultRevocationKeepalive).
	RevocationKeepalive time.Duration
	// OnRevocationStoreFull, when set, is called whenever an incoming revocation cannot be stored
	// because the bounded revocation store is full of unexpired entries.
	OnRevocationStoreFull func(RevocationEvent)
	// MaxRevocations and RevocationTTL bound the in-memory revocation store (0 means defaults).
	MaxRevocations int
	RevocationTTL  time.Duration
	// MaxOwnerSlots bounds the in-memory 1-slot owner lineage registry (0 means DefaultMaxOwnerSlots).
	MaxOwnerSlots int
	// TrustProxyCIDRs lists proxy IP prefixes whose X-Forwarded-For header (and CF-Connecting-IP
	// when TrustCFConnectingIP is also enabled) is trusted when deriving per-source caps.
	// Empty = fail-closed, ignore all proxy headers.
	TrustProxyCIDRs []netip.Prefix
	// TrustCFConnectingIP gates honoring CF-Connecting-IP from peers matching TrustProxyCIDRs.
	// Default false so non-Cloudflare reverse proxies cannot have CF-Connecting-IP spoofed.
	TrustCFConnectingIP bool
	// DisablePublicAdmin disables /revocations/* and /owner-slot* on ServeHTTP when admin endpoints
	// are served on a dedicated listener via AdminHandler().
	DisablePublicAdmin bool
	// Push, when set, serves /v1/push/* (push.go, push_http.go); nil answers 404 there. The
	// caller owns it and closes it after the relay.
	Push *PushService

	queued, reading atomic.Int64
	traffic         traffic
	// handlers counts the socket handlers running; Close waits for them before the last summary.
	handlers sync.WaitGroup

	mu sync.Mutex
	// closing, once Close starts, refuses new sockets.
	closing bool
	// closeOnce makes Close run once; a concurrent caller waits for it.
	closeOnce         sync.Once
	rooms             map[string]*room
	socks             map[*sock]struct{}
	ownerAccountSocks map[string]map[*sock]struct{}
	total             int
	perIP             map[string]int
	shares            map[string]*source
	unauth            map[string][]*sock // unauthenticated uplinks per node, oldest first

	// acctMu guards acctRooms and acctClosing (accountroom.go).
	acctMu      sync.Mutex
	acctRooms   map[acctRoomKey]*acctRoom
	acctClosing bool

	// meterMu guards accounts and each account's rooms; it is taken under s.mu, never the reverse.
	meterMu  sync.Mutex
	accounts map[string]*account
	// pruned is when a full account map was last scanned (prunes counts the scans, for tests);
	// maxAccounts overrides MaxAccounts in tests. Guarded by meterMu.
	pruned      time.Time
	prunes      int
	maxAccounts int
	// meterDirty is set whenever an account is charged; MeterSnapshot clears it.
	meterDirty atomic.Bool

	// quotaMu guards quotaBuckets and quotaPruned; taken under s.mu, never the reverse.
	quotaMu      sync.Mutex
	quotaBuckets map[string]*quotaAccount
	quotaPruned  time.Time

	// Revocation store, push subscribers, and 1-slot owner lineage registry (revocation.go, ownerslot.go).
	revOnce     sync.Once
	revStore    *RevocationStore
	revSubMu    sync.Mutex
	revSubs     map[*revSubscriber]struct{}
	revStopOnce sync.Once
	revStop     chan struct{}
	ownerOnce   sync.Once
	ownerSlots  *OwnerSlotRegistry

	// Single-use browser WS ticket store and pre-auth per-IP rate limiter (ws_ticket.go).
	wsTicketMu    sync.Mutex
	wsTickets     map[[32]byte]*wsTicketEntry
	wsTicketSrcMu sync.Mutex
	wsTicketSrcs  map[string]*pushBucket
}

// Default caps.
const (
	DefaultMaxSockets         = 4096
	DefaultMaxPerIP           = 1024
	DefaultMaxUnauthPerNode   = 4
	DefaultMaxQueued          = 192 << 20
	DefaultMaxQueuedPerSource = 16 << 20
	DefaultMaxReading         = 32 << 20
)

func orDefault(v, d int) int {
	if v > 0 {
		return v
	}
	return d
}

// New builds a relay with limits.
func New(l Limits) *Server {
	d := DefaultLimits()
	for _, f := range []struct {
		v *time.Duration
		d time.Duration
	}{
		{&l.AuthTimeout, d.AuthTimeout}, {&l.PendingTimeout, d.PendingTimeout},
		{&l.IdleTimeout, d.IdleTimeout}, {&l.WriteTimeout, d.WriteTimeout},
	} {
		if *f.v <= 0 {
			*f.v = f.d
		}
	}
	return &Server{Limits: l, rooms: map[string]*room{}, socks: map[*sock]struct{}{},
		ownerAccountSocks: map[string]map[*sock]struct{}{},
		perIP:             map[string]int{}, shares: map[string]*source{}, unauth: map[string][]*sock{}}
}

// sourceKey is what the per-source cap counts: the IPv4 address, or the IPv6 /64, since one
// IPv6 host usually holds a whole /64.
func sourceKey(remoteAddr string) string {
	host, _, err := net.SplitHostPort(remoteAddr)
	if err != nil {
		host = remoteAddr
	}
	if i := strings.IndexByte(host, '%'); i >= 0 {
		host = host[:i]
	}
	ip := net.ParseIP(host)
	if ip == nil {
		return host
	}
	if v4 := ip.To4(); v4 != nil {
		return v4.String()
	}
	return ip.Mask(net.CIDRMask(64, 128)).String() + "/64"
}

func parseRemoteAddrIP(remoteAddr string) (netip.Addr, bool) {
	host, _, err := net.SplitHostPort(remoteAddr)
	if err != nil {
		host = remoteAddr
	}
	if i := strings.IndexByte(host, '%'); i >= 0 {
		host = host[:i]
	}
	addr, err := netip.ParseAddr(strings.TrimSpace(host))
	if err != nil {
		return netip.Addr{}, false
	}
	return addr.Unmap(), true
}

func addrSourceKey(addr netip.Addr) string {
	addr = addr.Unmap()
	if addr.Is4() {
		return addr.String()
	}
	p, err := addr.Prefix(64)
	if err != nil {
		return addr.String()
	}
	return p.Masked().Addr().String() + "/64"
}

func (s *Server) isTrustedProxy(addr netip.Addr) bool {
	if !addr.IsValid() || len(s.TrustProxyCIDRs) == 0 {
		return false
	}
	addr = addr.Unmap()
	for _, p := range s.TrustProxyCIDRs {
		if p.Contains(addr) {
			return true
		}
	}
	return false
}

// clientSourceKey returns the per-source rate/queue key for r. Proxy headers are honored ONLY
// when the TCP peer IP in r.RemoteAddr falls inside s.TrustProxyCIDRs; CF-Connecting-IP additionally
// requires s.TrustCFConnectingIP. Multiple X-Forwarded-For header lines are joined before walking
// right-to-left so proxy-appended headers cannot be bypassed by client-injected first headers.
func (s *Server) clientSourceKey(r *http.Request) string {
	if r == nil {
		return ""
	}
	peer, ok := parseRemoteAddrIP(r.RemoteAddr)
	if !ok {
		return sourceKey(r.RemoteAddr)
	}
	if !s.isTrustedProxy(peer) {
		return addrSourceKey(peer)
	}
	if s.TrustCFConnectingIP {
		if cf := strings.TrimSpace(r.Header.Get("CF-Connecting-IP")); cf != "" {
			if addr, err := netip.ParseAddr(cf); err == nil {
				return addrSourceKey(addr)
			}
		}
	}
	if xffVals := r.Header.Values("X-Forwarded-For"); len(xffVals) > 0 {
		parts := strings.Split(strings.Join(xffVals, ","), ",")
		var leftmostValid netip.Addr
		for i := len(parts) - 1; i >= 0; i-- {
			addr, err := netip.ParseAddr(strings.TrimSpace(parts[i]))
			if err != nil {
				continue
			}
			addr = addr.Unmap()
			leftmostValid = addr
			if !s.isTrustedProxy(addr) {
				return addrSourceKey(addr)
			}
		}
		if leftmostValid.IsValid() {
			return addrSourceKey(leftmostValid)
		}
	}
	return addrSourceKey(peer)
}

// AdminHandler serves the relay's administrative endpoints (/healthz, /revocations/*, /owner-slot*)
// on a dedicated (typically loopback) listener, independent of PublicOrigin Host matching.
func (s *Server) AdminHandler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/healthz":
			w.Header().Set("content-type", "application/json")
			w.Header().Set("cache-control", "no-store")
			w.Write([]byte(`{"ok":true,"version":"` + Version + `"}`))
		case "/entitlement/observe":
			s.handleEntitlementObserve(w, r)
		case "/revocations/push":
			s.handleRevocationPush(w, r)
		case "/revocations/stream":
			s.handleRevocationStream(w, r)
		case "/owner-slot/claim":
			s.handleOwnerSlotClaim(w, r)
		case "/owner-slot/transfer":
			s.handleOwnerSlotTransfer(w, r)
		case "/owner-slot":
			s.handleOwnerSlotGet(w, r)
		default:
			http.Error(w, "not found", http.StatusNotFound)
		}
	})
}

func parseRoute(path string) (role, nodeID string, ok bool) {
	if id, found := strings.CutPrefix(path, "/v1/node/"); found && !strings.Contains(id, "/") {
		return "node", id, true
	}
	if id, found := strings.CutPrefix(path, "/v1/client/"); found && !strings.Contains(id, "/") {
		return "client", id, true
	}
	if id, found := strings.CutPrefix(path, "/v2/tunnel/"); found && !strings.Contains(id, "/") {
		return "tunnel", id, true
	}
	return "", "", false
}

func (s *Server) maxActivePerNode() int  { return orDefault(s.MaxActivePerNode, ActiveMax) }
func (s *Server) maxPendingPerNode() int { return orDefault(s.MaxPendingPerNode, PendingMax) }

// Queued is the memory every socket's queued and partly read messages hold now.
func (s *Server) Queued() int64 { return s.queued.Load() }

func (s *Server) maxQueued() int64 { return int64(orDefault(s.MaxQueued, DefaultMaxQueued)) }

func (s *Server) maxPerSource() int64 {
	return min(int64(orDefault(s.MaxQueuedPerSource, DefaultMaxQueuedPerSource)), s.maxQueued())
}

func (s *Server) maxReading() int64 { return int64(orDefault(s.MaxReading, DefaultMaxReading)) }

// Reading is what messages being read hold past their sockets' read allowance now.
func (s *Server) Reading() int64 { return s.reading.Load() }

// shareLocked is ip's part of the budget, held once more.
func (s *Server) shareLocked(ip string) *source {
	src := s.shares[ip]
	if src == nil {
		src = &source{}
		s.shares[ip] = src
	}
	src.refs++
	return src
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	// With a public origin, the request's Host must name it: uplinks sign that origin, and a relay
	// reached under another name must not let a node sign for it.
	if s.PublicOrigin != "" && !s.hostMatches(r.Host) {
		http.Error(w, "misdirected request", http.StatusMisdirectedRequest)
		return
	}
	switch r.URL.Path {
	case "/healthz":
		w.Header().Set("content-type", "application/json")
		w.Header().Set("cache-control", "no-store")
		w.Write([]byte(`{"ok":true,"version":"` + Version + `"}`))
		return
	case "/revocations/push":
		if s.DisablePublicAdmin {
			http.Error(w, "not found", http.StatusNotFound)
			return
		}
		s.handleRevocationPush(w, r)
		return
	case "/revocations/stream":
		if s.DisablePublicAdmin {
			http.Error(w, "not found", http.StatusNotFound)
			return
		}
		s.handleRevocationStream(w, r)
		return
	case "/owner-slot/claim":
		if s.DisablePublicAdmin {
			http.Error(w, "not found", http.StatusNotFound)
			return
		}
		s.handleOwnerSlotClaim(w, r)
		return
	case "/owner-slot/transfer":
		if s.DisablePublicAdmin {
			http.Error(w, "not found", http.StatusNotFound)
			return
		}
		s.handleOwnerSlotTransfer(w, r)
		return
	case "/owner-slot":
		if s.DisablePublicAdmin {
			http.Error(w, "not found", http.StatusNotFound)
			return
		}
		s.handleOwnerSlotGet(w, r)
		return
	case "/v2/ws-ticket":
		s.handleWSTicket(w, r)
		return
	}
	if am := accountRoomRoute.FindStringSubmatch(r.URL.Path); am != nil {
		s.serveAccountRoom(w, r, am[1])
		return
	}
	if strings.HasPrefix(r.URL.Path, "/v1/push/") {
		s.servePush(w, r)
		return
	}
	role, nodeID, ok := parseRoute(r.URL.Path)
	if !ok || (role == "tunnel" && !s.EnableV2Tunnel) {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}
	if !ident.ValidNodeID(nodeID) {
		http.Error(w, "bad node id", http.StatusBadRequest)
		return
	}
	var (
		ent            *Entitlement
		offeredPenV2   bool
		wsRejectCode   uint16
		wsRejectReason string
	)
	if role == "node" {
		var status int
		var msg string
		ent, status, wsRejectCode, msg = s.verifyUplinkEntitlement(r, nodeID)
		if status != 0 {
			if msg == reasonEntitlementRequired && strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
				s.countEntitlement(role, false)
			}
			http.Error(w, msg, status)
			return
		}
		wsRejectReason = msg
	} else {
		ent, offeredPenV2, wsRejectCode, wsRejectReason = s.verifyClientOrTunnelAuth(r, role, nodeID)
	}
	if !strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
		http.Error(w, "websocket upgrade required", http.StatusUpgradeRequired)
		return
	}
	acceptOpts := &websocket.AcceptOptions{
		CompressionMode: websocket.CompressionDisabled,
		// Browsers' Origin headers are not checked: the Noise layer and the uplink challenge
		// authenticate, and clients may run on any page.
		InsecureSkipVerify: true,
	}
	if role == "tunnel" && offeredPenV2 {
		// Echo ONLY "pen-v2" — never echo any secret "pen-ticket.<opaque>" subprotocol.
		acceptOpts.Subprotocols = []string{WSTunnelSubprotocol}
	}
	if wsRejectCode != 0 {
		k := &sock{srv: s, nodeID: nodeID, ip: s.clientSourceKey(r)}
		ok, _ := s.reserve(k, false)
		if !ok {
			http.Error(w, "too many sockets", http.StatusTooManyRequests)
			return
		}
		defer s.handlers.Done()
		ws, err := websocket.Accept(w, r, acceptOpts)
		if err == nil {
			if wsRejectReason == reasonEntitlementRequired {
				s.countEntitlement(role, false)
			}
			_ = ws.Close(websocket.StatusCode(wsRejectCode), wsRejectReason)
		}
		s.unreserve(k)
		return
	}
	var claims *JWTClaims
	if s.JWTVerifier != nil {
		var err error
		claims, err = s.JWTVerifier.VerifyRequest(r, s.clockNow())
		if err != nil {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		if claims == nil && s.JWTRequired {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		if claims != nil && claims.NodeID != "" && claims.NodeID != nodeID {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
		if ent != nil && claims != nil && claims.AccountID != "" && ent.AccountID != "" && claims.AccountID != ent.AccountID {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
	}
	var jwtJTI, jwtSub, ownerAcct, ownerLineage string
	var jwtIAT, jwtExpiresAt time.Time
	if claims != nil {
		jwtJTI = claims.JTI
		jwtSub = claims.Subject
		jwtIAT = claims.IssuedAt
		jwtExpiresAt = claims.ExpiresAt
		ownerAcct = firstNonEmpty(claims.AccountID, claims.Subject)
		ownerLineage = claims.OwnerLineageID
	}
	if (claims != nil || ent == nil) && s.IsJWTRevokedAt(jwtJTI, jwtSub, nodeID, jwtIAT) {
		http.Error(w, "token revoked", http.StatusUnauthorized)
		return
	}
	if ownerAcct != "" && ownerLineage != "" {
		if err := s.verifyOwnerLineageHandshake(ownerAcct, ownerLineage); err != nil {
			http.Error(w, "owner lineage conflict", http.StatusConflict)
			return
		}
	}
	var (
		routeTokenHash    [32]byte
		hasRouteTokenHash bool
	)
	if role == "node" {
		var rtStatus int
		var rtMsg string
		routeTokenHash, hasRouteTokenHash, rtStatus, rtMsg = s.checkUplinkRouteToken(r, nodeID, ent)
		if rtStatus != 0 {
			http.Error(w, rtMsg, rtStatus)
			return
		}
	}
	k := &sock{
		srv:               s,
		nodeID:            nodeID,
		ip:                s.clientSourceKey(r),
		ent:               ent,
		jwtJTI:            jwtJTI,
		jwtSub:            jwtSub,
		jwtIAT:            jwtIAT,
		jwtExpiresAt:      jwtExpiresAt,
		ownerAccountID:    ownerAcct,
		ownerLineageID:    ownerLineage,
		routeTokenHash:    routeTokenHash,
		hasRouteTokenHash: hasRouteTokenHash,
	}
	if (role == "client" || role == "tunnel") && r.URL.Query().Get(wire.ChannelParam) == wire.ChannelControl {
		if s.entitlementRequired() || ent != nil {
			k.control = ent != nil && !ent.Onboarding() && ent.HasControlScope()
		} else {
			k.control = true
		}
	}
	ok, victim := s.reserve(k, role == "node")
	if !ok {
		http.Error(w, "too many sockets", http.StatusTooManyRequests)
		return
	}
	defer s.handlers.Done()
	if victim != nil {
		s.evict(victim)
	}
	if memoryTight() {
		ws, err := websocket.Accept(w, r, acceptOpts)
		if err == nil {
			_ = ws.Close(websocket.StatusTryAgainLater, "busy")
		}
		s.unreserve(k)
		return
	}
	// net/http clears its read and write deadlines when Accept hijacks the connection; an upgraded
	// socket keeps its own idle and write timeouts.
	ws, err := websocket.Accept(w, r, acceptOpts)
	if err != nil {
		s.unreserve(k)
		return
	}
	if ent == nil && !s.RequireEntitlement && s.Entitlements != nil && extractEntitlementToken(r) == "" {
		s.countEntitlement(role, true)
	}
	if f := s.Hooks.afterAccept; f != nil {
		f(nodeID, role)
	}
	ws.SetReadLimit(-1)
	origin := s.requestOrigin(r)
	k.ws, k.out = ws, newOutq(ws, s.Limits.WriteTimeout, k.budget)
	if f := s.Hooks.OnWriteFailed; f != nil {
		k.out.onWriteFail = func() { f(k.roleName()) }
	}
	if f := s.Hooks.failWrite; f != nil {
		k.out.failWrite = func() error { return f(nodeID, k.roleName(), k.sid) }
	}
	s.mu.Lock()
	competingOwner := s.hasCompetingOwnerSockLocked(k.ownerAccountID, k.ownerLineageID)
	if competingOwner {
		// Do not register a rejected competing lineage as a live owner socket.
		k.ownerLineageID = ""
	}
	s.socks[k] = struct{}{}
	if k.ownerAccountID != "" && k.ownerLineageID != "" {
		if s.ownerAccountSocks == nil {
			s.ownerAccountSocks = make(map[string]map[*sock]struct{})
		}
		acctSet := s.ownerAccountSocks[k.ownerAccountID]
		if acctSet == nil {
			acctSet = make(map[*sock]struct{})
			s.ownerAccountSocks[k.ownerAccountID] = acctSet
		}
		acctSet[k] = struct{}{}
	}
	abort := s.closing
	rm := s.rooms[nodeID]
	if rm == nil {
		rm = &room{
			srv:            s,
			nodeID:         nodeID,
			accountID:      nodeBillingKey(nodeID),
			clients:        map[uint32]*sock{},
			pendingClients: map[uint32]*sock{},
			meteredClients: map[uint32]*sock{},
		}
		if s.metering() {
			rm.acct = s.accountLocked(rm.accountID, rm)
		}
		if s.quotaEnabled() {
			rm.quota = s.acquireQuotaKeyLocked(s.quotaKeyForRoomLocked(rm))
		}
		s.rooms[nodeID] = rm
	}
	rm.refs++
	// role is set with room under s.mu: evict reads room under s.mu and then role, so it never
	// sees a node socket without its role.
	switch role {
	case "node":
		k.role = roleNode
	case "tunnel":
		k.role = roleTunnel
	default:
		k.role = roleClient
	}
	k.room = rm
	evicted := k.evicted
	s.mu.Unlock()
	if f := s.Hooks.OnSocketStart; f != nil {
		f(nodeID, role, k.control)
	}
	if abort {
		// Close took its list of sockets before this one joined.
		ws.CloseNow()
	}
	if f := s.Hooks.OnSocketDone; f != nil {
		// Deferred first so it runs last, once release has given back the socket's room and share.
		defer func() {
			f(nodeID, k.roleName())
		}()
	}
	if role == "client" {
		// After release, so a slow log never holds the socket's caps.
		defer func() {
			if k.sid != 0 {
				s.sessionDone(k)
			}
		}()
	}
	defer s.release(k)
	// Re-check revocation, JWT expiry, and canonical owner lineage after joining s.socks so no concurrent
	// RevokeJWT or TransferOwnerSlot can slip through the handshake window.
	if k.ent != nil && s.Entitlements != nil && s.Entitlements.isRevokedAt(k.ent, s.entitlementNow()) {
		rm.mu.Lock()
		rm.closeSock(k, wire.CodeRelayAuth)
		rm.mu.Unlock()
		k.out.wait()
		return
	}
	if ((k.jwtJTI != "" || k.jwtSub != "" || k.ent == nil) && s.IsJWTRevokedAt(k.jwtJTI, k.jwtSub, k.nodeID, k.jwtIAT)) || (!k.jwtExpiresAt.IsZero() && !k.jwtExpiresAt.After(s.clockNow())) {
		rm.mu.Lock()
		rm.closeSock(k, CodeRevoked)
		rm.mu.Unlock()
		k.out.wait()
		return
	}
	if competingOwner || (k.ownerAccountID != "" && k.ownerLineageID != "" && s.OwnerSlots().VerifyConnection(k.ownerAccountID, k.ownerLineageID, s.clockNow()) != nil) {
		rm.mu.Lock()
		rm.closeSock(k, CodeOwnerConflict)
		rm.mu.Unlock()
		k.out.wait()
		return
	}
	switch role {
	case "node":
		rm.acceptUplink(k, origin)
		if evicted {
			// A newer uplink for this node took its place while this one was upgrading.
			rm.mu.Lock()
			rm.fail(k, wire.CodeCaps)
			rm.mu.Unlock()
		}
	case "tunnel":
		if !rm.acceptTunnel(k) {
			k.out.wait()
			return
		}
	default:
		if !rm.acceptClient(k) {
			k.out.wait()
			return
		}
	}
	k.readLoop()
	k.out.wait()
}

// reserve counts a socket against the caps before it is accepted. An uplink past the
// unauthenticated cap for its node takes the place of the oldest one, which reserve returns: a
// squatter holding unanswered uplinks must not lock the real node out.
func (s *Server) reserve(k *sock, uplink bool) (bool, *sock) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closing || s.total >= orDefault(s.MaxSockets, DefaultMaxSockets) || s.perIP[k.ip] >= orDefault(s.MaxPerIP, DefaultMaxPerIP) {
		return false, nil
	}
	s.handlers.Add(1)
	s.total++
	s.perIP[k.ip]++
	k.budget = &budget{srv: s, src: s.shareLocked(k.ip)}
	if !uplink {
		return true, nil
	}
	var victim *sock
	if q := s.unauth[k.nodeID]; len(q) >= orDefault(s.MaxUnauthPerNode, DefaultMaxUnauthPerNode) {
		victim = q[0]
		s.authedLocked(victim)
		victim.evicted = true
	}
	k.unauthCounted = true
	s.unauth[k.nodeID] = append(s.unauth[k.nodeID], k)
	return true, victim
}

// evict closes an unauthenticated uplink 4429 unless it authenticated meanwhile; one still
// upgrading closes itself when it joins its room.
func (s *Server) evict(v *sock) {
	s.mu.Lock()
	rm := v.room
	s.mu.Unlock()
	if rm == nil {
		return
	}
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if !v.closed && !v.authed {
		rm.fail(v, wire.CodeCaps)
	}
}

// unreserve gives back what reserve counted.
func (s *Server) unreserve(k *sock) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.unreserveLocked(k)
}

func (s *Server) unreserveLocked(k *sock) {
	s.total--
	if s.perIP[k.ip]--; s.perIP[k.ip] <= 0 {
		delete(s.perIP, k.ip)
	}
	src := k.budget.src
	if src.refs--; src.refs == 0 {
		delete(s.shares, k.ip)
	}
	s.authedLocked(k)
}

// authedLocked stops counting k as an unauthenticated uplink.
func (s *Server) authedLocked(k *sock) {
	if !k.unauthCounted {
		return
	}
	k.unauthCounted = false
	q := slices.DeleteFunc(s.unauth[k.nodeID], func(x *sock) bool { return x == k })
	if len(q) == 0 {
		delete(s.unauth, k.nodeID)
	} else {
		s.unauth[k.nodeID] = q
	}
}

func (s *Server) release(k *sock) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.unreserveLocked(k)
	delete(s.socks, k)
	if k.ownerAccountID != "" && s.ownerAccountSocks != nil {
		if acctSet := s.ownerAccountSocks[k.ownerAccountID]; acctSet != nil {
			delete(acctSet, k)
			if len(acctSet) == 0 {
				delete(s.ownerAccountSocks, k.ownerAccountID)
			}
		}
	}
	if k.room.refs--; k.room.refs == 0 && s.rooms[k.nodeID] == k.room {
		delete(s.rooms, k.nodeID)
		acctID := k.room.accountID
		if acctID == "" {
			acctID = nodeBillingKey(k.nodeID)
		}
		s.dropAccountLocked(acctID, k.room, k.room.acct)
		s.releaseQuotaLocked(k.room.quota)
	}
}

// RoomAccount returns the billing account id currently bound to nodeID's room, or "" when offline.
func (s *Server) RoomAccount(nodeID string) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if rm := s.rooms[nodeID]; rm != nil {
		return stripBillingPrefix(rm.accountID)
	}
	return ""
}

func (s *Server) requestOrigin(r *http.Request) string {
	if s.PublicOrigin != "" {
		return s.PublicOrigin
	}
	if r == nil || r.Host == "" {
		return ""
	}
	scheme := "ws"
	if r.TLS != nil {
		scheme = "wss"
	}
	origin, _ := wire.RelayOrigin(scheme + "://" + r.Host)
	return origin
}

func (s *Server) entitlementRequired() bool {
	return s.RequireEntitlement
}

// multiTenantEntitlement reports strict multi-tenant mode (--require-entitlement without a
// single-mesh --entitlement-room), where explicit host/phone scopes are strictly enforced.
func (s *Server) multiTenantEntitlement() bool {
	return s.entitlementRequired() && s.Entitlements != nil && s.Entitlements.ExpectedRoom == ""
}

func (s *Server) entitlementNow() time.Time {
	if s.Entitlements != nil && s.Entitlements.Now != nil {
		return s.Entitlements.Now()
	}
	return s.traffic.clock()
}

func (s *Server) verifyEntitlementToken(r *http.Request, token string) (*Entitlement, error) {
	return s.verifyEntitlementTokenFor(token, s.requestOrigin(r))
}

// verifyEntitlementTokenFor verifies token as presented on a socket whose request origin is origin (the audience an
// aud claim must name).
func (s *Server) verifyEntitlementTokenFor(token, origin string) (*Entitlement, error) {
	if s.Entitlements == nil {
		return nil, ErrEntitlementUntrusted
	}
	var (
		ent *Entitlement
		err error
	)
	if s.Entitlements.Now != nil {
		ent, err = s.Entitlements.Verify(token)
	} else {
		ent, err = s.Entitlements.VerifyAt(token, s.traffic.clock())
	}
	if err != nil {
		return nil, err
	}
	// If the token carries an audience claim and the verifier did not already enforce a fixed
	// ExpectedAudience, bind aud against the relay's origin.
	if ent.Audience != "" && s.Entitlements.ExpectedAudience == "" {
		if origin != "" && ent.Audience != origin {
			return nil, ErrEntitlementAudience
		}
	}
	return ent, nil
}

func (s *Server) verifyClientEntitlement(r *http.Request) (*Entitlement, uint16, string) {
	token := extractEntitlementToken(r)
	if token == "" {
		if s.entitlementRequired() {
			return nil, wire.CodeNotAdmitted, reasonEntitlementRequired
		}
		return nil, 0, ""
	}
	if s.Entitlements == nil {
		return nil, wire.CodeNotAdmitted, "relay entitlement verifier not configured"
	}
	ent, err := s.verifyEntitlementToken(r, token)
	if err != nil {
		if errors.Is(err, ErrEntitlementRevoked) {
			return nil, wire.CodeRelayAuth, "relay entitlement revoked"
		}
		return nil, wire.CodeNotAdmitted, "invalid relay entitlement"
	}
	if ent.Onboarding() {
		return ent, 0, ""
	}
	if !ent.CanRelay() {
		return nil, wire.CodeNotAdmitted, "relay disabled for entitlement"
	}
	if s.multiTenantEntitlement() {
		if !ent.HasClientScope() {
			return nil, wire.CodeRelayAuth, "entitlement scope denied"
		}
	} else if !ent.AllowsScope("relay", "client", "relay:client", "tunnel", "relay:tunnel", "uplink", "relay:uplink", "control", "relay:control") {
		return nil, wire.CodeRelayAuth, "entitlement scope denied"
	}
	return ent, 0, ""
}

func (s *Server) verifyUplinkEntitlement(r *http.Request, nodeID string) (*Entitlement, int, uint16, string) {
	token := extractEntitlementToken(r)
	if token == "" {
		if s.entitlementRequired() {
			return nil, http.StatusForbidden, 0, reasonEntitlementRequired
		}
		return nil, 0, 0, ""
	}
	if s.Entitlements == nil {
		return nil, http.StatusForbidden, 0, "relay entitlement verifier not configured"
	}
	ent, err := s.verifyEntitlementToken(r, token)
	if err != nil {
		if errors.Is(err, ErrEntitlementRevoked) {
			return nil, http.StatusForbidden, 0, "relay entitlement revoked"
		}
		return nil, http.StatusForbidden, 0, "invalid relay entitlement"
	}
	if !ent.CanRelay() {
		return nil, http.StatusForbidden, 0, "relay disabled for entitlement"
	}
	if !s.uplinkScopeOK(ent) {
		if s.multiTenantEntitlement() {
			return nil, 0, wire.CodeRelayAuth, "entitlement uplink scope required"
		}
		return nil, http.StatusForbidden, 0, "entitlement scope denied"
	}
	if ent.NodeID == "" || ent.NodeID != nodeID {
		return nil, http.StatusForbidden, 0, "entitlement node mismatch"
	}
	return ent, 0, 0, ""
}

// uplinkScopeOK reports whether ent's scopes let it hold an uplink.
func (s *Server) uplinkScopeOK(ent *Entitlement) bool {
	if s.multiTenantEntitlement() {
		return ent.HasUplinkScope()
	}
	return ent.AllowsScope("relay", "uplink", "relay:uplink")
}

// RevokeEntitlement records jti in the server's EntitlementVerifier (when configured) and
// immediately closes every active uplink and account-room connection authenticated with jti.
// It returns the number of active connections kicked.
func (s *Server) RevokeEntitlement(jti string, until time.Time) int {
	if jti == "" {
		return 0
	}
	if s.Entitlements != nil {
		s.Entitlements.RevokeJTIAt(jti, until, s.entitlementNow())
	}
	return s.kickEntitlements(func(ent *Entitlement) bool {
		return ent != nil && ent.JTI == jti
	})
}

// RevokeAccountEntitlements revokes accountID in the server's EntitlementVerifier and kicks all
// active uplinks, clients, tunnels and account-room connections authenticated for accountID.
func (s *Server) RevokeAccountEntitlements(accountID string, until time.Time) int {
	return s.RevokeAccountEntitlementsBefore(accountID, s.entitlementNow(), until)
}

// RevokeAccountEntitlementsBefore revokes entitlements for accountID issued at or before revokedAt
// and kicks matching active sockets.
func (s *Server) RevokeAccountEntitlementsBefore(accountID string, revokedAt, until time.Time) int {
	if accountID == "" {
		return 0
	}
	now := s.entitlementNow()
	if revokedAt.IsZero() {
		revokedAt = now
	}
	revokedAt = revokedAt.UTC()
	if s.Entitlements != nil {
		s.Entitlements.RevokeAccountBefore(accountID, revokedAt, until, now)
	}
	return s.kickEntitlements(func(ent *Entitlement) bool {
		if ent == nil || ent.AccountID != accountID {
			return false
		}
		return ent.IssuedAt <= 0 || !time.Unix(ent.IssuedAt, 0).UTC().After(revokedAt)
	})
}

// RevokeNodeEntitlements revokes nodeID in the server's EntitlementVerifier and kicks all active
// uplinks, clients, tunnels and account-room connections authenticated for nodeID.
func (s *Server) RevokeNodeEntitlements(nodeID string, until time.Time) int {
	return s.RevokeNodeEntitlementsBefore(nodeID, s.entitlementNow(), until)
}

// RevokeNodeEntitlementsBefore revokes entitlements for nodeID issued at or before revokedAt
// and kicks matching active sockets.
func (s *Server) RevokeNodeEntitlementsBefore(nodeID string, revokedAt, until time.Time) int {
	if nodeID == "" {
		return 0
	}
	now := s.entitlementNow()
	if revokedAt.IsZero() {
		revokedAt = now
	}
	revokedAt = revokedAt.UTC()
	if s.Entitlements != nil {
		s.Entitlements.RevokeNodeBefore(nodeID, revokedAt, until, now)
	}
	return s.kickEntitlements(func(ent *Entitlement) bool {
		if ent == nil || ent.NodeID != nodeID {
			return false
		}
		return ent.IssuedAt <= 0 || !time.Unix(ent.IssuedAt, 0).UTC().After(revokedAt)
	})
}

func (s *Server) kickEntitlements(match func(*Entitlement) bool) int {
	type target struct {
		k  *sock
		rm *room
	}
	s.mu.Lock()
	var clients, uplinks []target
	for k := range s.socks {
		if k.ent == nil || !match(k.ent) {
			continue
		}
		if k.role == roleNode {
			uplinks = append(uplinks, target{k: k, rm: k.room})
		} else {
			clients = append(clients, target{k: k, rm: k.room})
		}
	}
	s.mu.Unlock()
	kicked := 0
	for _, list := range [][]target{clients, uplinks} {
		for _, t := range list {
			if t.rm == nil {
				continue
			}
			t.rm.mu.Lock()
			// An in-band renewal may have replaced the entitlement the snapshot matched (authrefresh.go): only one that
			// still matches is ended.
			if !t.k.closed && match(t.k.ent) {
				t.rm.fail(t.k, wire.CodeRelayAuth)
				kicked++
			}
			t.rm.mu.Unlock()
		}
	}
	kicked += s.kickAccountRoomEntitlements(match)
	return kicked
}

// Rooms is the number of nodes with open sockets.
func (s *Server) Rooms() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return len(s.rooms)
}

// hostMatches reports whether a request's Host names the public origin.
func (s *Server) hostMatches(host string) bool {
	scheme, _, _ := strings.Cut(s.PublicOrigin, "://")
	o, err := wire.RelayOrigin(scheme + "://" + host)
	return err == nil && o == s.PublicOrigin
}

func (k *sock) roleName() string {
	switch k.role {
	case roleNode:
		return "node"
	case roleTunnel:
		return "tunnel"
	default:
		return "client"
	}
}

func (s *Server) ended(k *sock, code uint16) {
	if f := s.Hooks.OnEnd; f != nil {
		f(k.roleName(), code)
	}
}

// Close aborts every socket. With a traffic log it waits, at most WriteTimeout, for the sessions
// it ends to report their bytes, then writes the totals one last time.
func (s *Server) Close() {
	s.closeOnce.Do(s.close)
}

func (s *Server) close() {
	s.stopRevocation()
	s.mu.Lock()
	s.closing = true
	all := make([]*sock, 0, len(s.socks))
	for k := range s.socks {
		all = append(all, k)
	}
	s.mu.Unlock()
	// Marked before any abort: an uplink's abort ends its sessions too, and the shutdown ended them.
	for _, k := range all {
		if s.TrafficLog != nil {
			if k.role == roleClient {
				k.room.mu.Lock()
				if !k.closed && k.endedBy == "" {
					k.endedBy, k.endCode = "relay", uint16(websocket.StatusGoingAway)
				}
				k.room.mu.Unlock()
			} else if k.role == roleTunnel {
				k.room.mu.Lock()
				for _, st := range k.streams {
					if !st.closed && st.endedBy == "" {
						st.endedBy, st.endCode = "relay", uint16(websocket.StatusGoingAway)
					}
				}
				k.room.mu.Unlock()
			}
		}
	}
	for _, k := range all {
		k.ws.CloseNow()
	}
	s.closeAccountRooms()
	if s.TrafficLog != nil {
		done := make(chan struct{})
		go func() {
			s.handlers.Wait()
			close(done)
		}()
		s.traffic.wait(done, s.Limits.WriteTimeout)
	}
	s.trafficStop()
}

// DropUplink aborts nodeID's uplink socket as a failing network would.
func (s *Server) DropUplink(nodeID string) bool {
	s.mu.Lock()
	rm := s.rooms[nodeID]
	s.mu.Unlock()
	if rm == nil {
		return false
	}
	rm.mu.Lock()
	up := rm.uplink
	rm.mu.Unlock()
	if up == nil {
		return false
	}
	up.ws.CloseNow()
	return true
}

// Online reports whether nodeID has an authenticated uplink.
func (s *Server) Online(nodeID string) bool {
	s.mu.Lock()
	rm := s.rooms[nodeID]
	s.mu.Unlock()
	if rm == nil {
		return false
	}
	rm.mu.Lock()
	defer rm.mu.Unlock()
	return rm.uplink != nil
}

const (
	roleNode = iota + 1
	roleClient
	roleTunnel
)

// sock is one accepted WebSocket (or, when tunnel != nil, one logical stream multiplexed over a
// /v2/tunnel/<nodeId> WebSocket). Fields below the line are guarded by room.mu.
type sock struct {
	srv    *Server
	ws     *websocket.Conn
	room   *room
	nodeID string
	ip     string
	// JWT and owner-lineage bindings (immutable once added to srv.socks).
	jwtJTI         string
	jwtSub         string
	jwtIAT         time.Time
	jwtExpiresAt   time.Time
	ownerAccountID string
	ownerLineageID string
	// Stateless rt-* publisher route token commitment (32-byte digest only; raw preimage is never stored).
	routeTokenHash    [32]byte
	hasRouteTokenHash bool
	// unauthCounted and evicted are guarded by srv.mu.
	unauthCounted bool
	evicted       bool
	role          int
	out           *outq
	budget        *budget

	sent, acked uint64
	closed      bool
	deadline    *time.Timer
	idle        *time.Timer
	entExpiry   *time.Timer
	jwtExpiry   *time.Timer
	// entGen counts the entitlements an uplink ran on (an in-band renewal adds one); an expiry timer acts only for
	// the generation it was armed for. lastAuthRefresh is when the uplink last asked for a renewal. rm.mu guards both.
	entGen          uint64
	lastAuthRefresh time.Time
	// uplink
	authed    bool
	origin    string
	challenge []byte
	ent       *Entitlement
	// tunnel (roleTunnel: active clientSID -> stream map, open rate & rejected-open decay buckets;
	// logical stream: parent tunnel, clientSID, and whether a CLOSE reservation is held on tunnel.out)
	tunnel       *sock
	clientSID    uint32
	streams      map[uint32]*sock
	tunnelHeld   bool
	openBucket   tokenBucket
	rejectBucket tokenBucket
	// client
	sid     uint32
	order   uint64
	pending bool
	// O(1) room index membership flags.
	inPending bool
	inActive  bool
	inMetered bool
	// pendingSent counts the messages the client sent before the node answered.
	pendingSent int
	// sawClientBinary is set on the first binary message, which is the Noise IK frame when it is long enough.
	sawClientBinary bool
	// held is the uplink whose queue holds this client's CLOSE reservation (nil once it is sent);
	// closeWire, on an uplink, is the wire bytes of the CLOSE frames reserved there.
	held      *sock
	closeWire uint64
	upEnd     uint64
	upUnacked uint64
	// Traffic (client): the session's tally and the uplink queue that also holds it, whether the
	// node answered, and when and how the session began and ended.
	tally             *sessionTally
	tallyQ            *outq
	answered          bool
	admitted, endedAt time.Time
	endedBy           string
	endCode           uint16
	// control: the client declared a control session (meter.go), which is never metered;
	// controlOver: it has run past its account's control allowance (counted once).
	control, controlOver bool
}

// room is one node's uplink and its sessions.
type room struct {
	srv    *Server
	nodeID string
	refs   int // guarded by srv.mu
	// accountID is the billing key (canonical accountId when authenticated with an entitlement,
	// else nodeID). Guarded by srv.mu.
	accountID string
	// acct is the account its sessions are charged to; nil when metering is off.
	acct *account
	// quota is the account's post-auth quota bucket; nil when quotas are off.
	quota *quotaAccount

	mu      sync.Mutex
	uplink  *sock
	clients map[uint32]*sock
	// pendingOverCap records an account that hit its cap during handle, so sibling rooms are
	// closed inline right after rm.mu is released (avoiding lock inversion or goroutine spawns).
	pendingOverCap *account
	// O(1) secondary indices maintained with clients so hot paths never scan all sessions.
	activeCount    int
	pendingClients map[uint32]*sock
	meteredClients map[uint32]*sock
	tunnels        map[*sock]struct{}
	// sid is the last session id this room handed out. The room outlives its uplink only while
	// clients remain, so a node never sees ids from before its uplink connection's room.
	sid   uint32
	order uint64
}

// addPending inserts a newly admitted pending client session into clients and O(1) indices. rm.mu held.
func (rm *room) addPending(c *sock) {
	c.pending = true
	rm.clients[c.sid] = c
	if rm.pendingClients == nil {
		rm.pendingClients = map[uint32]*sock{}
	}
	rm.pendingClients[c.sid] = c
	c.inPending = true
	if !c.control {
		if rm.meteredClients == nil {
			rm.meteredClients = map[uint32]*sock{}
		}
		rm.meteredClients[c.sid] = c
		c.inMetered = true
	}
}

// promoteClient transitions a pending client session to active in O(1) time. rm.mu held.
func (rm *room) promoteClient(c *sock) {
	if c.inPending {
		delete(rm.pendingClients, c.sid)
		c.inPending = false
	}
	c.pending = false
	c.answered = true
	if !c.inActive {
		rm.activeCount++
		c.inActive = true
	}
	if c.deadline != nil {
		c.deadline.Stop()
	}
}

// removeClient deletes a client session from clients and all O(1) secondary indices. rm.mu held.
func (rm *room) removeClient(c *sock) {
	if rm.clients[c.sid] == c {
		delete(rm.clients, c.sid)
	}
	if c.inPending {
		delete(rm.pendingClients, c.sid)
		c.inPending = false
	}
	if c.inActive {
		rm.activeCount--
		c.inActive = false
	}
	if c.inMetered {
		delete(rm.meteredClients, c.sid)
		c.inMetered = false
	}
}

func (rm *room) afterPending(c *sock) *time.Timer {
	return time.AfterFunc(rm.srv.Limits.PendingTimeout, func() {
		rm.mu.Lock()
		defer rm.mu.Unlock()
		if !c.closed && c.pending {
			rm.endSession(c, wire.CodeTimeout)
		}
	})
}

// nextSid hands out the next session id that is not 0 and not live in this room; past
// 0xffffffff it wraps to 1. Called with rm.mu held.
func (rm *room) nextSid() uint32 {
	for {
		if rm.sid++; rm.sid == 0 {
			continue
		}
		if _, live := rm.clients[rm.sid]; !live {
			return rm.sid
		}
	}
}

func (rm *room) armIdle(k *sock) {
	k.idle = time.AfterFunc(rm.srv.Limits.IdleTimeout, func() {
		rm.mu.Lock()
		defer rm.mu.Unlock()
		if !k.closed {
			rm.fail(k, wire.CodeTimeout)
		}
	})
}

func (rm *room) armJWTExpiry(k *sock) {
	if k.jwtExpiresAt.IsZero() {
		return
	}
	remaining := k.jwtExpiresAt.Sub(rm.srv.clockNow())
	if remaining < 0 {
		remaining = 0
	}
	k.jwtExpiry = time.AfterFunc(remaining, func() {
		rm.mu.Lock()
		defer rm.mu.Unlock()
		if !k.closed {
			rm.fail(k, CodeRevoked)
		}
	})
}

func (rm *room) acceptUplink(k *sock, origin string) {
	challenge := make([]byte, challengeLen)
	rand.Read(challenge)
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if k.closed {
		return
	}
	k.origin, k.challenge = origin, challenge
	k.sent = challengeLen
	k.out.binary(challenge)
	k.deadline = time.AfterFunc(rm.srv.Limits.AuthTimeout, func() {
		rm.mu.Lock()
		defer rm.mu.Unlock()
		if !k.closed && !k.authed {
			rm.fail(k, wire.CodeRelayAuth)
		}
	})
	rm.armIdle(k)
	rm.armJWTExpiry(k)
}

// checkClientAccount enforces tenant isolation between an authenticated client/tunnel and the
// target room's uplink account. Returns 4404 (CodeOffline) on cross-tenant mismatch so foreign
// online nodes are indistinguishable from offline nodes (zero presence oracle). rm.mu held.
func (rm *room) checkClientAccount(k *sock) bool {
	if !rm.srv.entitlementRequired() && !k.ent.Onboarding() && (k.ent == nil || rm.uplink == nil || rm.uplink.ent == nil) {
		return true
	}
	if rm.uplink == nil || rm.uplink.ent == nil || k.ent == nil || k.ent.AccountID != rm.uplink.ent.AccountID {
		k.closed = true
		rm.srv.ended(k, wire.CodeOffline)
		k.out.close(wire.CodeOffline)
		return false
	}
	return true
}

// armEntitlementExpiry schedules a live 4403 close when k.ent expires (or closes immediately if
// already expired). rm.mu held.
func (rm *room) armEntitlementExpiry(k *sock) bool {
	if k.ent == nil || k.ent.ExpiresAt <= 0 {
		return true
	}
	skew := DefaultEntitlementSkew
	if rm.srv.Entitlements != nil {
		skew = rm.srv.Entitlements.skew()
	}
	rem := time.Unix(k.ent.ExpiresAt, 0).Add(skew).Sub(rm.srv.entitlementNow())
	if rem <= 0 {
		rm.fail(k, wire.CodeRelayAuth)
		return false
	}
	gen := k.entGen
	k.entExpiry = time.AfterFunc(rem, func() {
		rm.mu.Lock()
		defer rm.mu.Unlock()
		// A renewal that replaced the entitlement meanwhile armed its own timer: this one may have fired already.
		if !k.closed && k.entGen == gen {
			rm.fail(k, wire.CodeRelayAuth)
		}
	})
	return true
}

// acceptClient opens a session, or closes the socket 4404 at once when the node is offline.
func (rm *room) acceptClient(k *sock) bool {
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if k.closed {
		return false
	}
	if rm.uplink == nil {
		k.closed = true
		rm.srv.ended(k, wire.CodeOffline)
		k.out.close(wire.CodeOffline)
		return false
	}
	if !rm.checkClientAccount(k) {
		return false
	}
	if k.ent != nil && k.ent.ExpiresAt > 0 {
		skew := DefaultEntitlementSkew
		if rm.srv.Entitlements != nil {
			skew = rm.srv.Entitlements.skew()
		}
		if time.Unix(k.ent.ExpiresAt, 0).Add(skew).Sub(rm.srv.entitlementNow()) <= 0 {
			k.closed = true
			rm.srv.ended(k, wire.CodeRelayAuth)
			k.out.close(wire.CodeRelayAuth)
			return false
		}
	}
	// An account past its cap admits no metered session; control sessions still open.
	if ok, code := rm.admit(k.control); !ok {
		k.closed = true
		rm.srv.ended(k, code)
		k.out.close(code)
		return false
	}
	// Admission pays: the session's OPEN and its CLOSE are reserved on the uplink's queue now, so
	// a CLOSE always fits and control frames never end an uplink. A node that cannot take more
	// refuses the new client 4429 and queues nothing.
	up := rm.uplink
	if up.sent-up.acked+up.closeWire+sessionFrameWire > SocketWindow+RelayHeadroom || !up.out.reserve(2*sessionFrameCost) {
		k.closed = true
		rm.srv.ended(k, wire.CodeCaps)
		k.out.close(wire.CodeCaps)
		return false
	}
	k.held = up
	up.closeWire += closeFrameWire
	k.sid = rm.nextSid()
	k.admitted = rm.srv.traffic.clock()
	rm.srv.trafficStart()
	rm.srv.trackSession(k, up)
	rm.order++
	k.order = rm.order
	rm.makePendingRoom(k.ip)
	rm.addPending(k)
	k.deadline = rm.afterPending(k)
	rm.armIdle(k)
	rm.armJWTExpiry(k)
	open := wire.Frame{Type: wire.FrameOpen, SID: k.sid}.Encode()
	up.out.pushReserved(open, sessionFrameCost)
	up.sent += uint64(len(open))
	if !rm.armEntitlementExpiry(k) {
		return false
	}
	return true
}

// Wire bytes of a session's OPEN and CLOSE frames toward the uplink.
const (
	closeFrameWire   = wire.HeaderLen + 2
	sessionFrameWire = wire.HeaderLen + closeFrameWire
)

// makePendingRoom makes room for a pending session from ip: past PendingMax per node, the oldest
// pending session of the address holding the most ends 4429 (ip's own on a tie), so one address
// opening many sessions cannot displace another's, while one machine may still open several at
// once (an SSH client or several forwarded connections).
// Scans only rm.pendingClients (size <= PendingMax), never active sessions in rm.clients.
func (rm *room) makePendingRoom(ip string) {
	rm.makePendingRoomFor(ip, nil)
}

// makePendingRoomFor enforces maxPendingPerNode and returns how many evicted pending streams belonged to
// callerTunnel (0 when callerTunnel is nil).
func (rm *room) makePendingRoomFor(ip string, callerTunnel *sock) int {
	evictedOwn := 0
	pendingCap := rm.srv.maxPendingPerNode()
	for len(rm.pendingClients) >= pendingCap {
		bySource := make(map[string][]*sock, len(rm.pendingClients))
		for _, c := range rm.pendingClients {
			bySource[c.ip] = append(bySource[c.ip], c)
		}
		victims := bySource[ip]
		for _, list := range bySource {
			if len(list) > len(victims) {
				victims = list
			}
		}
		oldest := victims[0]
		for _, c := range victims {
			if c.order < oldest.order {
				oldest = c
			}
		}
		if callerTunnel != nil && oldest.tunnel == callerTunnel {
			evictedOwn++
		}
		rm.endSession(oldest, wire.CodeCaps)
	}
	return evictedOwn
}

func (k *sock) readLoop() {
	ctx := context.Background()
	for {
		typ, rd, err := k.ws.Reader(ctx)
		if err != nil {
			k.room.peerGone(k, closeCode(err))
			return
		}
		// Until it authenticates an uplink may send only its 96-byte answer. Only this goroutine
		// sets authed, so reading it here needs no lock.
		limit := int64(MessageMax)
		preAuth := k.role == roleNode && !k.authed
		if preAuth {
			limit = answerLen
		}
		data, err := readMessage(io.LimitReader(rd, limit+1), int(limit), k.budget)
		if errors.Is(err, errOverBudget) {
			k.room.mu.Lock()
			if !k.closed {
				k.room.fail(k, wire.CodeTimeout)
			}
			k.room.mu.Unlock()
			return
		}
		if err != nil {
			k.room.peerGone(k, closeCode(err))
			return
		}
		stop := k.handle(typ, data, preAuth)
		k.budget.countRead(-readCharge(cap(data)))
		if stop {
			return
		}
	}
}

// handle passes one message to the room; it reports whether the socket is done.
func (k *sock) handle(typ websocket.MessageType, data []byte, preAuth bool) bool {
	if f := k.srv.Hooks.OnMessage; f != nil {
		f(k.nodeID, k.roleName(), typ == websocket.MessageText)
	}
	rm := k.room
	rm.mu.Lock()
	var overAcct *account
	done := func() bool {
		defer func() {
			overAcct = rm.pendingOverCap
			rm.pendingOverCap = nil
			rm.mu.Unlock()
		}()
		if f := k.srv.Hooks.OnRead; f != nil {
			k.reportRead(f, typ, data)
		}
		if k.closed {
			return true
		}
		if preAuth && len(data) > answerLen {
			rm.fail(k, wire.CodeRelayAuth)
			return true
		}
		if len(data) > MessageMax {
			rm.fail(k, CodeTooBig)
			return true
		}
		if typ == websocket.MessageText {
			rm.onText(k, string(data))
		} else if k.role == roleClient {
			rm.onClientData(k, data)
		} else if k.role == roleTunnel {
			rm.onTunnelFrame(k, data)
		} else if !k.authed {
			rm.authenticate(k, data)
		} else {
			rm.onUplinkFrame(k, data)
		}
		return false
	}()
	if overAcct != nil {
		k.srv.overCapSiblings(overAcct, rm)
	}
	return done
}

func closeCode(err error) uint16 {
	if c := websocket.CloseStatus(err); c != -1 {
		return uint16(c)
	}
	return 1006
}

func (rm *room) authenticate(k *sock, answer []byte) {
	ok := len(answer) == answerLen && ident.NodeID(answer[:32]) == k.nodeID &&
		ed25519.Verify(answer[:32], wire.ChallengeMessage(k.origin, k.nodeID, k.challenge), answer[32:])
	if !ok {
		rm.fail(k, wire.CodeRelayAuth)
		return
	}
	if k.ent != nil && rm.srv.Entitlements != nil && rm.srv.Entitlements.isRevokedAt(k.ent, rm.srv.entitlementNow()) {
		rm.fail(k, wire.CodeRelayAuth)
		return
	}
	if !rm.armEntitlementExpiry(k) {
		return
	}
	// Stage 2 atomic route preimage guard under rm.mu: prevents a concurrent handshake race from
	// evicting a live publisher that bound an rt-* route token hash.
	if old := rm.uplink; old != nil && old.hasRouteTokenHash {
		if !k.hasRouteTokenHash || !EqualRouteTokenDigest(k.routeTokenHash, old.routeTokenHash) {
			rm.fail(k, wire.CodeRelayAuth)
			return
		}
	}
	if old := rm.uplink; old != nil {
		rm.dropUplink(old, wire.CodeReplaced)
	}
	k.authed, k.challenge = true, nil
	k.deadline.Stop()
	rm.srv.mu.Lock()
	rm.srv.authedLocked(k)
	rm.srv.bindRoomAccountLocked(rm, k.ent)
	rm.srv.bindRoomQuotaLocked(rm, k.ent)
	rm.srv.mu.Unlock()
	rm.uplink = k
	if f := rm.srv.Hooks.OnUplink; f != nil {
		f(rm.nodeID)
	}
	if rm.srv.authRefreshOffered(k) {
		k.out.text(AuthRefreshCap)
	}
}

func (rm *room) onText(k *sock, text string) {
	if text == "ping" {
		k.idle.Reset(rm.srv.Limits.IdleTimeout)
		k.out.text("pong")
		return
	}
	if strings.HasPrefix(text, authRefreshPrefix) && k.role == roleNode && k.authed && rm.srv.authRefreshOffered(k) {
		rm.renewUplinkAuth(k, text)
		return
	}
	if !strings.HasPrefix(text, "a:") {
		rm.fail(k, CodeUnsupported)
		return
	}
	n, ok := wire.ParseAck(text)
	if !ok || n < k.acked || n > k.sent {
		if f := rm.srv.Hooks.OnBadAck; f != nil {
			f()
		}
		rm.fail(k, wire.CodeRelayProtocol)
		return
	}
	k.acked = n
	if k.role == roleNode {
		if f := rm.srv.Hooks.OnAck; f != nil {
			f(rm.nodeID, n)
		}
	}
}

func (rm *room) onUplinkFrame(k *sock, b []byte) {
	f, err := wire.DecodeFrame(b)
	if err == nil && f.Type == wire.FrameData {
		if c := rm.clients[f.SID]; c != nil {
			rm.toClient(c, f.Payload)
		}
		return
	}
	if err != nil || f.Type != wire.FrameClose {
		rm.dropUplink(k, wire.CodeRelayProtocol)
		return
	}
	if c := rm.clients[f.SID]; c != nil {
		rm.closeAs(c, sendable(f.CloseCode()), "node")
		// The node closed it, so no CLOSE goes back: give the reservation back.
		if c.held == k {
			c.held = nil
			k.out.unreserve(sessionFrameCost)
			k.closeWire -= closeFrameWire
		}
	}
}

func (rm *room) toClient(c *sock, payload []byte) {
	if c.pending {
		if rm.activeCount >= rm.srv.maxActivePerNode() {
			rm.endSession(c, wire.CodeCaps)
			return
		}
		// Charge post-auth session quota on active promotion (when the node answers), never on
		// anonymous pending OPENs, so unaccepted callers cannot exhaust a node's session quota.
		if !rm.allowQuotaSession() {
			rm.endSession(c, wire.CodeCaps)
			return
		}
		rm.promoteClient(c)
	}
	if !rm.allowQuotaFrame(len(payload)) {
		rm.endSession(c, wire.CodeCaps)
		return
	}
	if c.tunnel != nil {
		t := c.tunnel
		wireLen := uint64(wire.HeaderLen + len(payload))
		if t.sent-t.acked+wireLen > SocketWindow {
			rm.endSession(c, wire.CodeTimeout)
			return
		}
		if !rm.mayForward(c, len(payload)) {
			return
		}
		var reached bool
		if !t.out.offerTunnelFrameWith(c.clientSID, c.sid, payload, func() {
			reached = rm.chargeForwarded(c, len(payload), false)
		}) {
			rm.endSession(c, wire.CodeTimeout)
			return
		}
		t.sent += wireLen
		if reached {
			rm.finishOverCap()
		}
		return
	}
	if c.sent-c.acked+uint64(len(payload)) > SocketWindow {
		rm.endSession(c, wire.CodeTimeout)
		return
	}
	if !rm.mayForward(c, len(payload)) {
		return
	}
	// A full budget or source share ends the session whose client is not reading: its queue holds
	// the memory.
	var reached bool
	if !c.out.offerWith(payload, 0, func() {
		reached = rm.chargeForwarded(c, len(payload), false)
	}) {
		rm.endSession(c, wire.CodeTimeout)
		return
	}
	c.sent += uint64(len(payload))
	if reached {
		rm.finishOverCap()
	}
}

// heavyFairShare returns the uplink window or queue fair-share limit for a session whose own
// unacknowledged or queued bytes exceed LightSession, given the count of other sessions in the room.
// When LightSession*others >= SocketWindow-LightSession it clamps to LightSession so the limit never
// drops below LightSession or underflows uint64.
func heavyFairShare(others int) int {
	others = max(1, others)
	if others >= (SocketWindow-LightSession)/LightSession {
		return LightSession
	}
	return SocketWindow - LightSession*others
}

func (rm *room) onClientData(c *sock, payload []byte) {
	if c.role == roleClient && !c.sawClientBinary {
		c.sawClientBinary = true
		if len(payload) >= 33 && noiseSessionKind(payload[0]) && !ident.ValidX25519Public(payload[1:33]) {
			rm.endSession(c, closePolicyViolation)
			return
		}
	}
	up := rm.uplink
	if up == nil {
		rm.closeAs(c, wire.CodeOffline, "uplink")
		return
	}
	frameLen := wire.HeaderLen + len(payload)
	if up.acked >= c.upEnd {
		c.upUnacked = 0
	}
	mine := c.upUnacked + uint64(frameLen)
	others := max(1, len(rm.clients)-1)
	limit := uint64(SocketWindow)
	if mine > LightSession {
		limit = uint64(heavyFairShare(others))
	}
	// The same fair share applies to what the uplink's queue holds, where each frame also costs
	// itemOverhead: a flood of empty frames ends its own session before the queue overflows.
	cost := allocSize(frameLen) + itemOverhead
	qMine, qTotal := up.out.queued(c.sid)
	qLimit := SocketWindow
	if qMine+cost > LightSession {
		qLimit = heavyFairShare(others)
	}
	// Until the node answers, a client may send one message of at most 4096 bytes, its first
	// (contract "Sessions"): the eight pending sessions a node may have hold little of its share.
	if c.pending {
		if c.pendingSent++; c.pendingSent > 1 || len(payload) > FirstMessageMax {
			rm.endSession(c, wire.CodeTimeout)
			return
		}
	}
	// The node has answered, so the session's bytes count from here on (post-auth quotas & metering).
	if !c.pending {
		if !rm.allowQuotaFrame(len(payload)) {
			rm.endSession(c, wire.CodeCaps)
			return
		}
		if !rm.mayForward(c, len(payload)) {
			return
		}
	}
	// Data toward an uplink never ends another queue: when it does not fit, only its session ends.
	var reached bool
	var beforePush func()
	if !c.pending {
		beforePush = func() {
			reached = rm.chargeForwarded(c, len(payload), true)
		}
	}
	if up.sent-up.acked+uint64(frameLen) > limit || qTotal+cost > qLimit || !up.out.offerFrameWith(c.sid, payload, beforePush) {
		rm.endSession(c, wire.CodeTimeout)
		return
	}
	up.sent += uint64(frameLen)
	c.upEnd = up.sent
	c.upUnacked = mine
	if reached {
		rm.finishOverCap()
	}
}

// sendClose tells the node a client session ended, from the reservation made when it was
// admitted, so it always fits.
func (rm *room) sendClose(c *sock, code uint16) {
	up := c.held
	c.held = nil
	if up == nil || up != rm.uplink {
		return
	}
	f := wire.CloseFrame(c.sid, code).Encode()
	up.out.pushReserved(f, sessionFrameCost)
	up.sent += uint64(len(f))
	up.closeWire -= closeFrameWire
}

// endSession closes a client with code and tells the node.
func (rm *room) endSession(c *sock, code uint16) {
	rm.closeSock(c, code)
	if rm.uplink != nil {
		rm.sendClose(c, code)
	}
}

func (rm *room) dropUplink(k *sock, code uint16) {
	current := rm.uplink == k
	rm.closeSock(k, code)
	if !current {
		return
	}
	rm.uplink = nil
	for t := range rm.tunnels {
		rm.closeTunnel(t, wire.CodeOffline, "uplink", false)
	}
	for _, c := range rm.clients {
		rm.closeAs(c, wire.CodeOffline, "uplink")
	}
}

func (rm *room) fail(k *sock, code uint16) {
	switch k.role {
	case roleNode:
		rm.dropUplink(k, code)
	case roleTunnel:
		rm.closeTunnel(k, code, "relay", true)
	default:
		rm.endSession(k, code)
	}
}

func (rm *room) closeSock(k *sock, code uint16) {
	if k.tunnel != nil {
		rm.closeTunnelStream(k, code, true)
		return
	}
	if k.role == roleTunnel {
		rm.closeTunnel(k, code, "relay", rm.uplink != nil)
		return
	}
	if k.closed {
		return
	}
	k.closed = true
	if k.deadline != nil {
		k.deadline.Stop()
	}
	if k.idle != nil {
		k.idle.Stop()
	}
	if k.entExpiry != nil {
		k.entExpiry.Stop()
	}
	if k.jwtExpiry != nil {
		k.jwtExpiry.Stop()
	}
	if k.role == roleClient {
		rm.removeClient(k)
		k.endedAt = rm.srv.traffic.clock()
		if k.endedBy == "" {
			k.endedBy, k.endCode = "relay", code
		}
		if q := k.tallyQ; q != nil {
			k.tallyQ = nil
			q.endSession(k.sid)
		}
	}
	rm.srv.ended(k, code)
	k.out.close(code)
}

// closeAs closes a client socket, recording who ended the session ("client", "node" or "uplink").
func (rm *room) closeAs(k *sock, code uint16, by string) {
	if !k.closed && k.endedBy == "" {
		k.endedBy, k.endCode = by, code
	}
	rm.closeSock(k, code)
}

func (rm *room) peerGone(k *sock, code uint16) {
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if k.closed {
		return
	}
	if k.role == roleNode {
		rm.dropUplink(k, wire.CodeOffline)
		return
	}
	if k.role == roleTunnel {
		upCode := code
		if upCode < 1000 || upCode > 4999 {
			upCode = 1000
		}
		rm.closeTunnelWithUplinkCode(k, sendable(code), upCode, "client", true)
		return
	}
	// The line keeps the client's own code (1006 for an abort), not the one a close frame may carry.
	if k.endedBy == "" {
		k.endedBy, k.endCode = "client", code
	}
	rm.closeSock(k, sendable(code))
	if code < 1000 || code > 4999 {
		code = 1000
	}
	if rm.uplink != nil {
		rm.sendClose(k, code)
	}
}

// sendable is a code a close frame may carry.
func sendable(code uint16) uint16 {
	if code == 1000 || code >= 3000 && code <= 4999 {
		return code
	}
	return 1000
}

// reportRead tells OnRead about one message k sent; the caller holds k's room lock (a client's sid is set under it).
func (k *sock) reportRead(f func(nodeID, role string, text bool, n int, sid uint32, kind string), typ websocket.MessageType, data []byte) {
	text := typ == websocket.MessageText
	if k.role == roleClient {
		kind := "data"
		if text {
			kind = "text"
		}
		f(k.nodeID, "client", text, len(data), k.sid, kind)
		return
	}
	var sid uint32
	kind := "text"
	switch {
	case text:
	case k.role == roleNode && !k.authed:
		kind = "auth"
	case len(data) < wire.HeaderLen:
		kind = "frame"
	default:
		sid = binary.LittleEndian.Uint32(data[1:wire.HeaderLen])
		switch data[0] {
		case wire.FrameOpen:
			kind = "open"
		case wire.FrameData:
			kind = "data"
		case wire.FrameClose:
			kind = "close"
		default:
			kind = "frame" + strconv.Itoa(int(data[0]))
		}
	}
	f(k.nodeID, k.roleName(), text, len(data), sid, kind)
}
