// Package mobile is Pen 2's phone client, built with gomobile into an iOS xcframework and an Android aar:
// a phone pairs with a node's service from the service invite it scanned, dials that service as a listed client,
// subscribes to its account room's encrypted presence stream, registers push devices / silent badge syncs,
// and optionally buffers encrypted sleep-ingress envelopes with a P-256 keypair.
// Every exported signature uses only types gomobile binds (string, []byte, int, int64, bool, error,
// interfaces using only gomobile types, and pointers to this package's structs), with zero desktop-only or cgo deps.
package mobile

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"net/url"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Identity is the phone's key pair: an Ed25519 signing key and an X25519 Noise key. Keep Secret in the platform's
// keychain; the Noise key is what a node lists for this phone.
type Identity struct{ id *ident.Identity }

// NewIdentity makes a fresh key pair.
func NewIdentity() (*Identity, error) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		return nil, err
	}
	return &Identity{id}, nil
}

// IdentityFromSecret restores a key pair from Secret's 64 bytes.
func IdentityFromSecret(secret []byte) (*Identity, error) {
	if len(secret) != 64 {
		return nil, errors.New("mobile: an identity secret is 64 bytes")
	}
	id, err := ident.FromSeeds(secret[:32], secret[32:])
	if err != nil {
		return nil, err
	}
	return &Identity{id}, nil
}

// Secret is the signing seed followed by the Noise private key, 64 bytes.
func (i *Identity) Secret() []byte {
	return append(append([]byte{}, i.id.SignPriv.Seed()...), i.id.NoisePriv...)
}

// IdentityFromNoiseKey builds a phone identity from a 32-byte X25519 private key alone, for a client that already keeps
// one (GOAT 1's pairingFlow stores just that key). A phone is known to a node only by its Noise key: Pair and Dial
// never use the signing half, so it is derived from the Noise key and the same key always gives the same identity.
func IdentityFromNoiseKey(noisePriv []byte) (*Identity, error) {
	if len(noisePriv) != 32 {
		return nil, errors.New("mobile: a Noise private key is 32 bytes")
	}
	h := sha256.New()
	h.Write([]byte("goat2-pen mobile signing seed v1\x00"))
	h.Write(noisePriv)
	id, err := ident.FromSeeds(h.Sum(nil), noisePriv)
	if err != nil {
		return nil, err
	}
	return &Identity{id}, nil
}

// NoisePub is the phone's Noise public key, base64url without padding: the key a node lists for it.
func (i *Identity) NoisePub() string { return ident.B64.EncodeToString(i.id.NoisePub) }

// SignPub is the phone's Ed25519 signing public key, base64url without padding.
func (i *Identity) SignPub() string { return ident.B64.EncodeToString(i.id.SignPub) }

// AllowedRelays is the relays this build's channel may dial (pen/internal/relays), one URL per line: the compiled list a
// pairing QR check accepts relays from (GOAT 1's decodePairQr compiledRelays).
func AllowedRelays() string { return strings.Join(relays.List(), "\n") }

// fallbackRelays is the relays a dial tries when every relay it saved for a node failed without the node's answer:
// this build's allowlist (AllowedRelays). A variable so tests can name their own relays.
var fallbackRelays = relays.List

// Channel is the channel this build was linked for: "" for release, "dev" for GOAT 2 (Dev). The Go linker ignores
// -X for a symbol that does not exist, so a Dev bind checks this after binding instead of trusting its flag.
func Channel() string { return state.Channel }

const maxDirectCandidates = 16

var (
	// Shared overlay / CGNAT IPv4 (RFC 6598) and overlay IPv6 ULA prefixes.
	overlayV4 = netip.MustParsePrefix("100.64.0.0/10")
	overlayV6 = netip.MustParsePrefix("fd7a:115c:a1e0::/48")
	// allowLoopbackDirect lets tests exercise direct path racing on loopback.
	allowLoopbackDirect atomic.Bool
	// afterHandshakeHook, when non-nil (tests only), runs after InitiateHandshake before Confirm.
	afterHandshakeHook atomic.Pointer[func(relay.Conn)]
)

