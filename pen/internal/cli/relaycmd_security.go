package cli

import (
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"errors"
	"fmt"
	"math"
	"net"
	"net/netip"
	"net/url"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

const (
	defaultAdminListen       = "127.0.0.1:9090"
	defaultKeyReloadInterval = 2 * time.Second
	minKeyStatInterval       = 250 * time.Millisecond
	unknownKeyReloadCooldown = time.Second
)

// entitlementKeyStore serves trusted Ed25519 entitlement public keys lock-free on the hot path
// and hot-reloads --entitlement-keys-file on content digest changes (catching same-second,
// same-size atomic rotations) or SIGHUP without dropping prior valid keys on corrupt files.
// Unknown-kid misses are strictly rate-limited (1/sec) so unauthenticated floods cannot DoS
// mutex/stat paths.
type entitlementKeyStore struct {
	staticFlags     []string
	keysFile        string
	logf            func(format string, args ...any)
	unknownCooldown time.Duration

	keys                  atomic.Pointer[map[string]ed25519.PublicKey]
	lastStatNano          atomic.Int64
	lastUnknownReloadNano atomic.Int64
	statCalls             atomic.Int64 // observability for rate-limit tests

	mu         sync.Mutex
	lastDigest [32]byte
	hasDigest  bool
}

func newEntitlementKeyStore(flags []string, keysFile string, initial map[string]ed25519.PublicKey, logf func(string, ...any)) *entitlementKeyStore {
	s := &entitlementKeyStore{
		staticFlags:     append([]string(nil), flags...),
		keysFile:        keysFile,
		logf:            logf,
		unknownCooldown: unknownKeyReloadCooldown,
	}
	cp := make(map[string]ed25519.PublicKey, len(initial))
	for k, v := range initial {
		cp[k] = append(ed25519.PublicKey(nil), v...)
	}
	s.keys.Store(&cp)
	now := time.Now().UnixNano()
	s.lastStatNano.Store(now)
	if keysFile != "" {
		if raw, err := os.ReadFile(keysFile); err == nil {
			s.lastDigest = sha256.Sum256(raw)
			s.hasDigest = true
		}
	}
	return s
}

func (s *entitlementKeyStore) Lookup(kid string) (ed25519.PublicKey, bool) {
	if m := s.keys.Load(); m != nil {
		if pub, ok := (*m)[kid]; ok {
			// Truly lock-free hot path: never touch s.mu or filesystem until minKeyStatInterval elapses.
			if s.keysFile != "" {
				now := time.Now().UnixNano()
				prev := s.lastStatNano.Load()
				if now-prev >= int64(minKeyStatInterval) && s.lastStatNano.CompareAndSwap(prev, now) {
					s.checkAndReload()
					if updated := s.keys.Load(); updated != nil {
						pub2, ok2 := (*updated)[kid]
						return pub2, ok2
					}
				}
			}
			return pub, true
		}
	}
	// Rate-limit unknown-kid misses so unauthenticated unknown-kid floods cannot serialize s.mu or os.Stat.
	if s.keysFile != "" {
		now := time.Now().UnixNano()
		prev := s.lastUnknownReloadNano.Load()
		cooldown := s.unknownCooldown
		if cooldown <= 0 {
			cooldown = unknownKeyReloadCooldown
		}
		if now-prev >= int64(cooldown) && s.lastUnknownReloadNano.CompareAndSwap(prev, now) {
			s.lastStatNano.Store(now)
			s.checkAndReload()
			if m := s.keys.Load(); m != nil {
				pub, ok := (*m)[kid]
				return pub, ok
			}
		}
	}
	return nil, false
}

func (s *entitlementKeyStore) checkAndReload() {
	if s.keysFile == "" {
		return
	}
	s.statCalls.Add(1)
	s.mu.Lock()
	defer s.mu.Unlock()
	raw, err := os.ReadFile(s.keysFile)
	if err != nil {
		return
	}
	sum := sha256.Sum256(raw)
	if s.hasDigest && sum == s.lastDigest {
		return
	}
	parsed, err := parseEntitlementKeys(s.staticFlags, s.keysFile)
	if err != nil {
		if s.logf != nil {
			s.logf("goat2-pen relay: entitlement keys hot-reload failed (keeping previous keys): %v\n", err)
		}
		return
	}
	s.keys.Store(&parsed)
	s.lastDigest = sum
	s.hasDigest = true
}

func (s *entitlementKeyStore) Reload() error {
	if s.keysFile == "" {
		return nil
	}
	s.statCalls.Add(1)
	s.mu.Lock()
	defer s.mu.Unlock()
	raw, err := os.ReadFile(s.keysFile)
	if err != nil {
		return err
	}
	parsed, err := parseEntitlementKeys(s.staticFlags, s.keysFile)
	if err != nil {
		return err
	}
	s.keys.Store(&parsed)
	s.lastDigest = sha256.Sum256(raw)
	s.hasDigest = true
	s.lastStatNano.Store(time.Now().UnixNano())
	return nil
}

func (s *entitlementKeyStore) Watch(ctx context.Context, interval time.Duration) {
	if s.keysFile == "" {
		return
	}
	if interval <= 0 {
		interval = defaultKeyReloadInterval
	}
	go watchReloadSignal(ctx, func() {
		if err := s.Reload(); err != nil && s.logf != nil {
			s.logf("goat2-pen relay: SIGHUP entitlement keys reload failed (keeping previous keys): %v\n", err)
		}
	})
	go func() {
		t := time.NewTicker(interval)
		defer t.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-t.C:
				s.lastStatNano.Store(time.Now().UnixNano())
				s.checkAndReload()
			}
		}
	}()
}

