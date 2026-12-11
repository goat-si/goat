package cli

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/tls"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"os/signal"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"sync"
	"syscall"
	"time"

	"golang.org/x/crypto/acme/autocert"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// RunRelay dispatches goat2-pen relay serve|add|rm|ls|download.
func RunRelay(args []string, stdout, stderr io.Writer) int {
	if len(args) == 0 {
		fmt.Fprintln(stderr, "usage: goat2-pen relay serve|add|rm|ls|download|check")
		return 2
	}
	switch args[0] {
	case "serve":
		return runRelayServe(args[1:], stdout, stderr)
	case "check":
		return runRelayCheck(args[1:], stdout, stderr)
	case "add", "rm":
		return runRelayEdit(args[0], args[1:], stdout, stderr)
	case "ls":
		return runRelayLs(stdout, stderr)
	case "download":
		return runRelayDownload(args[1:], stdout, stderr)
	}
	fmt.Fprintf(stderr, "goat2-pen relay: unknown command %q\n", args[0])
	return 2
}

var afterRelayConfigRead func()

func runRelayEdit(verb string, args []string, stdout, stderr io.Writer) int {
	if len(args) != 1 {
		fmt.Fprintf(stderr, "usage: goat2-pen relay %s <url>\n", verb)
		return 2
	}
	u := strings.TrimRight(args[0], "/")
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	cfg, err := st.LoadConfig()
	if err != nil {
		return fail(stderr, err)
	}
	if afterRelayConfigRead != nil {
		afterRelayConfigRead()
	}
	edit := func(c state.Config) (list []string, already bool, err error) {
		list = slices.Clone(c.RelayList())
		if verb == "add" {
			if slices.Contains(list, u) {
				return list, true, nil
			}
			list = append(list, u)
		} else {
			if !slices.Contains(list, u) {
				return nil, false, fmt.Errorf("%s is not one of this node's relays", u)
			}
			list = slices.DeleteFunc(list, func(x string) bool { return x == u })
		}
		if len(list) == 0 {
			return list, false, nil
		}
		return list, false, daemon.ValidRelays(list)
	}
	var list []string
	var already bool
	var editErr error
	cl, err := daemon.Dial(st)
	switch {
	case errors.Is(err, daemon.ErrNotRunning):
		// Under the state lock, as UpdateConfig, but an edit that changes nothing writes nothing. The
		// lock is released before anything is printed: blocked output must not hold other writers.
		err := func() error {
			unlock, err := st.Lock()
			if err != nil {
				return err
			}
			defer unlock()
			c, err := st.LoadConfig()
			if err != nil {
				return err
			}
			if list, already, editErr = edit(c); editErr == nil && !already {
				c.SetRelays(list)
				if len(list) == 0 {
					c.RelaysOff = true // removed on purpose: goat2-pen up --default-relays leaves it so
				}
				return st.SaveConfig(c)
			}
			return nil
		}()
		if err != nil {
			return fail(stderr, err)
		}
	case err != nil:
		return fail(stderr, err)
	default:
		defer cl.Close()
		list, already, editErr = edit(cfg)
		if editErr == nil && !already {
			var s daemon.Status
			if err := cl.Send(daemon.Request{Op: "relays", Relays: list}); err != nil {
				return fail(stderr, err)
			}
			if err := cl.Next(&s); err != nil {
				return fail(stderr, err)
			}
			fmt.Fprintln(stdout, "the running node now uses:")
		}
	}
	if editErr != nil {
		return fail(stderr, editErr)
	}
	if already {
		fmt.Fprintf(stdout, "%s is already a relay\n", u)
		return 0
	}
	if len(list) == 0 {
		fmt.Fprintln(stdout, "none (direct / Tailscale mode)")
		return 0
	}
	for _, r := range list {
		fmt.Fprintln(stdout, r)
	}
	return 0
}

func runRelayLs(stdout, stderr io.Writer) int {
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err == nil {
		for _, r := range s.Relays {
			if r.Source != "" {
				// Added by relay recovery, not in config.json: learned (a member answered there) or fallback.
				fmt.Fprintf(stdout, "%s\tuplink %s\t%s\n", r.URL, r.Uplink, r.Source)
				continue
			}
			fmt.Fprintf(stdout, "%s\tuplink %s\n", r.URL, r.Uplink)
		}
		return 0
	}
	cfg, err := st.LoadConfig()
	if err != nil {
		return fail(stderr, err)
	}
	for _, r := range cfg.RelayList() {
		fmt.Fprintf(stdout, "%s\tdaemon not running\n", r)
	}
	return 0
}