// Node is the node a phone talks to: its id, its Noise public key (base64url), its optional direct
// LAN/overlay listener candidates, and its relays.
type Node struct {
	nodeID   string
	noisePub []byte
	relays   []string

	mu     sync.RWMutex
	direct []string
	// names are MagicDNS `<name>:<port>` hints (magicnames.go), resolved per dial, never raced as names.
	names []string
}

// NewNode describes a node; relays holds one relay URL per line.
func NewNode(nodeID, noisePub, relays string) (*Node, error) {
	if !ident.ValidNodeID(nodeID) {
		return nil, fmt.Errorf("mobile: bad node id %q", nodeID)
	}
	key, err := ident.DecodeKey(noisePub)
	if err != nil {
		return nil, fmt.Errorf("mobile: bad noise key: %v", err)
	}
	urls := parseLines(relays)
	if len(urls) == 0 {
		return nil, errors.New("mobile: a node needs at least one relay")
	}
	return &Node{nodeID: nodeID, noisePub: key, relays: urls}, nil
}

// NewNodeWithDirect describes a node with newline-separated direct LAN/overlay candidates
// ("host:port", "[ipv6]:port", "ws://host:port", or "wss://host:port") and newline-separated relay
// URLs. At least one direct candidate or relay URL is required. Direct candidates are raced with a
// short head start ahead of metered relays.
func NewNodeWithDirect(nodeID, noisePub, directAddrs, relays string) (*Node, error) {
	if !ident.ValidNodeID(nodeID) {
		return nil, fmt.Errorf("mobile: bad node id %q", nodeID)
	}
	key, err := ident.DecodeKey(noisePub)
	if err != nil {
		return nil, fmt.Errorf("mobile: bad noise key: %v", err)
	}
	direct, err := parseDirectAddrs(directAddrs)
	if err != nil {
		return nil, err
	}
	urls := parseLines(relays)
	if len(direct) == 0 && len(urls) == 0 {
		return nil, errors.New("mobile: a node needs at least one direct address or relay")
	}
	return &Node{nodeID: nodeID, noisePub: key, relays: urls, direct: direct}, nil
}

func parseLines(raw string) []string {
	var out []string
	for _, u := range strings.Split(raw, "\n") {
		if u = strings.TrimSpace(u); u != "" {
			out = append(out, u)
		}
	}
	return out
}

// NodeFromHints describes a node with its relays (newline-separated) and newline-separated direct candidates that are
// hints, such as addresses the phone found by LAN discovery or read from a pairing QR: a hint that is not a dialable
// LAN/overlay endpoint (see NewNodeWithDirect) is dropped instead of failing the node, so a bad hint never costs the
// relays. The node needs a relay or at least one usable hint: a machine paired from a pairing QR version 2 without a
// relay (CONTRACT v1.7 "Pairing QR") has only its addresses. Every candidate still has to complete the Noise handshake
// with noisePub.
//
// It is not named NewNode...: gomobile binds a New<Type> function as a Java constructor of Type, and this one's
// signature would collide with NewNodeWithDirect's.
func NodeFromHints(nodeID, noisePub, directHints, relays string) (*Node, error) {
	if !ident.ValidNodeID(nodeID) {
		return nil, fmt.Errorf("mobile: bad node id %q", nodeID)
	}
	key, err := ident.DecodeKey(noisePub)
	if err != nil {
		return nil, fmt.Errorf("mobile: bad noise key: %v", err)
	}
	n := &Node{nodeID: nodeID, noisePub: key, relays: parseLines(relays)}
	seen := map[string]bool{}
	for _, line := range parseLines(directHints) {
		if name, ok := parseNameCandidate(line); ok {
			if !seen[name] && len(n.names) < maxNodeNames {
				seen[name] = true
				n.names = append(n.names, name)
			}
			continue
		}
		canon, err := parseDirectCandidate(line)
		if err != nil || seen[canon] || len(n.direct) >= maxDirectCandidates {
			continue
		}
		seen[canon] = true
		n.direct = append(n.direct, canon)
	}
	if len(n.relays) == 0 && len(n.direct) == 0 && len(n.names) == 0 {
		return nil, errors.New("mobile: a node needs at least one relay or one dialable direct address")
	}
	return n, nil
}

