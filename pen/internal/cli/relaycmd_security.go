package cli

import (
	"context"
	"crypto/ed25519"
	"errors"
	"fmt"
	"math"
	"net"
	"net/netip"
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
)

// entitlementKeyStore serves trusted Ed25519 entitlement public keys lock-free on the hot path
// and hot-reloads --entitlement-keys-file on mtime/size changes or SIGHUP without dropping prior
// valid keys if a reload encounters a malformed or transiently unreadable file.
type entitlementKeyStore struct {
	staticFlags []string
	keysFile    string
	logf        func(format string, args ...any)

	keys atomic.Pointer[map[string]ed25519.PublicKey]

	mu       sync.Mutex
	lastMod  time.Time
	lastSize int64
	lastStat time.Time
}

func newEntitlementKeyStore(flags []string, keysFile string, initial map[string]ed25519.PublicKey, logf func(string, ...any)) *entitlementKeyStore {
	s := &entitlementKeyStore{
		staticFlags: append([]string(nil), flags...),
		keysFile:    keysFile,
		logf:        logf,
	}
	cp := make(map[string]ed25519.PublicKey, len(initial))
	for k, v := range initial {
		cp[k] = append(ed25519.PublicKey(nil), v...)
	}
	s.keys.Store(&cp)
	if keysFile != "" {
		if fi, err := os.Stat(keysFile); err == nil {
			s.lastMod = fi.ModTime()
			s.lastSize = fi.Size()
			s.lastStat = time.Now()
		}
	}
	return s
}

func (s *entitlementKeyStore) Lookup(kid string) (ed25519.PublicKey, bool) {
	if m := s.keys.Load(); m != nil {
		if pub, ok := (*m)[kid]; ok {
			if s.keysFile != "" {
				s.maybeReload(false)
				if updated := s.keys.Load(); updated != nil {
					pub2, ok2 := (*updated)[kid]
					return pub2, ok2
				}
			}
			return pub, true
		}
	}
	if s.keysFile != "" {
		s.maybeReload(true)
		if m := s.keys.Load(); m != nil {
			pub, ok := (*m)[kid]
			return pub, ok
		}
	}
	return nil, false
}

func (s *entitlementKeyStore) maybeReload(forceStat bool) {
	if s.keysFile == "" {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now()
	if !forceStat && now.Sub(s.lastStat) < minKeyStatInterval {
		return
	}
	s.lastStat = now
	fi, err := os.Stat(s.keysFile)
	if err != nil {
		return
	}
	if fi.ModTime().Equal(s.lastMod) && fi.Size() == s.lastSize {
		return
	}
	if err := s.reloadLocked(fi); err != nil && s.logf != nil {
		s.logf("goat2-pen relay: entitlement keys hot-reload failed (keeping previous keys): %v\n", err)
	}
}

func (s *entitlementKeyStore) Reload() error {
	if s.keysFile == "" {
		return nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	fi, err := os.Stat(s.keysFile)
	if err != nil {
		return err
	}
	return s.reloadLocked(fi)
}

func (s *entitlementKeyStore) reloadLocked(fi os.FileInfo) error {
	parsed, err := parseEntitlementKeys(s.staticFlags, s.keysFile)
	if err != nil {
		return err
	}
	s.keys.Store(&parsed)
	s.lastMod = fi.ModTime()
	s.lastSize = fi.Size()
	s.lastStat = time.Now()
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
				s.maybeReload(true)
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