// serveConfig is goat2-pen relay serve's validated flags.
type serveConfig struct {
	listen                       string
	autocertHost                 string
	cacheDir                     string
	certFile                     string
	keyFile                      string
	plain                        bool
	publicOrigin                 string
	maxSockets                   int
	maxPerIP                     int
	maxUnauth                    int
	maxActivePerNode             int
	maxPendingPerNode            int
	enableV2Tunnel               bool
	requireBrowserWorkspaceClaim bool
	wsTicketAllowedOrigins       []string
	maxQueuedMiB                 int
	maxShareMiB                  int
	// readTimeout and limits override the defaults in tests.
	readTimeout time.Duration
	limits      *relayserver.Limits
	// trafficLog receives the relay's session and totals lines (stderr, so the service journal).
	trafficLog io.Writer
	// trafficNodes are the node ids that get totals and session lines.
	trafficNodes map[string]bool
	// meter is the relay's metering (off unless --metered-cap-mib is set).
	meter relayserver.Meter
	// meterState is the file that keeps the meter's counts across restarts (--meter-state);
	// meterSaveEvery how often it is written when something changed.
	meterState     string
	meterSaveEvery time.Duration
	// entitlementKeys, entitlementIssuer, entitlementAudience and requireEntitlement configure
	// Ed25519 JWT entitlement verification on uplinks, clients, tunnels and account rooms.
	entitlementKeys      map[string]ed25519.PublicKey
	entitlementKeyFlags  []string
	entitlementKeysFile  string
	entitlementIssuer    string
	entitlementAudience  string
	entitlementRoom      string
	requireEntitlement   bool
	allowAnonymousUplink bool
	keyReloadEvery       time.Duration
	// quota enforces post-auth per-account byte, frame and session rate limits.
	quota relayserver.Quota
	// adminListen, adminToken and adminStreamToken configure the isolated admin HTTP listener.
	adminListen      string
	adminToken       string
	adminStreamToken string
	adminReady       func(addr string)
	// trustProxyCIDRs lists proxy IP prefixes whose X-Forwarded-For (and CF-Connecting-IP when
	// trustCFConnectingIP is set) headers are trusted.
	trustProxyCIDRs     []netip.Prefix
	trustCFConnectingIP bool
	// getenv reads the PEN_APNS_*, PEN_FCM_* and PEN_PUSH_STORE_PATH push settings (os.Getenv
	// when nil; tests inject).
	getenv func(string) string
}