func isDialableDirectIP(ip netip.Addr) bool {
	if ip.IsLoopback() {
		return allowLoopbackDirect.Load()
	}
	if ip.IsUnspecified() || ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() ||
		ip.IsInterfaceLocalMulticast() || ip.IsMulticast() {
		return false
	}
	// Strictly allow private LAN (RFC 1918 and IPv6 ULA fc00::/7, including fd7a:115c:a1e0::/48)
	// and shared CGNAT overlay (100.64.0.0/10); reject public unicast direct candidates.
	return ip.IsPrivate() || overlayV4.Contains(ip) || overlayV6.Contains(ip)
}

func parseDirectCandidate(raw string) (string, error) {
	scheme := "ws"
	hostPort := raw
	if strings.Contains(raw, "://") {
		u, err := url.Parse(raw)
		if err != nil {
			return "", fmt.Errorf("mobile: bad direct address %q: %v", raw, err)
		}
		switch strings.ToLower(u.Scheme) {
		case "ws", "wss":
			scheme = strings.ToLower(u.Scheme)
		default:
			return "", fmt.Errorf("mobile: unsupported direct address scheme %q", u.Scheme)
		}
		if u.User != nil || u.Path != "" || u.RawQuery != "" || u.Fragment != "" {
			return "", fmt.Errorf("mobile: direct address %q must be scheme://host:port only", raw)
		}
		hostPort = u.Host
	}
	ap, err := netip.ParseAddrPort(hostPort)
	if err != nil || ap.Port() == 0 {
		return "", fmt.Errorf("mobile: bad direct address %q", raw)
	}
	if ap.Addr().Zone() != "" {
		return "", fmt.Errorf("mobile: direct address %q must not include a zone", raw)
	}
	ip := ap.Addr().Unmap()
	if !isDialableDirectIP(ip) {
		return "", fmt.Errorf("mobile: direct address %q is not a dialable unicast endpoint", raw)
	}
	return scheme + "://" + netip.AddrPortFrom(ip, ap.Port()).String(), nil
}

func parseDirectAddrs(raw string) ([]string, error) {
	seen := map[string]bool{}
	var out []string
	for _, line := range strings.Split(raw, "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		canon, err := parseDirectCandidate(line)
		if err != nil {
			return nil, err
		}
		if !seen[canon] {
			seen[canon] = true
			if len(out) < maxDirectCandidates {
				out = append(out, canon)
			}
		}
	}
	return out, nil
}

// SetDirectAddrs validates and replaces the node's direct LAN/overlay candidate endpoints.
func (n *Node) SetDirectAddrs(directAddrs string) error {
	direct, err := parseDirectAddrs(directAddrs)
	if err != nil {
		return err
	}
	n.mu.Lock()
	defer n.mu.Unlock()
	if len(direct) == 0 && len(n.relays) == 0 {
		return errors.New("mobile: cannot clear direct addresses when no relays are configured")
	}
	n.direct = direct
	return nil
}

// DirectAddrs returns the node's canonical direct candidate URLs, one per line.
func (n *Node) DirectAddrs() string {
	n.mu.RLock()
	defer n.mu.RUnlock()
	return strings.Join(n.direct, "\n")
}

// Relays returns the relay URLs a dial to the node races, one per line, in race order.
func (n *Node) Relays() string {
	n.mu.RLock()
	defer n.mu.RUnlock()
	return strings.Join(n.relays, "\n")
}