func parseTrustProxyCIDRs(raw string) ([]netip.Prefix, error) {
	var out []netip.Prefix
	for _, part := range strings.Split(raw, ",") {
		part = strings.TrimSpace(part)
		if part == "" {
			continue
		}
		p, err := netip.ParsePrefix(part)
		if err != nil {
			return nil, fmt.Errorf("--trust-proxy-cidrs: invalid CIDR %q (want e.g. 127.0.0.1/32 or 173.245.48.0/20)", part)
		}
		out = append(out, p.Masked())
	}
	return out, nil
}

// validOriginBrackets rejects malformed bracketed IP-literal authorities (such as
// "a[::1]:443", "[[::1]", or "[::1][::2]") consistently across Go 1.26.0 and newer Go
// releases whose net/url.Parse tightened bracket handling.
func validOriginBrackets(part, parsedHost string) bool {
	_, rawHost, ok := strings.Cut(part, "://")
	if !ok {
		return false
	}
	if !strings.ContainsAny(rawHost, "[]") {
		return !strings.ContainsAny(parsedHost, "[]")
	}
	return strings.HasPrefix(rawHost, "[") &&
		strings.Count(rawHost, "[") == 1 &&
		strings.Count(rawHost, "]") == 1 &&
		strings.HasPrefix(parsedHost, "[") &&
		strings.Count(parsedHost, "[") == 1 &&
		strings.Count(parsedHost, "]") == 1
}

func parseWSTicketAllowedOrigins(raw string) ([]string, error) {
	if strings.TrimSpace(raw) == "" {
		return nil, nil
	}
	var out []string
	seen := make(map[string]struct{})
	for _, part := range strings.Split(raw, ",") {
		part = strings.TrimSpace(part)
		if part == "" {
			return nil, errors.New("--ws-ticket-allowed-origins: empty origin entry")
		}
		u, err := url.Parse(part)
		if err != nil || (u.Scheme != "https" && u.Scheme != "http") || u.Host == "" || !validOriginBrackets(part, u.Host) ||
			u.User != nil || u.Path != "" || u.RawQuery != "" || u.Fragment != "" {
			return nil, fmt.Errorf("--ws-ticket-allowed-origins: invalid origin %q (want https://host[:port])", part)
		}
		if u.Scheme == "http" && !loopbackHost(u.Hostname()) {
			return nil, fmt.Errorf("--ws-ticket-allowed-origins: insecure non-loopback origin %q (want https://)", part)
		}
		canonical := u.Scheme + "://" + strings.ToLower(u.Host)
		if _, dup := seen[canonical]; dup {
			continue
		}
		seen[canonical] = struct{}{}
		out = append(out, canonical)
	}
	return out, nil
}

func parseQuotaFlags(rateMiB, fps, sessionsPerSec float64) (relayserver.Quota, error) {
	for _, f := range []struct {
		name string
		val  float64
	}{
		{"--quota-rate-mib", rateMiB},
		{"--quota-fps", fps},
		{"--quota-sessions-per-sec", sessionsPerSec},
	} {
		if math.IsNaN(f.val) || math.IsInf(f.val, 0) || f.val < 0 {
			return relayserver.Quota{}, fmt.Errorf("%s must be a finite number >= 0", f.name)
		}
	}
	var q relayserver.Quota
	if rateMiB > 0 {
		q.BytesPerSec = rateMiB * float64(1<<20)
		q.BurstBytes = max(4*q.BytesPerSec, float64(1<<20))
	}
	if fps > 0 {
		q.FramesPerSec = fps
		q.BurstFrames = max(2*fps, 1)
	}
	if sessionsPerSec > 0 {
		q.SessionsPerSec = sessionsPerSec
		q.BurstSessions = max(4*sessionsPerSec, 1)
	}
	return q, nil
}

func validateAdminConfig(adminListen, adminToken, adminStreamToken string) (string, error) {
	adminListen = strings.TrimSpace(adminListen)
	adminToken = strings.TrimSpace(adminToken)
	adminStreamToken = strings.TrimSpace(adminStreamToken)
	if adminToken != "" && adminStreamToken != "" && adminToken == adminStreamToken {
		return "", errors.New("--admin-stream-token must differ from --admin-token")
	}
	if adminListen == "" && (adminToken != "" || adminStreamToken != "") {
		adminListen = defaultAdminListen
	}
	if adminListen == "" {
		return "", nil
	}
	host, _, err := net.SplitHostPort(adminListen)
	if err != nil {
		return "", fmt.Errorf("--admin-listen: invalid host:port %q: %w", adminListen, err)
	}
	if !loopbackHost(host) && adminToken == "" {
		return "", errors.New("--admin-listen on a non-loopback address requires --admin-token")
	}
	return adminListen, nil
}