func parseServe(args []string, stderr io.Writer) (serveConfig, error) {
	var c serveConfig
	var trafficNodes string
	var capMiB, controlRateKiB, controlBurstMiB int
	var entitlementKeyFlags multiFlag
	var entitlementKeysFile string
	var quotaRateMiB, quotaFPS, quotaSessionsPerSec float64
	var trustProxyCIDRs string
	var wsTicketAllowedOrigins string
	fs := flag.NewFlagSet("goat2-pen relay serve", flag.ContinueOnError)
	fs.SetOutput(stderr)
	fs.StringVar(&c.listen, "listen", ":443", "address to listen on")
	fs.StringVar(&c.autocertHost, "autocert", "", "get a certificate for this host from Let's Encrypt (TLS-ALPN-01 on :443)")
	fs.StringVar(&c.cacheDir, "cache", "", "autocert certificate cache directory")
	fs.StringVar(&c.certFile, "cert", "", "TLS certificate file")
	fs.StringVar(&c.keyFile, "key", "", "TLS key file")
	fs.BoolVar(&c.plain, "plain", false, "serve without TLS (tests, or behind a TLS terminator)")
	fs.StringVar(&c.publicOrigin, "public-origin", "", "origin uplinks sign, e.g. wss://relay.example (behind a TLS terminator)")
	fs.IntVar(&c.maxSockets, "max-sockets", relayserver.DefaultMaxSockets, "most sockets the relay holds at once")
	fs.IntVar(&c.maxPerIP, "max-per-ip", relayserver.DefaultMaxPerIP, "most sockets from one IPv4 address or IPv6 /64")
	fs.IntVar(&c.maxUnauth, "max-unauth-per-node", relayserver.DefaultMaxUnauthPerNode, "most unauthenticated uplinks per node id (a newer one evicts the oldest)")
	fs.IntVar(&c.maxActivePerNode, "max-active-per-node", relayserver.ActiveMax, "most active client sessions per node")
	fs.IntVar(&c.maxPendingPerNode, "max-pending-per-node", relayserver.PendingMax, "most pending client sessions per node (past it the oldest from the busiest source ends 4429)")
	fs.BoolVar(&c.enableV2Tunnel, "enable-v2-tunnel", false, "enable multiplexed /v2/tunnel/<nodeId> client WebSockets")
	fs.BoolVar(&c.requireBrowserWorkspaceClaim, "require-browser-workspace-claim", true, "require browserWorkspace:true entitlement claim on POST /v2/ws-ticket (fail-closed default)")
	fs.StringVar(&wsTicketAllowedOrigins, "ws-ticket-allowed-origins", "", "comma-separated CORS origins allowed for POST /v2/ws-ticket (empty uses relayserver defaults)")
	fs.IntVar(&c.maxQueuedMiB, "max-queued-mib", relayserver.DefaultMaxQueued>>20, "most MiB all sockets' queued and partly read messages hold together; data past it ends its session 4408")
	fs.IntVar(&c.maxShareMiB, "max-queued-per-source-mib", relayserver.DefaultMaxQueuedPerSource>>20, "most of --max-queued-mib one IPv4 address's or IPv6 /64's sockets hold; data past it ends the session that holds it 4408")
	fs.StringVar(&trafficNodes, "traffic-nodes", "", "comma-separated node ids that get byte totals and session lines on stderr (relay-wide totals need none)")
	fs.IntVar(&capMiB, "metered-cap-mib", 0, "metered MiB (terminal, files, tcp) one account may relay per UTC month; past it its metered sessions close 4430 and control keeps working (0: no metering)")
	fs.IntVar(&controlRateKiB, "control-rate-kib", relayserver.DefaultControlRate>>10, "KiB per second of an account's free control allowance; control bytes past it count as metered")
	fs.IntVar(&controlBurstMiB, "control-burst-mib", relayserver.DefaultControlBurst>>20, "MiB an account's free control allowance holds")
	fs.StringVar(&c.meterState, "meter-state", "", "file that keeps metered counts across restarts (written every minute when they changed, and at shutdown); needs --metered-cap-mib")
	fs.Var(&entitlementKeyFlags, "entitlement-key", "trusted Ed25519 entitlement public key in kid=base64url form (repeatable)")
	fs.StringVar(&entitlementKeysFile, "entitlement-keys-file", "", "file of trusted Ed25519 entitlement public keys (JSON/JWKS or kid=base64url lines; hot-reloaded on change/SIGHUP)")
	fs.StringVar(&c.entitlementIssuer, "entitlement-issuer", "", "required iss claim for entitlement tokens")
	fs.StringVar(&c.entitlementAudience, "entitlement-audience", "", "required aud claim for entitlement tokens")
	fs.StringVar(&c.entitlementRoom, "entitlement-room", "", "optional required signed mesh ID (restricts this relay process to one mesh)")
	fs.BoolVar(&c.requireEntitlement, "require-entitlement", false, "refuse uplinks, clients and tunnels without a verified relay-allowed entitlement")
	fs.BoolVar(&c.allowAnonymousUplink, "allow-anonymous-uplink", false, "observe token-less uplinks, clients and tunnels while verifying presented tokens")
	fs.Float64Var(&quotaRateMiB, "quota-rate-mib", 0, "post-auth sustained payload rate limit per account in MiB/s (0: off)")
	fs.Float64Var(&quotaFPS, "quota-fps", 0, "post-auth sustained frame rate limit per account in frames/s (0: off)")
	fs.Float64Var(&quotaSessionsPerSec, "quota-sessions-per-sec", 0, "post-auth sustained session admission rate limit per account in sessions/s (0: off)")
	fs.StringVar(&c.adminListen, "admin-listen", "", "dedicated admin HTTP listen address for /revocations/* and /owner-slot* (loopback default when --admin-token is set; non-loopback requires --admin-token)")
	fs.StringVar(&c.adminToken, "admin-token", "", "bearer token for admin endpoints (/revocations/push, /owner-slot*)")
	fs.StringVar(&c.adminStreamToken, "admin-stream-token", "", "bearer token for GET /revocations/stream (must differ from --admin-token)")
	fs.StringVar(&trustProxyCIDRs, "trust-proxy-cidrs", "", "comma-separated proxy CIDRs whose X-Forwarded-For header is trusted (empty: ignore proxy headers)")
	fs.BoolVar(&c.trustCFConnectingIP, "trust-cf-connecting-ip", false, "honor CF-Connecting-IP header from peers matching --trust-proxy-cidrs (enable only behind Cloudflare)")
	if err := fs.Parse(args); err != nil {
		return c, err
	}
	if fs.NArg() != 0 {
		return c, fmt.Errorf("unexpected argument %q", fs.Arg(0))
	}
	nodes, err := parseTrafficNodes(trafficNodes)
	if err != nil {
		return c, err
	}
	c.trafficNodes = nodes
	entKeys, err := parseEntitlementKeys(entitlementKeyFlags, entitlementKeysFile)
	if err != nil {
		return c, err
	}
	c.entitlementKeys = entKeys
	c.entitlementKeyFlags = append([]string(nil), entitlementKeyFlags...)
	c.entitlementKeysFile = entitlementKeysFile
	if c.entitlementRoom != "" && (!relayserver.ValidRoomID(c.entitlementRoom) || !ident.ValidNodeID(c.entitlementRoom)) {
		return c, errors.New("invalid --entitlement-room")
	}
	if c.entitlementRoom != "" && len(c.entitlementKeys) == 0 {
		return c, errors.New("--entitlement-room needs trusted entitlement keys")
	}
	if c.entitlementRoom != "" {
		c.requireEntitlement = true
	}
	origins, err := parseWSTicketAllowedOrigins(wsTicketAllowedOrigins)
	if err != nil {
		return c, err
	}
	c.wsTicketAllowedOrigins = origins
	if len(c.entitlementKeys) == 0 && (c.requireEntitlement || c.allowAnonymousUplink) {
		return c, errors.New("--require-entitlement and --allow-anonymous-uplink need at least one --entitlement-key or --entitlement-keys-file")
	}
	if len(c.entitlementKeys) > 0 && c.requireEntitlement == c.allowAnonymousUplink {
		return c, errors.New("choose exactly one of --require-entitlement or --allow-anonymous-uplink")
	}
	if (c.entitlementIssuer != "" || c.entitlementAudience != "") && len(c.entitlementKeys) == 0 {
		return c, errors.New("--entitlement-issuer and --entitlement-audience need at least one --entitlement-key or --entitlement-keys-file")
	}
	q, err := parseQuotaFlags(quotaRateMiB, quotaFPS, quotaSessionsPerSec)
	if err != nil {
		return c, err
	}
	c.quota = q
	cidrs, err := parseTrustProxyCIDRs(trustProxyCIDRs)
	if err != nil {
		return c, err
	}
	c.trustProxyCIDRs = cidrs
	adminListen, err := validateAdminConfig(c.adminListen, c.adminToken, c.adminStreamToken)
	if err != nil {
		return c, err
	}
	c.adminListen = adminListen
	if c.maxSockets < 1 || c.maxPerIP < 1 || c.maxUnauth < 1 || c.maxActivePerNode < 1 || c.maxPendingPerNode < 1 || c.maxQueuedMiB < 1 || c.maxShareMiB < 1 {
		return c, errors.New("--max-sockets, --max-per-ip, --max-unauth-per-node, --max-active-per-node, --max-pending-per-node, --max-queued-mib and --max-queued-per-source-mib must be at least 1")
	}
	if capMiB < 0 || controlRateKiB < 1 || controlBurstMiB < 1 {
		return c, errors.New("--metered-cap-mib must be at least 0, --control-rate-kib and --control-burst-mib at least 1")
	}
	c.meter = relayserver.Meter{Cap: uint64(capMiB) << 20, ControlRate: float64(controlRateKiB << 10), ControlBurst: float64(controlBurstMiB << 20)}
	if c.meterState != "" && capMiB == 0 {
		return c, errors.New("--meter-state keeps metered counts: it needs --metered-cap-mib")
	}
	c.meterSaveEvery = time.Minute
	modes := 0
	for _, on := range []bool{c.autocertHost != "", c.certFile != "" || c.keyFile != "", c.plain} {
		if on {
			modes++
		}
	}
	if modes != 1 {
		return c, errors.New("choose exactly one of --autocert <host>, --cert/--key or --plain")
	}
	if c.autocertHost != "" {
		if c.cacheDir == "" {
			return c, errors.New("--autocert needs --cache <dir> to keep the certificate")
		}
		if strings.ContainsAny(c.autocertHost, ":/") || net.ParseIP(c.autocertHost) != nil || !strings.Contains(c.autocertHost, ".") {
			return c, fmt.Errorf("--autocert wants a DNS name such as 203-0-113-7.sslip.io, not %q", c.autocertHost)
		}
		// TLS-ALPN-01 validates on port 443 only.
		if _, port, err := net.SplitHostPort(c.listen); err != nil || port != "443" {
			return c, errors.New("--autocert needs --listen on port 443 (TLS-ALPN-01)")
		}
		origin := "wss://" + strings.ToLower(c.autocertHost)
		if c.publicOrigin != "" && c.publicOrigin != origin {
			return c, fmt.Errorf("--autocert %s serves %s; --public-origin %s differs", c.autocertHost, origin, c.publicOrigin)
		}
		c.publicOrigin = origin
	} else if c.cacheDir != "" {
		return c, errors.New("--cache is only for --autocert")
	}
	if (c.certFile == "") != (c.keyFile == "") {
		return c, errors.New("--cert and --key go together")
	}
	if c.publicOrigin != "" {
		o, err := wire.RelayOrigin(c.publicOrigin)
		if err != nil || o != c.publicOrigin {
			return c, fmt.Errorf("--public-origin must be ws://host or wss://host[:port] exactly, got %q", c.publicOrigin)
		}
	}
	if c.certFile != "" && c.publicOrigin == "" {
		return c, errors.New("--cert needs --public-origin wss://<host the certificate names>")
	}
	if c.plain && c.publicOrigin == "" {
		host, _, err := net.SplitHostPort(c.listen)
		if err != nil || !loopbackHost(host) {
			return c, errors.New("--plain without --public-origin listens on loopback only (e.g. --listen 127.0.0.1:8080)")
		}
	}
	return c, nil
}