func (n *Node) paths() (direct, relayURLs []string) {
	n.mu.RLock()
	if len(n.direct) > 0 {
		direct = append([]string(nil), n.direct...)
	}
	if len(n.relays) > 0 {
		relayURLs = append([]string(nil), n.relays...)
	}
	n.mu.RUnlock()
	return direct, relayURLs
}

// NodeID is the node's id.
func (n *Node) NodeID() string { return n.nodeID }

// NoisePub is the node's Noise public key, base64url without padding: the key a Dial checks the node against.
func (n *Node) NoisePub() string { return ident.B64.EncodeToString(n.noisePub) }

// Pair runs a service-pair handshake with node for service, with the service invite's secret (the 32 bytes the
// program put in the QR code), over all the node's relays at once (contract "Service invites"). The returned stream
// is the pairing session; show its Code beside the program's before trusting it.
func Pair(id *Identity, node *Node, service string, inviteSecret []byte, timeoutMs int) (*Stream, error) {
	if len(inviteSecret) != 32 {
		return nil, errors.New("mobile: an invite secret is 32 bytes")
	}
	psk, err := session.ServicePSK(inviteSecret, node.nodeID, node.noisePub, service)
	if err != nil {
		return nil, err
	}
	p := session.Payload{V: 1, Stream: "service-pair", Invite: session.ServiceInviteID(inviteSecret), Name: service}
	s, err := open(context.Background(), id, node, session.KindJoin, psk, p, timeoutMs)
	if err != nil {
		return nil, err
	}
	sas := session.PairSAS(s.sec.HandshakeHash)
	s.code, s.sas = session.PairCode(sas), ident.B64.EncodeToString(sas)
	return s, nil
}

// Dial opens a stream to service on node as a client the node lists (after a pairing). A completed handshake is the
// node's proof: only the holder of node's Noise key answers it. It asks the node to explain a refusal (contract v1.8):
// a node whose goat2 registration no longer lists this phone answers ErrNotListed; a node with no goat2 registration
// right now (GOAT there quit, crashed, is updating or restarting; contract v1.15) answers ErrNotRegistered; any other
// refusal, and any node older than those versions, stays the plain ErrNotAdmitted.
func Dial(id *Identity, node *Node, service string, timeoutMs int) (*Stream, error) {
	return dial(context.Background(), id, node, service, timeoutMs)
}

// DialAttempt lets a native caller abandon a service dial before it has a
// Stream to close. Its context is private so gomobile can bind the API.
type DialAttempt struct {
	ctx    context.Context
	cancel context.CancelFunc
}

// DialCancellation lets a request owner report cancellation directly at the
// confirmation boundary. Canceled must be nonblocking and safe for concurrent use.
type DialCancellation interface {
	Canceled() bool
}

// NewDialAttempt creates a cancellation handle for one open. An optional
// owner supplements Close when cancellation comes from another goroutine.
func NewDialAttempt(owner DialCancellation) *DialAttempt {
	parent := context.Background()
	if owner != nil {
		parent = pathrace.WithCancellationCheck(parent, owner.Canceled)
	}
	ctx, cancel := context.WithCancel(parent)
	return &DialAttempt{ctx: ctx, cancel: cancel}
}

// Close cancels setup only. It is safe to call repeatedly, including after
// Dial returned a stream, which now belongs to the caller.
func (a *DialAttempt) Close() error {
	a.cancel()
	return nil
}

// Dial opens a service stream. Close interrupts the path race and handshake.
func (a *DialAttempt) Dial(id *Identity, node *Node, service string, timeoutMs int) (*Stream, error) {
	if err := a.ctx.Err(); err != nil {
		return nil, err
	}
	return dial(a.ctx, id, node, service, timeoutMs)
}