// prepareCache makes the autocert cache a 0700 directory: it holds the TLS private key.
func prepareCache(dir string) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	fi, err := os.Stat(dir)
	if err != nil {
		return err
	}
	if !fi.IsDir() {
		return fmt.Errorf("--cache %s is not a directory", dir)
	}
	if private, err := state.OwnerOnly(dir); err != nil || !private {
		if err := state.RestrictDir(dir); err != nil {
			return fmt.Errorf("--cache %s is open to other users and cannot be made private: %w", dir, err)
		}
	}
	return nil
}

// autocertManager issues certificates for exactly one host.
func autocertManager(c serveConfig) *autocert.Manager {
	return &autocert.Manager{
		Prompt:     autocert.AcceptTOS,
		HostPolicy: autocert.HostWhitelist(c.autocertHost),
		Cache:      autocert.DirCache(c.cacheDir),
	}
}

// serve runs the relay until ctx ends; ready gets the bound address.
func serve(ctx context.Context, c serveConfig, ready func(addr string), hooks relayserver.Hooks) error {
	ln, err := net.Listen("tcp", c.listen)
	if err != nil {
		return err
	}
	return serveOn(ctx, c, ln, ready, hooks)
}

// serveOn runs the relay on ln.
func serveOn(ctx context.Context, c serveConfig, ln net.Listener, ready func(addr string), hooks relayserver.Hooks) error {
	limits := relayserver.DefaultLimits()
	if c.limits != nil {
		limits = *c.limits
	}
	rs := relayserver.New(limits)
	rs.PublicOrigin = c.publicOrigin
	rs.MaxSockets, rs.MaxPerIP, rs.MaxUnauthPerNode = c.maxSockets, c.maxPerIP, c.maxUnauth
	rs.MaxActivePerNode, rs.MaxPendingPerNode = c.maxActivePerNode, c.maxPendingPerNode
	rs.EnableV2Tunnel = c.enableV2Tunnel
	rs.RequireBrowserWorkspaceClaim = c.requireBrowserWorkspaceClaim
	rs.WSTicketAllowedOrigins = c.wsTicketAllowedOrigins
	rs.MaxQueued = c.maxQueuedMiB << 20
	rs.MaxQueuedPerSource = c.maxShareMiB << 20
	rs.TrafficLog = c.trafficLog
	rs.TrafficNodes = c.trafficNodes
	rs.Meter = c.meter
	rs.Quota = c.quota
	rs.TrustProxyCIDRs = c.trustProxyCIDRs
	rs.TrustCFConnectingIP = c.trustCFConnectingIP
	rs.RevocationAdminToken = c.adminToken
	rs.RevocationStreamToken = c.adminStreamToken
	var keyStore *entitlementKeyStore
	if len(c.entitlementKeys) > 0 || c.entitlementKeysFile != "" {
		var logf func(string, ...any)
		if c.trafficLog != nil {
			logf = func(format string, args ...any) {
				fmt.Fprintf(c.trafficLog, format, args...)
			}
		}
		keyStore = newEntitlementKeyStore(c.entitlementKeyFlags, c.entitlementKeysFile, c.entitlementKeys, logf)
		rs.Entitlements = &relayserver.EntitlementVerifier{
			Lookup:           keyStore.Lookup,
			Issuer:           c.entitlementIssuer,
			ExpectedAudience: c.entitlementAudience,
			ExpectedRoom:     c.entitlementRoom,
		}
	}
	rs.RequireEntitlement = c.requireEntitlement
	if rs.Entitlements != nil && c.trafficLog != nil {
		mode := "observe (--allow-anonymous-uplink)"
		if c.requireEntitlement {
			mode = "enforce (--require-entitlement)"
		}
		fmt.Fprintf(c.trafficLog, "goat2-pen relay: entitlement mode %s\n", mode)
	}
	rs.Hooks = hooks
	getenv := c.getenv
	if getenv == nil {
		getenv = os.Getenv
	}
	push, err := pushFromEnv(getenv, c.trafficLog)
	if err != nil {
		ln.Close()
		return fmt.Errorf("push: %w", err)
	}
	if push != nil {
		if rs.Entitlements == nil && c.trafficLog != nil {
			fmt.Fprintln(c.trafficLog, "goat2-pen relay: push needs entitlement keys; without them every /v1/push request is refused")
		}
		rs.Push = push
		defer push.Close()
	}
	saveMeter, err := meterKeeper(c, rs)
	if err != nil {
		ln.Close()
		return err
	}
	readTimeout := 30 * time.Second
	if c.readTimeout > 0 {
		readTimeout = c.readTimeout
	}
	var (
		adminLn  net.Listener
		adminSrv *http.Server
	)
	if c.adminListen != "" {
		rs.DisablePublicAdmin = true
		adminLn, err = net.Listen("tcp", c.adminListen)
		if err != nil {
			ln.Close()
			return fmt.Errorf("--admin-listen %s: %w", c.adminListen, err)
		}
		adminSrv = &http.Server{
			Handler:           rs.AdminHandler(),
			ReadHeaderTimeout: 10 * time.Second,
			ReadTimeout:       readTimeout,
			IdleTimeout:       60 * time.Second,
			MaxHeaderBytes:    relayserver.MaxHeaderBytes,
		}
	}
	// The timeouts bound plain requests; the relay clears them on a socket it upgrades.
	srv := &http.Server{Handler: rs, ReadHeaderTimeout: 10 * time.Second, ReadTimeout: readTimeout,
		WriteTimeout: 30 * time.Second, IdleTimeout: 60 * time.Second, MaxHeaderBytes: relayserver.MaxHeaderBytes}
	ln = rs.Listen(ln)
	switch {
	case c.autocertHost != "":
		if err := prepareCache(c.cacheDir); err != nil {
			if adminLn != nil {
				adminLn.Close()
			}
			ln.Close()
			return err
		}
		srv.TLSConfig = autocertManager(c).TLSConfig()
	case c.certFile != "":
		cert, err := tls.LoadX509KeyPair(c.certFile, c.keyFile)
		if err != nil {
			if adminLn != nil {
				adminLn.Close()
			}
			ln.Close()
			return err
		}
		srv.TLSConfig = &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12}
	}
	if srv.TLSConfig != nil {
		ln = tls.NewListener(ln, srv.TLSConfig)
	}
	// Serve failing for any reason also ends ctx, so the shutdown below always runs.
	ctx, stop := context.WithCancel(ctx)
	defer stop()
	if keyStore != nil {
		keyStore.Watch(ctx, c.keyReloadEvery)
	}
	if adminSrv != nil {
		if c.adminReady != nil {
			c.adminReady(adminLn.Addr().String())
		}
		go func() {
			_ = adminSrv.Serve(adminLn)
		}()
	}
	saved := make(chan error, 1)
	go func() {
		<-ctx.Done()
		sctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		rs.Close()
		// After Close the counts no longer change; serve waits for this last save.
		saved <- saveMeter(true)
		if adminSrv != nil {
			adminSrv.Shutdown(sctx)
		}
		srv.Shutdown(sctx)
	}()
	if c.meterState != "" {
		go func() {
			t := time.NewTicker(c.meterSaveEvery)
			defer t.Stop()
			for {
				select {
				case <-ctx.Done():
					return
				case <-t.C:
					if err := saveMeter(false); err != nil && c.trafficLog != nil {
						fmt.Fprintf(c.trafficLog, "goat2-pen relay: meter state not saved (kept in memory, tried again in %s): %v\n", c.meterSaveEvery, err)
					}
				}
			}
		}()
	}
	if ready != nil {
		ready(ln.Addr().String())
	}
	err = srv.Serve(ln)
	stop()
	serr := <-saved
	if serr != nil {
		serr = fmt.Errorf("meter state not saved at shutdown: %w", serr)
	}
	if !errors.Is(err, http.ErrServerClosed) {
		return errors.Join(err, serr)
	}
	return serr
}

// meterKeeper loads --meter-state into rs and saves it once right away, so a state file the relay
// cannot write stops it now rather than letting a later restart start from zero. It returns the
// function that saves it again: when the counts changed, after a failed save, or always when
// final. A missing file starts from zero; a file it cannot read whole stops the relay. Without
// --meter-state, a metering relay says on its log that a restart zeroes the counts, and the
// returned function does nothing.
func meterKeeper(c serveConfig, rs *relayserver.Server) (func(final bool) error, error) {
	if c.meterState == "" {
		if c.meter.Cap > 0 && c.trafficLog != nil {
			fmt.Fprintln(c.trafficLog, "goat2-pen relay: metering without --meter-state: a restart starts every count at zero")
		}
		return func(bool) error { return nil }, nil
	}
	removeStaleTemps(c.meterState)
	b, err := os.ReadFile(c.meterState)
	switch {
	case errors.Is(err, os.ErrNotExist):
	case err != nil:
		return nil, fmt.Errorf("--meter-state: %w", err)
	default:
		if err := rs.RestoreMeter(b); err != nil {
			return nil, fmt.Errorf("--meter-state %s: %w", c.meterState, err)
		}
	}
	var mu sync.Mutex
	save := func(final bool) error {
		mu.Lock()
		defer mu.Unlock()
		// Nothing to write unless an account was charged since the last save; a failed save marks
		// the meter changed again, so it is retried.
		if !rs.TakeMeterChange() && !final {
			return nil
		}
		if err := writeFileAtomic(c.meterState, 0o600, rs.WriteMeter); err != nil {
			rs.MarkMeterChanged()
			return err
		}
		return nil
	}
	if err := save(true); err != nil {
		return nil, fmt.Errorf("--meter-state %s cannot be written: %w", c.meterState, err)
	}
	return save, nil
}