func dial(ctx context.Context, id *Identity, node *Node, service string, timeoutMs int) (*Stream, error) {
	return open(ctx, id, node, session.KindSession, nil, session.Payload{V: 1, Stream: "service", Name: service, Refusal: 1}, timeoutMs)
}

// phoneTunnels carries the phone's relay sessions on multiplexed tunnels where a relay offers them (contract
// "Multiplexed tunnel (v2)"); elsewhere each session has a client socket of its own.
var phoneTunnels = relay.NewTunnels()

// RetireTunnels stops the open relay tunnels from taking new sessions; each closes once its sessions have ended. Call
// it after a network path change or a long background stay: a tunnel on the old path may be dead without knowing it.
func RetireTunnels() { phoneTunnels.Retire() }

func open(parent context.Context, id *Identity, node *Node, kind byte, psk []byte, p session.Payload, timeoutMs int) (*Stream, error) {
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	sec, used, err := openSecure(ctx, id, node, kind, psk, p)
	if err != nil {
		return nil, err
	}
	return newStream(sec, used), nil
}

// openSecure races node's direct candidates and relays for one confirmed session and returns it with the winning
// path ("direct" or the relay URL); a failure is explained (relay close codes kept, never one from a direct path).
func openSecure(ctx context.Context, id *Identity, node *Node, kind byte, psk []byte, p session.Payload) (*session.Secure, string, error) {
	// The phone shares its multiplexed relay tunnels across sessions (relay.WithTunnels).
	ctx = relay.WithTunnels(ctx, phoneTunnels)
	if pathrace.ControlStream(p) {
		ctx = relay.WithControl(ctx)
	}
	_, relayURLs := node.paths()
	direct := dialCandidates(ctx, node)
	fallback := fallbackFor(fallbackRelays(), direct, relayURLs)
	start := func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		pending, err := session.InitiateHandshake(ctx, conn, kind, node.nodeID, node.noisePub, id.id, psk, p)
		if err == nil {
			if hook := afterHandshakeHook.Load(); hook != nil && *hook != nil {
				(*hook)(conn)
			}
		}
		return pending, err
	}
	sec, used, _, err := pathrace.OpenPathsFallback(ctx, direct, relayURLs, fallback, node.nodeID, start)
	if err != nil {
		var dpe *pathrace.DirectPathError
		if errors.As(err, &dpe) && len(relayURLs)+len(fallback) > 0 && ctx.Err() == nil {
			sec, used, _, err = pathrace.OpenPathsFallback(ctx, nil, relayURLs, fallback, node.nodeID, start)
		}
	}
	if err != nil {
		return nil, "", explain(err)
	}
	return sec, used, nil
}

// fallbackFor is the allowlisted relays a dial may also try for a node with these direct candidates and saved relays:
// allowed without the URLs already in direct or saved (trailing slashes ignored), in allowed's order. It is empty unless
// a saved relay is itself on allowed: a machine paired without a relay stays on its addresses, and a node on relays
// this build does not know is not looked for on the ones it does.
func fallbackFor(allowed, direct, saved []string) []string {
	onList := map[string]bool{}
	for _, u := range allowed {
		onList[wire.RelayKey(u)] = true
	}
	known := false
	for _, u := range saved {
		known = known || onList[wire.RelayKey(u)]
	}
	if !known {
		return nil
	}
	have := map[string]bool{}
	for _, u := range direct {
		have[strings.TrimRight(u, "/")] = true
	}
	for _, u := range saved {
		have[wire.RelayKey(u)] = true
	}
	var out []string
	for _, u := range allowed {
		if k := wire.RelayKey(u); !have[k] && !have[strings.TrimRight(u, "/")] {
			have[k] = true
			out = append(out, u)
		}
	}
	return out
}