// writeFileAtomic streams write into a temporary file beside path, syncs it and renames it over
// removeStaleTemps removes the temporary files that saves of path the process did not live to
// finish left beside it: exactly writeFileAtomic's names, "."+base+".tmp" and the digits
// os.CreateTemp adds, matched by name (never a pattern built from the path), so no other file goes.
func removeStaleTemps(path string) {
	dir, prefix := filepath.Dir(path), "."+filepath.Base(path)+".tmp"
	entries, err := os.ReadDir(dir)
	if err != nil {
		return
	}
	for _, e := range entries {
		rest, ok := strings.CutPrefix(e.Name(), prefix)
		if !ok || rest == "" || strings.Trim(rest, "0123456789") != "" || !e.Type().IsRegular() {
			continue
		}
		os.Remove(filepath.Join(dir, e.Name()))
	}
}

// writeFileAtomic streams write into a temporary file beside path, syncs it and renames it over
// path, so a reader sees the old file or the whole new one.
func writeFileAtomic(path string, perm os.FileMode, write func(io.Writer) error) (err error) {
	f, err := os.CreateTemp(filepath.Dir(path), "."+filepath.Base(path)+".tmp*")
	if err != nil {
		return err
	}
	tmp := f.Name()
	defer func() {
		if err != nil {
			f.Close()
			os.Remove(tmp)
		}
	}()
	if err = f.Chmod(perm); err != nil {
		return err
	}
	if err = write(f); err != nil {
		return err
	}
	if err = f.Sync(); err != nil {
		return err
	}
	if err = f.Close(); err != nil {
		return err
	}
	if err = state.Replace(tmp, path); err != nil {
		return err
	}
	// Sync the folder so a power cut cannot bring the old file back. Windows cannot open a folder
	// for syncing, so only unix systems try.
	if runtime.GOOS != "windows" {
		if d, derr := os.Open(filepath.Dir(path)); derr == nil {
			d.Sync()
			d.Close()
		}
	}
	return nil
}

func runRelayServe(args []string, stdout, stderr io.Writer) int {
	c, err := parseServe(args, stderr)
	if err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return fail(stderr, err)
	}
	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	c.trafficLog = stderr
	mode := "tls"
	if c.plain {
		mode = "plain"
	}
	err = serve(ctx, c, func(addr string) {
		fmt.Fprintf(stdout, "goat2-pen relay listening on %s (%s)\n", addr, mode)
	}, relayserver.Hooks{})
	if err != nil {
		return fail(stderr, err)
	}
	return 0
}

func loopbackHost(host string) bool {
	if host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}

// runRelayDownload prints the relay that serves install.sh to this node's invitees, or sets it.
func runRelayDownload(args []string, stdout, stderr io.Writer) int {
	if len(args) > 1 {
		fmt.Fprintln(stderr, "usage: goat2-pen relay download [url]")
		return 2
	}
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	cfg, err := st.LoadConfig()
	if err != nil {
		return fail(stderr, err)
	}
	if len(args) == 0 {
		r := daemon.DownloadRelayOf(cfg)
		if r == "" {
			fmt.Fprintln(stdout, "none (a Dev node has no installer; its invites carry the "+state.Binary()+" join command)")
			return 0
		}
		fmt.Fprintln(stdout, r)
		return 0
	}
	u := strings.TrimRight(args[0], "/")
	if err := downloadOrigin(u); err != nil {
		return fail(stderr, err)
	}
	if err := st.UpdateConfig(func(c *state.Config) { c.DownloadRelay = u }); err != nil {
		return fail(stderr, err)
	}
	return 0
}