const (
	// CloseCodeNotAdmitted is relay close code 4401 (invite spent/expired/cancelled or phone unlisted).
	CloseCodeNotAdmitted = int(wire.CodeNotAdmitted)
	// CloseCodeOffline is relay close code 4404 (node is offline).
	CloseCodeOffline = int(wire.CodeOffline)
	// CloseCodeBusy is close code 4429 (busy, retryable): from a node v1.6 or later it includes a handshake that found
	// none of this phone's session slots free (contract "Phone slots"). It never means the phone is no longer listed.
	CloseCodeBusy = int(wire.CodeCaps)
	// RelayCloseCodeOverCap is the relay close code (4430) returned when the account's monthly metered relay allowance is used up.
	RelayCloseCodeOverCap = int(wire.CodeOverCap)
	// CloseCodeOverCap is an alias for RelayCloseCodeOverCap (4430).
	CloseCodeOverCap = RelayCloseCodeOverCap
	// OverCapErrorCode is the structured error code surfaced for relay close 4430 (OverCap) across the mobile bridge.
	OverCapErrorCode = "ERR_PEN_OVER_CAP"
	// OverCapBackoffMs is the recommended minimum reconnect backoff (60s) after a relay 4430 OverCap close.
	OverCapBackoffMs = 60000
)

var (
	// ErrNotAdmitted marks a relay 4401 refusal during Pair or Dial.
	ErrNotAdmitted = errors.New("mobile: node refused this phone (4401)")
	// ErrNotListed marks the node's own answer to a Dial that its goat2 registration no longer lists this phone
	// (removed or replaced on that machine): definite, unlike a plain 4401, which may also mean GOAT is not registered
	// with Pen right now. An error that is ErrNotListed is ErrNotAdmitted too.
	ErrNotListed = errors.New("mobile: the node no longer lists this phone (4401)")
	// ErrNotRegistered marks the node's own answer to a Dial that it holds no goat2 registration right now: GOAT on
	// that machine quit, crashed, is updating or restarting (contract v1.15). Passing: retry, never pair again. An
	// error that is ErrNotRegistered is ErrNotAdmitted too, so a caller that knows only the 4401 reads it as before.
	ErrNotRegistered = errors.New("mobile: GOAT on the node is not registered with Pen right now (4401)")
	// ErrNodeOffline marks a relay 4404 offline error during Pair or Dial.
	ErrNodeOffline = errors.New("mobile: node is offline (4404)")
	// ErrNodeBusy marks a 4429 during Pair or Dial: a relay or node cap, phone slots included; try again later.
	ErrNodeBusy = errors.New("mobile: node is busy (4429)")
	// ErrRelayOverCap marks a relay 4430 over-cap error during Pair or Dial.
	ErrRelayOverCap = errors.New("mobile: account monthly metered relay cap reached (4430)")
)

type relayOpenError struct {
	code     int
	sentinel error
	// also is a second sentinel the error matches (ErrNotAdmitted beside ErrNotListed), or nil.
	also    error
	message string
	cause   error
}

func (e *relayOpenError) Error() string  { return e.message }
func (e *relayOpenError) CloseCode() int { return e.code }
func (e *relayOpenError) Unwrap() error  { return e.cause }
func (e *relayOpenError) Is(err error) bool {
	return err != nil && (err == e.sentinel || err == e.also)
}

// OverCapError is returned when the relay refuses or ends a metered session with close code 4430 (OverCap).
type OverCapError struct {
	Code         int
	ErrorCode    string
	RetryAfterMs int
	Message      string
	cause        error
}

func (e *OverCapError) Error() string {
	return fmt.Sprintf("%s: %s", e.ErrorCode, e.Message)
}

func (e *OverCapError) CloseCode() int    { return e.Code }
func (e *OverCapError) Unwrap() error     { return e.cause }
func (e *OverCapError) Is(err error) bool { return err != nil && err == ErrRelayOverCap }

func newOverCapError(cause error) *OverCapError {
	return &OverCapError{
		Code:         RelayCloseCodeOverCap,
		ErrorCode:    OverCapErrorCode,
		RetryAfterMs: OverCapBackoffMs,
		Message:      "relay metered allowance reached (4430): reconnect after backoff or use a control session",
		cause:        cause,
	}
}