// downloadOrigin accepts an https origin (http only for a loopback host) with no user, path, query
// or fragment: invites print it in front of /install.sh.
func downloadOrigin(u string) error {
	bad := fmt.Errorf("download relay %q: want https://<host>[:port] (http:// only for loopback)", u)
	p, err := url.Parse(u)
	if err != nil || p.Host == "" || p.User != nil || p.Path != "" || p.Opaque != "" || strings.ContainsAny(u, "?#") {
		return bad
	}
	host := p.Hostname()
	ip := net.ParseIP(host)
	if ip == nil && !dnsName(host) {
		return bad
	}
	loopback := strings.EqualFold(host, "localhost") || ip != nil && ip.IsLoopback()
	if p.Scheme != "https" && (p.Scheme != "http" || !loopback) {
		return bad
	}
	return nil
}

// dnsName reports a host made only of letters, digits, dots and hyphens, so it carries no shell syntax.
func dnsName(h string) bool {
	if h == "" || len(h) > 253 {
		return false
	}
	for _, c := range h {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '.' || c == '-') {
			return false
		}
	}
	return true
}

// parseTrafficNodes reads --traffic-nodes: full node ids separated by commas, at most
// relayserver.MaxTrafficNodes of them.
func parseTrafficNodes(list string) (map[string]bool, error) {
	nodes := map[string]bool{}
	for _, id := range strings.Split(list, ",") {
		id = strings.TrimSpace(id)
		if id == "" {
			continue
		}
		if !ident.ValidNodeID(id) {
			return nil, fmt.Errorf("--traffic-nodes wants full node ids (26 characters of a-z and 2-7, as goat2-pen ls --json shows), not %q", id)
		}
		nodes[id] = true
	}
	if len(nodes) > relayserver.MaxTrafficNodes {
		return nil, fmt.Errorf("--traffic-nodes lists %d node ids; at most %d", len(nodes), relayserver.MaxTrafficNodes)
	}
	return nodes, nil
}

func parseEntitlementKeys(flags []string, keysFile string) (map[string]ed25519.PublicKey, error) {
	keys := map[string]ed25519.PublicKey{}
	addKey := func(source, kid, pubB64 string) error {
		kid = strings.TrimSpace(kid)
		pubB64 = strings.TrimSpace(pubB64)
		if kid == "" || len(kid) > 128 {
			return fmt.Errorf("%s: invalid kid %q", source, kid)
		}
		pub, err := ident.DecodeKey(pubB64)
		if err != nil || len(pub) != ed25519.PublicKeySize {
			return fmt.Errorf("%s: kid %q: invalid Ed25519 public key", source, kid)
		}
		if prev, exists := keys[kid]; exists && !bytes.Equal(prev, pub) {
			return fmt.Errorf("%s: duplicate kid %q with conflicting key", source, kid)
		}
		keys[kid] = ed25519.PublicKey(pub)
		return nil
	}
	parseLine := func(source, line string) error {
		kid, pubB64, ok := strings.Cut(line, "=")
		if !ok {
			return fmt.Errorf("%s: want kid=base64url, got %q", source, line)
		}
		return addKey(source, kid, pubB64)
	}
	if keysFile != "" {
		raw, err := os.ReadFile(keysFile)
		if err != nil {
			return nil, fmt.Errorf("--entitlement-keys-file: %w", err)
		}
		trimmed := bytes.TrimSpace(raw)
		if len(trimmed) > 0 && trimmed[0] == '{' {
			var listObj struct {
				Keys []struct {
					Kid string `json:"kid"`
					Pub string `json:"pub"`
					X   string `json:"x"`
				} `json:"keys"`
			}
			if err := json.Unmarshal(trimmed, &listObj); err == nil && len(listObj.Keys) > 0 {
				for _, k := range listObj.Keys {
					pub := k.Pub
					if pub == "" {
						pub = k.X
					}
					if err := addKey("--entitlement-keys-file", k.Kid, pub); err != nil {
						return nil, err
					}
				}
			} else {
				var mapObj map[string]string
				if err := json.Unmarshal(trimmed, &mapObj); err != nil {
					return nil, fmt.Errorf("--entitlement-keys-file: invalid JSON: %w", err)
				}
				for kid, pubB64 := range mapObj {
					if err := addKey("--entitlement-keys-file", kid, pubB64); err != nil {
						return nil, err
					}
				}
			}
		} else {
			sc := bufio.NewScanner(bytes.NewReader(raw))
			for sc.Scan() {
				line := strings.TrimSpace(sc.Text())
				if line == "" || strings.HasPrefix(line, "#") {
					continue
				}
				if err := parseLine("--entitlement-keys-file", line); err != nil {
					return nil, err
				}
			}
			if err := sc.Err(); err != nil {
				return nil, fmt.Errorf("--entitlement-keys-file: %w", err)
			}
		}
		if len(keys) == 0 {
			return nil, errors.New("--entitlement-keys-file contains no keys")
		}
	}
	for _, entry := range flags {
		if err := parseLine("--entitlement-key", entry); err != nil {
			return nil, err
		}
	}
	return keys, nil
}