// RelayCloseCode returns the Pen relay close code associated with err (e.g. 4401, 4404, 4430), or 0 if none.
func RelayCloseCode(err error) int {
	if err == nil {
		return 0
	}
	if code := relay.CodeOf(err); code != 0 {
		return int(code)
	}
	var ce interface{ CloseCode() int }
	if errors.As(err, &ce) {
		return ce.CloseCode()
	}
	var wsce websocket.CloseError
	if errors.As(err, &wsce) {
		return int(wsce.Code)
	}
	return 0
}

// IsOverCap reports whether err is a relay 4430 OverCap error.
func IsOverCap(err error) bool {
	if err == nil {
		return false
	}
	var target *OverCapError
	return errors.As(err, &target) || errors.Is(err, ErrRelayOverCap) || relay.CodeOf(err) == wire.CodeOverCap
}

// explain words a failed open for a person while preserving the underlying relay close code and sentinel error.
func explain(err error) error {
	switch relay.CodeOf(err) {
	case wire.CodeNotAdmitted:
		var refused *session.RefusedError
		if errors.As(err, &refused) && refused.Reason == session.RefusedUnlisted {
			return &relayOpenError{
				code:     CloseCodeNotAdmitted,
				sentinel: ErrNotListed,
				also:     ErrNotAdmitted,
				message:  "the node refused this phone (4401): GOAT there no longer lists this phone (it was removed or replaced there)",
				cause:    err,
			}
		}
		if errors.As(err, &refused) && refused.Reason == session.RefusedUnregistered {
			return &relayOpenError{
				code:     CloseCodeNotAdmitted,
				sentinel: ErrNotRegistered,
				also:     ErrNotAdmitted,
				message:  "the node refused this phone (4401): GOAT there is not running right now (it quit, crashed, or is updating or restarting)",
				cause:    err,
			}
		}
		return &relayOpenError{
			code:     CloseCodeNotAdmitted,
			sentinel: ErrNotAdmitted,
			message:  "the node refused this phone (4401): the invite is spent, expired or cancelled, or this phone is not listed",
			cause:    err,
		}
	case wire.CodeOffline:
		return &relayOpenError{
			code:     CloseCodeOffline,
			sentinel: ErrNodeOffline,
			message:  "the node is offline (4404)",
			cause:    err,
		}
	case wire.CodeCaps:
		return &relayOpenError{
			code:     CloseCodeBusy,
			sentinel: ErrNodeBusy,
			message:  "the node is busy (4429): a relay or node cap, such as this phone's session slots, is full; try again",
			cause:    err,
		}
	case wire.CodeOverCap:
		return newOverCapError(err)
	}
	return err
}

// Stream is one session's byte stream with the node's program (tcp framing, contract "Streams").
type Stream struct {
	sec       *session.Secure
	path      string
	code, sas string
	in        *io.PipeWriter // what Send writes; the splice reads it
	out       chan []byte
	cancel    context.CancelFunc

	mu   sync.Mutex
	err  error // how the splice ended (nil: both sides finished)
	done chan struct{}
	// ended closes when the program's output ends: its FIN (fin true), or the session's end. out itself is never
	// closed, so the splice's writer can never send on a closed channel.
	ended   chan struct{}
	endOnce sync.Once
	fin     bool

	wmu      sync.Mutex // chanWriter's
	wstopped bool
}

// chanWriter hands the program's bytes to Recv. It gives up when the stream's context ends (Close, or the end of the
// splice), and once stopped it delivers nothing more: the end is signalled only after stop, so no byte can follow it.
type chanWriter struct {
	ch  chan []byte
	ctx context.Context

	mu      *sync.Mutex // held for each delivery, so stop waits for one in flight
	stopped *bool
}

func (w chanWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if *w.stopped {
		return 0, io.ErrClosedPipe
	}
	select {
	case w.ch <- append([]byte(nil), p...):
		return len(p), nil
	case <-w.ctx.Done():
		return 0, w.ctx.Err()
	}
}

func newStream(sec *session.Secure, path string) *Stream {
	ctx, cancel := context.WithCancel(context.Background())
	r, w := io.Pipe()
	s := &Stream{sec: sec, path: path, in: w, out: make(chan []byte, 64), cancel: cancel, done: make(chan struct{}), ended: make(chan struct{})}
	go func() {
		w := chanWriter{ch: s.out, ctx: ctx, mu: &s.wmu, stopped: &s.wstopped}
		err := stream.Splice(ctx, sec, r, w, func() error { s.endOut(true); return nil })
		// Splice does not join its writer on an error (internal/stream): release it, and wait for a delivery in flight,
		// before the end is signalled, so no byte reaches Recv after the error and no writer stays blocked.
		cancel()
		s.wmu.Lock()
		s.wstopped = true
		s.wmu.Unlock()
		s.mu.Lock()
		s.err = err
		s.mu.Unlock()
		r.CloseWithError(io.ErrClosedPipe)
		close(s.done)
		s.endOut(false) // a session that ended without the program's FIN still ends Recv
	}()
	return s
}

// endOut marks the end of the program's output; fin says it ended with the program's FIN.
func (s *Stream) endOut(fin bool) {
	s.endOnce.Do(func() {
		s.mu.Lock()
		s.fin = fin
		s.mu.Unlock()
		close(s.ended)
	})
}

// Path returns "direct" when a direct LAN/overlay candidate won the race, or the winning relay URL.
func (s *Stream) Path() string { return s.path }

// Ended reports whether the program's output has ended: its FIN arrived, or the session closed or broke. A caller that
// keeps an idle stream for another request checks it first; bytes queued before the end may still be unread.
func (s *Stream) Ended() bool {
	select {
	case <-s.ended:
		return true
	default:
		return false
	}
}

// Unread reports whether the program sent bytes that Recv has not returned yet.
func (s *Stream) Unread() bool { return len(s.out) > 0 }

// Code is a pairing's six-digit code ("" for a Dial).
func (s *Stream) Code() string { return s.code }

// SAS is a pairing's full comparison value, base64url ("" for a Dial).
func (s *Stream) SAS() string { return s.sas }

// HandshakeHash is the Noise handshake hash h after message 2 (32 bytes, the same at both ends), for a client that
// derives its own comparison code from it (GOAT 1's pairing.ts); SAS and Code are derived from it.
func (s *Stream) HandshakeHash() []byte { return append([]byte(nil), s.sec.HandshakeHash...) }

// Send writes data to the program.
func (s *Stream) Send(data []byte) error {
	_, err := s.in.Write(data)
	return err
}

// CloseWrite tells the program this side sends no more (it may still answer).
func (s *Stream) CloseWrite() error { return s.in.Close() }

// Recv returns the program's next bytes. At the end of its output it returns an error whose message is "EOF" as soon as
// the program finished cleanly (this side may still send), and the session's error when the session broke.
func (s *Stream) Recv() ([]byte, error) {
	select {
	case b := <-s.out:
		return b, nil
	case <-s.ended:
	}
	select { // bytes queued before the end come first
	case b := <-s.out:
		return b, nil
	default:
	}
	s.mu.Lock()
	fin := s.fin
	s.mu.Unlock()
	if fin {
		return nil, io.EOF
	}
	<-s.done
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.err != nil && !stream.Delivered(s.err) {
		if relay.CodeOf(s.err) == wire.CodeOverCap {
			return nil, newOverCapError(s.err)
		}
		return nil, s.err
	}
	return nil, io.EOF
}

// Close ends the session.
func (s *Stream) Close() error {
	s.cancel()
	s.in.CloseWithError(io.ErrClosedPipe)
	return s.sec.Close(wire.CodeNormal)
}
