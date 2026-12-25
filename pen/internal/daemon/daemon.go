// Package daemon is the pen node: it holds the uplink, answers sessions, keeps the mesh in sync and
// serves the local control socket.
package daemon

import (
	"context"
	"errors"
	"fmt"
	"log"
	"maps"
	randv2 "math/rand/v2"
	"net"
	"net/netip"
	"os"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/magicdns"
	"github.com/goat-si/goat/apps/pen/internal/mdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Options configure a daemon. Zero values pick the production defaults.
type Options struct {
	// CodeJoinTTL bounds a pending code join; zero uses ten minutes.
	CodeJoinTTL time.Duration
	// CodeJoinHelloTimeout bounds the wait for a code joiner's initial hello frame; zero uses five seconds.
	CodeJoinHelloTimeout time.Duration
	// RendezvousTTL is how long one join.code.relay keeps the code join rendezvous open; zero uses ten minutes.
	RendezvousTTL time.Duration
	Store         *state.Store
	Logf          func(format string, args ...any)
	// HostKeyGlob finds the local sshd public keys; "none" disables host key records.
	HostKeyGlob string
	// KnownHosts is the known_hosts file written from the view; "" is state.SSHFilesFor the store's folder, "none"
	// disables it.
	KnownHosts string
	// SyncEvery is an optional periodic push interval (0 disables periodic sync; pushes run on demand
	// and on mesh/uplink events). When > 0, each interval is jittered by +/- 25%.
	SyncEvery time.Duration
	// PushConcurrency caps concurrent member pushes (DefaultPushConcurrency when <= 0).
	PushConcurrency int
	// MaxDeliveries caps concurrent in-flight service deliveries (default 512, clamped to [1, 1024]).
	MaxDeliveries int
	// PushTimeout bounds one push to a member (30 s); a push that runs out of it marks the member
	// offline.
	PushTimeout time.Duration
	// HostKeysEvery is the host key check interval (1 hour).
	HostKeysEvery time.Duration
	// SSHUser is the login name published in hostkeys records; "" reads it from os/user, "none"
	// publishes none.
	SSHUser string
	// OnView runs after known_hosts is rewritten for a new view (pen keeps its ssh config current there).
	OnView func(*mesh.View) error
	// AccountWait bounds the wait for an account joiner's assertion and card (10 s).
	AccountWait time.Duration
	// Announce is the version this node announces in sync hellos (mesh.Version); tests set "-" to
	// act as a v1.0 node, which announces none.
	Announce string
	// RetryAfter waits between registry forget retries (time.After); tests drive it.
	RetryAfter func(time.Duration) <-chan time.Time
	// OnForget, when set, is told each registry forget attempt and whether it stays queued.
	OnForget func(nodeID string, err error, kept bool)
	// Ready is called once the control socket accepts requests.
	Ready func()
	Now   func() time.Time
	// Awake reads a clock that stops while the machine sleeps; a wall clock that ran ahead of it
	// means the machine slept (wake.go). Tests drive it.
	Awake func() time.Duration
	// WakeTicks paces the sleep check (every 5 s when nil); tests drive it.
	WakeTicks <-chan time.Time
	// PresenceEvery spaces the presence syncs a polled dashboard starts (30 s).
	PresenceEvery time.Duration
	// PresenceTimeout bounds each push of a presence refresh (15 s); one that runs out of it marks the
	// member offline.
	PresenceTimeout time.Duration
	// PresenceDone, when set, is told each finished presence sync (tests).
	PresenceDone func()
	// ServiceEnded, when set, is told the id of each service registration once it has ended (tests).
	ServiceEnded func(id string)
	// ClientClosing, when set, runs when the owner of a client session's close starts closing it, before it takes
	// the session's gate (tests).
	ClientClosing func()
	// ClientClosed, when set, runs when that owner has closed the session and its local connection, before it signals
	// the session closed (tests).
	ClientClosed func()
	// RegistrationEnding, when set, runs as a registration's single teardown starts (tests).
	RegistrationEnding func()
	// RegistrationJoining, when set, is told the id when a caller finds a registration's teardown already running,
	// just before it waits for it (tests).
	RegistrationJoining func(id string)
	// Registering, when set, runs after a registration became current and before its holder is answered (tests).
	Registering func()
	// HandshakeContext, when set, derives each incoming handshake's context; a test ends it to drive the handshake
	// deadline's path without waiting 10 s (tests).
	HandshakeContext func(context.Context) context.Context
	// HolderWriting, when set, runs as a holder queue's writer holds write ownership, before it writes (tests).
	HolderWriting func()
	// HolderFilling, when set, runs as a holder line becomes ready to write, on the goroutine that made it ready, before
	// the writer can reach it (tests).
	HolderFilling func()
	// ClientEnded, when set, runs when the goroutine that accepted a confirmed client or pairing session is done with
	// it, after everything that goroutine releases (tests).
	ClientEnded func()
	// ClientRegistering, when set, runs as a confirmed client or pairing session's check takes d.mu (tests).
	ClientRegistering func()
	// ClientConfirmed, when set, runs after a client or pairing handshake confirmed, before its session is
	// registered (tests).
	ClientConfirmed func()
	// ClientsWaiting, when set, is told how many handshakes of dropped keys an applied list waits for, before it
	// waits (tests).
	ClientsWaiting func(handshakes int)
	// PhoneSlots, when set, is told the node-wide count of held phone slots after every change, in order (tests).
	PhoneSlots func(total int)
	// PhoneNow, when set, replaces time.Now for how long a phone has been silent (tests).
	PhoneNow func() time.Time
	// DirectListen, when set, is the address of this node's direct listener (contract "Direct listener", v1.4), for
	// example ":47021"; "" runs none. A listener that cannot start (its port is taken) is logged once and the node
	// runs on its relays. The CLI sets it by default (GOAT2_PEN_DIRECT; cli.DefaultDirectPort).
	DirectListen string
	// DirectPrivatePeersOnly makes the direct listener close, at accept, every TCP connection whose peer is not on a
	// private network (loopback, RFC 1918, link-local, 100.64.0.0/10, fc00::/7): the default listener's rule.
	DirectPrivatePeersOnly bool
	// DirectNow, when set, replaces time.Now for the direct listener's handshake rate limit (tests).
	DirectNow func() time.Time
	// DirectAddrs are IP addresses this node also publishes in its addrs record with the direct listener's port, beside
	// its Tailscale addresses: a fixed LAN address, or loopback in tests. Only stable addresses belong here.
	DirectAddrs []string
	// DirectLAN is the address op direct.set opens when DirectListen names none (":<port>", private peers only).
	DirectLAN string
	// DirectMode "tailnet" starts the node in tailnet mode: listeners on this machine's Tailscale addresses only, with
	// DirectListen's or DirectLAN's port, and no LAN discovery (GOAT2_PEN_DIRECT=tailnet). Anything else leaves the
	// start to DirectListen.
	DirectMode string
	// TailnetEvery is how often tailnet mode reads the interfaces for changed Tailscale addresses (0: 5 s), and
	// DirectSettle how long a changed set must stay unchanged before the listeners and the addrs record follow it
	// (0: 15 s), so interface flaps never re-sign the record.
	TailnetEvery, DirectSettle time.Duration
	// ListenTCP, when set, replaces net.Listen for the direct listeners (tests).
	ListenTCP func(addr string) (net.Listener, error)
	// TailscaleCLI, when set, replaces running Tailscale's CLI for the tailscale serve route of the Windows tailnet
	// backend (tests; serve.go).
	TailscaleCLI func(ctx context.Context, args ...string) ([]byte, error)
	// LANAdviceWindow bounds how long the node waits for a relay uplink before it advises keeping connections on this
	// network on (docs/design/pen-lan-off.md rule 5); 0 means defaultLANAdviceWindow.
	LANAdviceWindow time.Duration
	// InterfaceAddrs, when set, replaces this machine's interface addresses where the addrs record looks for Tailscale
	// ones (tests).
	InterfaceAddrs func() []IfaceAddr
	// DefaultRouteAddr, when set, replaces finding the address this machine's default route sends from, which puts that
	// interface's LAN addresses first (tests; lanaddrs.go).
	DefaultRouteAddr func() (netip.Addr, bool)
	// DirectProbe, when set, replaces the self-probe that checks this node's own listener answers on a LAN address
	// before it is handed out (tests; lanaddrs.go).
	DirectProbe func(ctx context.Context, ap netip.AddrPort) error
	// LANCheckEvery is how often lan mode diagnoses its LAN addresses for status (0: 30 s).
	LANCheckEvery time.Duration
	// OnPushRevoke, when set, is called with no daemon locks held during account deletion, logout,
	// member/device revocation, node leave, and dropped service clients to revoke push device
	// registrations remotely.
	OnPushRevoke func(ctx context.Context, accountID string, deviceIDs []string) error
	// ZeroRelayAnonymous gates relay uplinks so anonymous nodes (no active local account or
	// entitlement) open zero relay uplinks at boot and after logout or account deletion.
	ZeroRelayAnonymous bool
	// StrictRelayEntitlement requires an entitlement permitting relay uplinks.
	StrictRelayEntitlement bool
	// ReachEvery is how often a signed-out node rechecks whether it is meant to be reached (reach.go); 0 is 30 s.
	ReachEvery time.Duration
	// ReplacedBackoff and ReplacedMaxBackoff pace an uplink's next dial after its relay replaced it (4409); zero uses
	// DefaultReplacedBackoff and DefaultReplacedMaxBackoff (tests shorten them).
	ReplacedBackoff, ReplacedMaxBackoff time.Duration
	// MDNSDisabled turns off LAN mDNS advertising and browsing (tests).
	MDNSDisabled bool
	// MDNSTransport, when set, replaces the default IPv4 multicast UDP socket for mDNS (tests).
	MDNSTransport func() (mdns.Transport, net.Addr, error)
	// MDNSBrowseEvery sets the periodic mDNS browse interval (30 s when <= 0).
	MDNSBrowseEvery time.Duration
	// MDNSBrowseWindow bounds each active mDNS browse window (2 s when <= 0).
	MDNSBrowseWindow time.Duration
	// RevocationMaxEntries and RevocationDefaultTTL configure the daemon's bounded revocation cache (0 means defaults).
	RevocationMaxEntries int
	RevocationDefaultTTL time.Duration
	// RevocationStreamIdleTimeout bounds how long WatchRevocationStream waits without receiving
	// any event or keepalive frame before closing and reconnecting (0 means DefaultRevocationStreamIdleTimeout).
	RevocationStreamIdleTimeout time.Duration
	// OnRevocationStoreFull, when set, is called when a revocation cannot be inserted because the
	// bounded revocation cache is full of unexpired entries.
	OnRevocationStoreFull func(RevocationEvent)
	// OnRevocationStreamConnected, when set, is called once WatchRevocationStream completes its initial sync (tests).
	OnRevocationStreamConnected func()
	// EntitlementRefreshMinBackoff / MaxBackoff / Lead tune proactive & 403-triggered entitlement
	// refresh cadence (defaults: 10s / 5m / 5m; tests shorten them).
	EntitlementRefreshMinBackoff time.Duration
	EntitlementRefreshMaxBackoff time.Duration
	EntitlementRefreshLead       time.Duration
	// OnEntitlementRefresh, when set, is called after each POST /v1/entitlement/refresh attempt (tests).
	OnEntitlementRefresh func(err error)
	// FallbackRelays returns the relays this build may dial beyond the configured ones (the CLI passes relays.List);
	// nil turns relay recovery off (relayrecovery.go).
	FallbackRelays func() []string
	// RelayFallbackAfter is how long no configured or learned uplink may be up before fallback uplinks open; zero
	// uses defaultRelayFallbackAfter.
	RelayFallbackAfter time.Duration
	// UplinkRenewGap is the pause between two relays' uplink renewals after an entitlement refresh, and
	// UplinkRenewTimeout bounds the wait for a relay to take a renewed uplink (uplink_renew.go); zero uses the
	// defaults (tests shorten them).
	UplinkRenewGap, UplinkRenewTimeout time.Duration
	// UplinkInBandTimeout bounds the wait for a relay's answer to an in-band renewal; zero uses the default (tests).
	UplinkInBandTimeout time.Duration
	// HandoverAfter times the wait for the old uplink's 4409 in a renewal (time.After); tests drive it.
	HandoverAfter func(time.Duration) <-chan time.Time
	// HasHostPhones, when set, reports whether the host's <data_dir>/mesh/phones.json currently lists paired phones
	// (fail-closed T2 guard for solo mesh transitions even before service.register).
	HasHostPhones func() bool
	// AccountJoinRetry, AccountJoinPatience, and AccountJoinInitialWait tune background account-join retries (tests).
	AccountJoinRetry       time.Duration
	AccountJoinPatience    time.Duration
	AccountJoinInitialWait time.Duration
	// AccountCheckPending is how often a waiting machine asks what became of its request (tests).
	AccountCheckPending time.Duration
	// FleetResetConfirmWait is how long one fleet reset request waits for the person to confirm the sign-in (tests).
	FleetResetConfirmWait time.Duration
	// AllowLoopbackTempWebOrigin allows loopback HTTP origins for TempWebGrantV1 in tests / dev mode.
	AllowLoopbackTempWebOrigin bool
}

// Daemon is one running node.
type Daemon struct {
	opt    Options
	st     *state.Store
	id     *ident.Identity
	nodeID string

	// leaving is set while a leave runs: a second one is refused instead of running beside it.
	leaving atomic.Bool
	// accountDeleting is set while DeleteAccountCascade runs: rejects concurrent deletes and new account joins.
	accountDeleting atomic.Bool

	cfgMu sync.Mutex
	// cfgSave, versionsSave and acctSave serialize persistence of config.json, versions.json, and
	// account_state.json/entitlement.token from snapshot to file.
	cfgSave, versionsSave, acctSave sync.Mutex
	// acctGen counts sign-ins/logouts/mesh changes on this node; acctSave guards writes and
	// acctGenAtomic mirrors it for lock-free reads inside mesh store callbacks.
	acctGen       uint64
	acctGenAtomic atomic.Uint64
	// logoutMu runs account sign-outs one at a time (accountLogout); taken before acctSave.
	logoutMu sync.Mutex
	// loginFlights runs one completion per device code (login_flight.go).
	loginFlights deviceLoginFlights
	// fleetResets and displaced are this machine's side of a fleet reset: doing one, and being removed by one
	// (fleet_reset.go).
	fleetResets fleetResets
	displaced   displacedState
	// acctJoinMu guards the single generation-fenced background account-join worker (account_join.go).
	acctJoinMu sync.Mutex
	acctJoin   accountJoinController
	cfg        state.Config
	// learned are the relays recovery learned (relayrecovery.go), guarded by cfgMu like cfg.
	learned []string

	direct    directState
	lanProbes lanProbes
	codeJoins codeJoinBook
	// rendezvous is the code join rendezvous on the relays while the host keeps it open (codejoin_relay.go).
	rendezvous rendezvousBook
	// joiningOut is 1 while this node runs an outgoing join (invite or code, beginOutgoingJoin): it admits nobody,
	// binds no account and adopts no other mesh meanwhile, so the one-member mesh it is about to replace stays as it is.
	joiningOut atomic.Int32
	// admitMu is held by every invite and code admission while it runs, by bindings and adoptions while they commit,
	// and by an outgoing join only around its own (local) adoption and once, empty, to wait out admissions under way.
	admitMu sync.Mutex
	// accountAdmissions counts account sessions and approvals under way, which an outgoing join waits out at its start.
	accountAdmissions atomic.Int32

	mdnsMu sync.Mutex
	mdns   *mdnsState
	// relayReachedUp is set when any relay uplink reaches "up" during this run (lanadvice.go).
	relayReachedUp atomic.Bool
	// relayLastUp is when a relay uplink was last usable: reached or left "up" (Unix nanoseconds, 0 for never or since a
	// deletion hold or deletion start).
	relayLastUp atomic.Int64
	// lanAdvice is this run's migration advice ("off" or "lan"; "" while undecided), under mu (lanadvice.go).
	lanAdvice string

	// addrsMu orders addrs checks; addrsSigned is the list last signed and its mesh (addrs.go).
	addrsMu     sync.Mutex
	addrsSigned *signedAddrs
	addrsOnFile bool
	// addrsUnsaved marks addrsSigned as a record mesh.json did not save: kept off addrs.json.
	addrsUnsaved bool

	meshMu  sync.RWMutex
	store   *mesh.Store
	invites *mesh.Invites
	pending *pendingBook
	forgets *forgetBook
	// roomKeys is the mesh-replicated account room key with its phone and member revocations
	// (account_room_key.go).
	roomKeys *roomKeyBook
	// tempWeb tracks ephemeral temporary web sessions and durable revocations/replay guards (temp_web.go).
	tempWeb *tempWebBook

	// accept receives the sessions of every uplink; slots holds one uplink per relay.
	accept chan relay.Conn
	upMu   sync.Mutex
	slots  []*uplinkSlot
	halted string // set once the uplinks are down for good ("stopped", "left")
	// fallbackOn is set while the fallback uplinks are open (relayrecovery.go); upMu guards it.
	fallbackOn bool
	runCtx     context.Context
	// renewing are the renewal uplinks waiting for their relay (uplink_renew.go), under upMu. renewMu guards
	// renewCancel and renewDone, the cancel and end of the renewal run under way (a later one cancels and waits for it).
	renewing []*uplinkSlot
	// renewAbandoned is when this node last gave up a renewal uplink to each relay URL, under upMu (uplink_renew.go).
	renewAbandoned map[string]time.Time
	renewMu        sync.Mutex
	renewCancel    context.CancelFunc
	renewDone      chan struct{}

	mu       sync.Mutex
	sessions map[uint64]*live
	nextLive uint64
	watchers map[chan []byte]struct{}
	// snapWatchers follow watch.snapshot; snapGen is the generation of the last published snapshot; snapRelays are
	// the relays it carries (guarded by d.mu, written under relaysMu).
	snapWatchers map[chan []byte]struct{}
	snapGen      uint64
	snapRelays   []SnapshotRelay
	relaysMu     sync.Mutex
	seen         map[string]seenInfo
	// versions is what each peer (by Noise key) announced in its last sync hello, kept in
	// versions.json so an offline member's last announcement still counts.
	versions map[string]string
	// acct are the running kind 0x04 sessions, oldest first.
	acct []*acctSlot
	// localAcct holds cached local account identities, push devices, and sensitive key copies
	// cleared and zeroed by DeleteAccountCascade.
	localAcct *LocalAccountState
	// Counts are ephemeral and scoped to the account that supplied them (guarded by mu). countsTried is the account
	// the refresh loop already refreshed once to learn them (entitlementCountsWanted).
	countAccountID            string
	activeHosts, activePhones *int
	countsTried               string
	// vouchRun is held for a whole vouchMembers pass (outermost, before acctSave): a pass reconciles away journal
	// entries for members no longer in the view, so a second pass must not run while another's request is in flight.
	vouchRun         sync.Mutex
	vouchMu          sync.Mutex
	vouchState       meshVouchFile
	vouchLoaded      bool
	vouchPoke        chan struct{}
	vouchViewChanged atomic.Bool
	// inviteWait holds the callers waiting on an invite's join.
	inviteWait map[string]chan joinOutcome
	// boundCreated, when set, runs after a bound invite is made and before its waiter is registered (tests).
	boundCreated func(id string)
	// afterVouch is a test seam between a successful registry response and the membership recheck.
	afterVouch func(nodeID string)
	// pushFunc, when set, replaces d.push inside pushWithin (tests).
	pushFunc func(context.Context, mesh.Member, time.Duration) string
	// allowLoopbackCodeJoin permits loopback join.code targets in package daemon tests only.
	allowLoopbackCodeJoin bool
	// magicDNS resolves and dials a join.code MagicDNS address; nil is magicdns.Dialer's defaults (tests replace it).
	magicDNS *magicdns.Dialer
	// codeJoinDial, when set by package daemon tests, replaces the TCP dialer used for /v1/node discovery.
	codeJoinDial func(ctx context.Context, network, addr string) (net.Conn, error)
	lastView     *mesh.View
	// saveErr is the last mesh save's error (nil once a save succeeds), shown by goat2-pen ls.
	saveErr error
	// hostKeysErr names the sshd key files the last host key check could not read, shown by goat2-pen ls.
	hostKeysErr string
	// traffic counts stream bytes per member and relay for the last 24 hours, in memory only (traffic.go).
	traffic *trafficWindow

	// svc holds the registered local services (services.go).
	svc serviceBook
	// phoneAdmits holds queued mobile OAuth phone admission requests (phone_account_admit.go).
	phoneAdmits       phoneAdmitBook
	phoneAdmitSlotsMu sync.Mutex
	phoneAdmitSlots   int

	// controlSlots holds one token per open control connection (serveControl).
	controlSlots chan struct{}
	// dialSlots holds one token per open service stream (op service.dial, servicedial.go).
	dialSlots         chan struct{}
	entRefreshCh      chan struct{}
	entAuthRejectedCh chan struct{}
	// entRefreshPokes counts the pokes of the entitlement refresh loop (tests).
	entRefreshPokes atomic.Uint64

	khMu sync.Mutex
	// sshUser is published in this node's hostkeys records.
	sshUser string

	// dash is the running dashboard (nil when none); dashClosed refuses new ones once Run ends.
	dashMu     sync.Mutex
	dash       *dashboard
	dashClosed bool

	// offline remembers which relays just answered that a member is offline, for op service.dial (offline_dial.go).
	offline *pathrace.OfflineMemory
	// pushed is what each member's last push carried (push_book.go).
	pushed pushBook

	// presence paces the syncs a polled dashboard starts so its online column stays true.
	presenceMu      sync.Mutex
	presenceAt      time.Time
	presenceRunning bool

	// revocations, ownerGuard, and tokenSessions enforce instant JWT revocations and the 1-slot
	// canonical owner lineage invariant (revocation.go, owner_lineage.go).
	revocations      *RevocationCache
	ownerGuard       *OwnerLineageGuard
	tokenMu          sync.Mutex
	tokenSessions    map[uint64]TokenSession
	nextTokenSess    uint64
	revSubs          map[chan RevocationEvent]struct{}
	revStreamWatched atomic.Bool
	revStreamSynced  atomic.Bool
	revStreamCurMu   sync.Mutex
	revStreamEpoch   string
	revStreamLastID  uint64
	revStreamResyncs atomic.Uint64

	stopOnce sync.Once
	stopCh   chan struct{}
	// reach wakes reachLoop when something that decides a signed-out node's reachability changed (pokeReach).
	reach chan struct{}
	// deletionHold keeps a gated node's uplinks down after its account deletion until a sign-in (account.go).
	deletionHold atomic.Bool
	// testHooks pause the daemon at points tests interleave with (nil outside tests).
	testHooks struct {
		holdLift            atomic.Pointer[func()] // a sign-in's reconcile is about to lift the deletion hold
		deleteBeforeUplinks atomic.Pointer[func()] // a deletion cleared local state and is about to disconnect
		signOutRequest      atomic.Pointer[func()] // a pending request's sign-out is about to take acctSave
	}
	// reachChecks counts reachLoop's rechecks (tests wait on it instead of sleeping).
	reachChecks atomic.Int64
	// signOutChecks counts signOutLoop's checks (tests wait on it instead of sleeping).
	signOutChecks atomic.Int64
	// recoveryTicks counts relayRecoveryLoop's checks (tests wait on it instead of sleeping).
	recoveryTicks atomic.Int64
	meters        meterBook
	exitErr       error
	wg            sync.WaitGroup
}

// spawn runs f in a goroutine that Run waits for before it returns.
func (d *Daemon) spawn(f func()) {
	d.wg.Add(1)
	go func() {
		defer d.wg.Done()
		f()
	}()
}

type live struct {
	remote string // Noise static, base64url
	sec    *session.Secure
	// deferred is set on the mesh session that carried its own peer's revoke; it closes itself
	// after its done.
	deferred bool
	// dial marks a service stream a program opened through op service.dial; it also closes when this node is no
	// longer a member of its own view (a pipe closes on its own node's revoke).
	dial bool
	// abort, when set, ends a service.dial stream from outside (its session and its socket); a sweep that closes the
	// session runs it too.
	abort func()
	// client marks a session from a key that is not a member, admitted under reg (contract "Service clients"); k is
	// its key in d.sessions.
	client bool
	reg    *serviceReg
	k      uint64
	// inv is the burned invite of a pairing session (nil for a listed client); slot is its phone slot, returned by
	// the close owner.
	inv  *serviceInvite
	slot *phoneSlot
	// activity tells whether the phone of a client session is still there (nil for others).
	activity *clientActivity
	// accountVerified marks a same-account browser client admitted via a login.Assertion in message 1
	// (not listed in reg.clients); clientID is its derived "web-acct:<16 hex>" identifier.
	accountVerified bool
	clientID        string
	// tempWeb marks an ephemeral temporary web session admitted via a mobile-signed TempWebGrantV1
	// (mutually exclusive with accountVerified and listed phones).
	tempWeb *TempWebSession
	// gate orders a client delivery's commit and identity line before its close; closing, closed and conn are
	// guarded by d.mu (clients.go).
	gate    sync.Mutex
	closing bool
	closed  chan struct{}
	conn    net.Conn
}

type seenInfo struct {
	At     time.Time
	Online bool
	// Relay carried the member's last session with this node.
	Relay string
	// sightings counts how often the member was seen online (noteDialOffline).
	sightings uint64
}

// LeftMarker is written by goat2-pen leave; goat2-pen up --foreground (a service restart) then refuses to start.
const LeftMarker = "left"

// DownMarker is written when the daemon receives op "stop" (goat2-pen down); supervisors check it before
// restarting the daemon so it stays down until goat2-pen up clears it.
const DownMarker = "down"

// ErrNoIdentity means goat2-pen up has not run in this state directory.
var ErrNoIdentity = errors.New("no identity in this state directory; run goat2-pen up")

// New loads the node from its state directory. The identity and mesh must exist.
func New(opt Options) (*Daemon, error) {
	if opt.Store == nil {
		return nil, errors.New("daemon: no state store")
	}
	if opt.Logf == nil {
		opt.Logf = log.Printf
	}
	if opt.HostKeyGlob == "" {
		opt.HostKeyGlob = defaultHostKeyGlob()
	}
	if opt.HostKeysEvery == 0 {
		opt.HostKeysEvery = time.Hour
	}
	if opt.PresenceEvery == 0 {
		opt.PresenceEvery = 30 * time.Second
	}
	if opt.PresenceTimeout == 0 {
		opt.PresenceTimeout = 15 * time.Second
	}
	if opt.Now == nil {
		opt.Now = time.Now
	}
	if opt.Awake == nil {
		opt.Awake = awakeClock()
	}
	if opt.KnownHosts == "" {
		opt.KnownHosts = state.SSHFilesFor(opt.Store.Dir).KnownHosts
	}
	st := opt.Store
	id, err := st.LoadIdentity()
	if errors.Is(err, os.ErrNotExist) {
		return nil, ErrNoIdentity
	}
	if err != nil {
		return nil, err
	}
	cfg, err := st.LoadConfig()
	if err != nil {
		return nil, err
	}
	if err := CheckConfig(cfg); err != nil {
		return nil, err
	}
	store, err := mesh.Load(st)
	if err != nil {
		return nil, fmt.Errorf("mesh: %w", err)
	}
	store.SetSelf(ident.B64.EncodeToString(id.SignPub))
	invites, err := mesh.LoadInvites(st)
	if err != nil {
		return nil, err
	}
	pending, err := loadPending(st)
	if err != nil {
		return nil, err
	}
	versions, err := loadVersions(st)
	if err != nil {
		return nil, err
	}
	forgets, err := loadForgets(st)
	if err != nil {
		return nil, err
	}
	d := &Daemon{
		opt: opt, st: st, id: id, nodeID: id.NodeID(), cfg: cfg, store: store, invites: invites, pending: pending, forgets: forgets,
		roomKeys: loadRoomKeyBook(st, id.NodeID(), opt.Logf),
		tempWeb:  loadTempWebBook(st, opt.Logf),
		sessions: map[uint64]*live{}, watchers: map[chan []byte]struct{}{}, snapWatchers: map[chan []byte]struct{}{}, snapGen: 1,
		seen:     map[string]seenInfo{},
		versions: versions, inviteWait: map[string]chan joinOutcome{}, stopCh: make(chan struct{}), reach: make(chan struct{}, 1),
		entRefreshCh: make(chan struct{}, 1), entAuthRejectedCh: make(chan struct{}, 1),
		vouchPoke: make(chan struct{}, 1),
	}
	d.svc.onPhones = opt.PhoneSlots
	d.svc.maxDeliveries = clampMaxDeliveries(opt.MaxDeliveries)
	d.loginFlights.loadStarts(st, d.now(), opt.Logf)
	d.loadFleetDisplaced()
	switch opt.SSHUser {
	case "":
		d.sshUser = LoginUser()
	case "none":
	default:
		if !mesh.ValidUser(opt.SSHUser) {
			return nil, fmt.Errorf("invalid ssh user %q", opt.SSHUser)
		}
		d.sshUser = opt.SSHUser
	}
	d.accept = make(chan relay.Conn, relay.MaxSessions)
	d.offline = pathrace.NewOfflineMemory(d.now, opt.Awake)
	d.traffic = newTrafficWindow(d.now)
	d.revocations = NewRevocationCache(opt.RevocationMaxEntries, opt.RevocationDefaultTTL, d.now)
	d.ownerGuard = NewOwnerLineageGuard(d.now)
	d.tokenSessions = map[uint64]TokenSession{}
	d.revSubs = map[chan RevocationEvent]struct{}{}
	d.lastView = store.View()
	// Fail closed: a hold file this cannot rule out (present, or unreadable) holds.
	if _, err := os.Stat(st.Path(accountDeletedHoldFile)); !errors.Is(err, os.ErrNotExist) {
		d.deletionHold.Store(true)
		if err != nil {
			opt.Logf("%s: %v (holding the relay uplinks)", accountDeletedHoldFile, err)
		}
	}
	d.loadLocalAccountState()
	loadLearnedRelays(d)
	_, _, _ = d.ownerGuard.ReconcileView(d.lastView)
	return d, nil
}

// NodeID is this node's id.
func (d *Daemon) NodeID() string { return d.nodeID }

func (d *Daemon) mesh() *mesh.Store {
	d.meshMu.RLock()
	defer d.meshMu.RUnlock()
	return d.store
}

// meshAndBook is the current store and invite book, read together so a mesh replacement cannot come between them.
func (d *Daemon) meshAndBook() (*mesh.Store, *mesh.Invites) {
	d.meshMu.RLock()
	defer d.meshMu.RUnlock()
	return d.store, d.invites
}

func (d *Daemon) view() *mesh.View { return d.mesh().View() }

func (d *Daemon) inviteBook() *mesh.Invites {
	d.meshMu.RLock()
	defer d.meshMu.RUnlock()
	return d.invites
}

// relays is the node's relay list.
func (d *Daemon) relays() []string {
	d.cfgMu.Lock()
	defer d.cfgMu.Unlock()
	return d.cfg.RelayList()
}

// relayURL is the first relay (shown where one relay is expected).
func (d *Daemon) relayURL() string {
	if r := d.relays(); len(r) > 0 {
		return r[0]
	}
	return ""
}

func (d *Daemon) now() time.Time { return d.opt.Now() }

// phoneNow is the monotonic clock of phones' silence (activity.go).
func (d *Daemon) phoneNow() time.Time {
	if d.opt.PhoneNow != nil {
		return d.opt.PhoneNow()
	}
	return time.Now()
}

// Run serves until ctx ends, the daemon is stopped, or the node leaves.
func (d *Daemon) Run(ctx context.Context) error {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	d.upMu.Lock()
	d.runCtx = ctx
	d.upMu.Unlock()
	unlock, err := d.lockDaemon()
	if err != nil {
		return err
	}
	defer unlock()
	ln, err := d.listenControl()
	if err != nil {
		return err
	}
	defer func() {
		ln.Close()
		os.Remove(d.st.Path("control.sock"))
	}()
	// After the socket exists and before the first uplink: a goat2-pen logout that found no socket left this request
	// (signout.go), and this daemon loaded its account in New, maybe before that logout ran.
	d.honourSignOutRequest(ctx)
	started := d.now()
	d.writeDaemonJSON(started)
	// A redirect file left by a daemon that died holds a token nobody serves.
	os.Remove(d.st.Path(DashboardFile))
	d.capLog()
	d.pruneInvites()
	// Uplinks first: startUplinks publishes the relay list before any control request, so no snapshot lacks it.
	d.startUplinks()
	d.spawn(func() { d.serveControl(ctx, ln) })
	d.spawn(func() { d.acceptLoop(ctx) })
	d.startDirect(ctx)
	d.startupMDNS(ctx)
	d.spawn(func() { d.lanAdviceLoop(ctx) })
	d.spawn(func() { d.addrsLoop(ctx) })
	d.spawn(func() { d.relayRecoveryLoop(ctx) })
	if d.opt.SyncEvery > 0 {
		d.spawn(func() { d.everyJittered(ctx, d.opt.SyncEvery, func() { d.pushPeriodic(ctx) }) })
	}
	d.spawn(func() {
		d.every(ctx, logCapEvery, func() {
			d.capLog()
			d.pruneInvites()
			d.retrySave()
			d.expireTempWebSessions()
		})
	})
	d.spawn(func() { d.hostKeysLoop(ctx) })
	d.spawn(func() { d.forgetLoop(ctx) })
	d.spawn(func() { d.wakeLoop(ctx) })
	d.spawn(func() { d.reachLoop(ctx) })
	d.spawn(func() { d.signOutLoop(ctx) })
	d.spawn(func() { d.entitlementRefreshLoop(ctx) })
	d.spawn(func() { d.meshVouchLoop(ctx) })
	d.writeKnownHosts()
	if d.opt.Ready != nil {
		d.opt.Ready()
	}
	select {
	case <-ctx.Done():
	case <-d.stopCh:
	}
	d.stopDashboard(true)
	d.endDirect()
	d.stopMDNS()
	d.stopUplinks("stopped")
	cancel()
	ln.Close()
	d.wg.Wait()
	os.Remove(d.st.Path("daemon.json"))
	return d.exitErr
}

// Stop ends Run.
func (d *Daemon) Stop() {
	d.stopOnce.Do(func() {
		d.cancelAccountJoinNonBlocking(false)
		close(d.stopCh)
	})
}

// lockDaemon holds daemon.lock for the daemon's lifetime so only one runs per state directory.
func (d *Daemon) lockDaemon() (func(), error) {
	release, err := state.TryLock(d.st.Path("daemon.lock"))
	if errors.Is(err, state.ErrLocked) {
		return nil, errors.New("a pen daemon is already running for this state directory")
	}
	return release, err
}

type daemonJSON struct {
	PID     int    `json:"pid"`
	Started int64  `json:"started"`
	Uplink  string `json:"uplink"`
}

func (d *Daemon) writeDaemonJSON(started time.Time) {
	if err := d.st.WriteJSON("daemon.json", daemonJSON{PID: os.Getpid(), Started: started.UnixMilli(), Uplink: d.uplinkState()}, 0o600); err != nil {
		d.opt.Logf("daemon.json: %v", err)
	}
}

// uplinkSlot is the uplink to one relay.
type uplinkSlot struct {
	url string
	// source is "" for a configured relay, else relaySourceLearned or relaySourceFallback; upMu guards it.
	source string
	up     *relay.Uplink
	cancel context.CancelFunc
	mu     sync.Mutex
	state  string
	rtt    time.Duration
	rttAt  time.Time
	// dialed is the digest of the entitlement token the slot's last dial sent (uplink_renew.go); mu guards it.
	dialed [32]byte

	// connected follows the uplink's own OnState, whatever is published for it.
	connected atomic.Bool
	// retired is set once the slot was replaced or given up by a renewal: its late callbacks change nothing.
	retired atomic.Bool
	// renews is the slot this one replaces once its relay took it (a renewal uplink, uplink_renew.go); nil otherwise.
	renews atomic.Pointer[uplinkSlot]
	// renewal is the renewal uplink under way for this slot; replacedDuringRenewal records that the relay replaced
	// this slot's socket (4409) meanwhile, which is the relay taking the renewal uplink.
	renewal               atomic.Pointer[uplinkSlot]
	replacedDuringRenewal atomic.Bool
	// lostDuringRenewal records that this slot's socket ended during its renewal for any other reason than a 4409.
	lostDuringRenewal atomic.Bool
	// takesOver is set on a renewal uplink until it first came up: renewSlot decides whom that first up is news to.
	takesOver atomic.Bool
	// oldEnded closes on a renewal uplink once the socket it renews has ended, by its 4409 or otherwise. What the end
	// was (replacedDuringRenewal, lostDuringRenewal) is recorded before.
	oldEnded     chan struct{}
	oldEndedOnce sync.Once
	// taken closes once the relay took this renewal uplink: its first pong, or the 4409 the old socket got for it.
	taken     chan struct{}
	takenOnce sync.Once
	// dropped closes when a restart of the uplinks ended this renewal uplink before its relay took it.
	dropped     chan struct{}
	droppedOnce sync.Once
}

func (sl *uplinkSlot) set(state string) {
	sl.mu.Lock()
	sl.state = state
	sl.mu.Unlock()
}

func (sl *uplinkSlot) get() string {
	sl.mu.Lock()
	defer sl.mu.Unlock()
	return sl.state
}

func (sl *uplinkSlot) setRTT(rtt time.Duration, at time.Time) {
	sl.mu.Lock()
	sl.rtt, sl.rttAt = rtt, at
	sl.mu.Unlock()
}

func (sl *uplinkSlot) setDialed(digest [32]byte) {
	sl.mu.Lock()
	sl.dialed = digest
	sl.mu.Unlock()
}

func (sl *uplinkSlot) dialedDigest() [32]byte {
	sl.mu.Lock()
	defer sl.mu.Unlock()
	return sl.dialed
}

func (sl *uplinkSlot) markTaken() { sl.takenOnce.Do(func() { close(sl.taken) }) }

func (sl *uplinkSlot) markOldEnded() { sl.oldEndedOnce.Do(func() { close(sl.oldEnded) }) }

func (sl *uplinkSlot) markDropped() { sl.droppedOnce.Do(func() { close(sl.dropped) }) }

// startUplinks (re)connects one uplink per relay, unless ZeroRelayAnonymous gates anonymous mode.
func (d *Daemon) startUplinks() {
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	allowed := d.allowRelayUplinks()
	d.upMu.Lock()
	if d.runCtx == nil || d.halted == "stopped" || d.halted == "left" {
		d.upMu.Unlock()
		return
	}

	for _, sl := range d.slots {
		sl.cancel()
	}
	d.cancelRenewalsLocked()
	if !allowed {
		d.slots = nil
		if d.halted == "" {
			d.halted = "anonymous"
		}
		d.upMu.Unlock()
		d.publishRelaysLocked()
		return
	}
	// Under relaysMu, like the deletion's disconnect: a recheck that decided before a deletion cannot reopen behind it,
	// and after one only a sign-in reopens (deletionHolds reads no halt label).
	if d.deletionHolds() {
		d.slots = nil
		d.halted = "account-deleted"
		d.upMu.Unlock()
		d.publishRelaysLocked()
		return
	}
	d.slots, d.halted = nil, ""
	plan := d.relayPlan()
	for _, url := range plan.configured {
		d.addSlotLocked(url, "")
	}
	for _, url := range plan.learned {
		d.addSlotLocked(url, relaySourceLearned)
	}
	if d.fallbackOn {
		for _, url := range plan.fallback {
			d.addSlotLocked(url, relaySourceFallback)
		}
	}
	d.upMu.Unlock()
	d.publishRelaysLocked()
}

// addSlotLocked starts one uplink to url (upMu held, runCtx set).
func (d *Daemon) addSlotLocked(url, source string) {
	d.slots = append(d.slots, d.newSlotLocked(url, source, nil))
}

// newSlotLocked starts one uplink to url without listing it (upMu held, runCtx set). renews, when set, is the slot a
// renewal replaces (uplink_renew.go): until the swap, that slot's replacement by this uplink is not reported as one.
func (d *Daemon) newSlotLocked(url, source string, renews *uplinkSlot) *uplinkSlot {
	ctx, cancel := context.WithCancel(d.runCtx)
	sl := &uplinkSlot{url: url, source: source, cancel: cancel, state: "connecting", taken: make(chan struct{}),
		dropped: make(chan struct{}), oldEnded: make(chan struct{})}
	if renews != nil {
		sl.renews.Store(renews)
		sl.takesOver.Store(true)
		renews.replacedDuringRenewal.Store(false)
		renews.lostDuringRenewal.Store(false)
		// The mark first, then the look: a loss before the mark shows in connected, one after it reaches OnState's
		// renewal branch.
		renews.renewal.Store(sl)
		if !renews.connected.Load() {
			renews.lostDuringRenewal.Store(true)
		}
	}
	sl.up = relay.NewUplinkInto(url, d.id, d.accept)
	sl.up.Entitlement = func() string {
		tok := d.entitlementToken()
		sl.setDialed(tokenDigest(tok))
		return tok
	}
	sl.up.OnAuthRejected = d.onUplinkAuthRejected
	sl.up.OnNotLiveMember = func() {
		if sl.retired.Load() {
			return
		}
		d.setUplinkState(sl, "parked")
		d.opt.Logf("%s: relay says not-live-member; parking this uplink (direct sessions stay up)", url)
	}
	sl.up.Logf = func(format string, args ...any) {
		if sl.retired.Load() || sl.renewal.Load() != nil {
			// A socket a renewal is replacing: its 4409 and close are the handover, not news.
			return
		}
		d.opt.Logf(url+": "+format, args...)
	}
	sl.up.OnState = func(up bool) {
		sl.connected.Store(up)
		if sl.retired.Load() {
			return
		}
		if fresh := sl.renewal.Load(); !up && fresh != nil {
			// Most likely the relay replacing this socket with the renewal uplink (OnReplaced follows); renewSlot
			// settles the state.
			if !sl.up.Replaced() {
				sl.lostDuringRenewal.Store(true)
				fresh.markOldEnded()
			}
			return
		}
		d.onUplink(sl, up)
	}
	sl.up.OnPong = func(rtt time.Duration) {
		sl.setRTT(rtt, d.now())
		if sl.renews.Load() != nil {
			// The relay answers a ping only after the authentication answer sent before it.
			sl.markTaken()
		}
	}
	sl.up.ReplacedBackoff, sl.up.ReplacedMaxBackoff = d.replacedBackoff()
	sl.up.OnReplaced = func(retryIn time.Duration) {
		if sl.retired.Load() {
			return
		}
		if fresh := sl.renewal.Load(); fresh != nil {
			sl.replacedDuringRenewal.Store(true)
			fresh.markOldEnded()
			fresh.markTaken()
			return
		}
		if d.takeAbandonedRenewal(url) {
			// The relay took a renewal uplink this node had already given up, and that socket is closed: the relay has
			// no uplink for the node now, so this one dials again at once instead of waiting out the replaced backoff.
			d.opt.Logf("%s: the relay took a renewal uplink this node had given up; dialing again at once", url)
			d.setUplinkState(sl, "connecting")
			sl.up.Redial()
			return
		}
		d.opt.Logf("%s: uplink replaced by another pen for this node (4409); dialing again in %v", url, retryIn.Round(time.Second))
		d.setUplinkState(sl, "replaced")
		d.writeDaemonJSON(d.now())
	}
	d.spawn(func() {
		// With ReplacedBackoff set, Run outlives a 4409 and returns only when ctx ends (the slot is cancelled).
		sl.up.Run(ctx)
	})
	return sl
}

// Defaults for an uplink's next dial after a 4409 (contract "Node side of the uplink"): a node that a stale socket
// or a brief overlap replaced is back within about 10 s, and two nodes that share an identity each dial at most about
// once a minute.
const (
	DefaultReplacedBackoff    = 10 * time.Second
	DefaultReplacedMaxBackoff = 60 * time.Second
)

func (d *Daemon) replacedBackoff() (time.Duration, time.Duration) {
	lo, hi := d.opt.ReplacedBackoff, d.opt.ReplacedMaxBackoff
	if lo <= 0 {
		lo = DefaultReplacedBackoff
	}
	if hi <= 0 {
		hi = DefaultReplacedMaxBackoff
	}
	return lo, max(lo, hi)
}

// reconcileAccountUplinks aligns active uplinks with the current account/entitlement state.
// Must be called with no daemon locks held (preserves relaysMu -> upMu -> d.mu order).
func (d *Daemon) reconcileAccountUplinks(entChanged bool) {
	allowed := d.allowRelayUplinks()
	d.upMu.Lock()
	running := d.runCtx != nil
	halted := d.halted
	hasSlots := len(d.slots) > 0
	d.upMu.Unlock()
	if !running || halted == "stopped" || halted == "left" {
		return
	}
	if !allowed {
		if halted != "" {
			return // already halted (stopUplinks keeps the cancelled slots); its reason stays what set it
		}
		d.relaysMu.Lock()
		d.stopUplinks("anonymous")
		d.publishRelaysLocked()
		d.relaysMu.Unlock()
		return
	}
	if !hasSlots || halted != "" {
		d.startUplinks()
		return
	}
	if entChanged {
		d.redialUplinks()
	}
}

// setUplinkState sets one uplink's state and publishes the relays, in one step (contract "Snapshot watch").
func (d *Daemon) setUplinkState(sl *uplinkSlot, state string) {
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	d.setUplinkStateLocked(sl, state)
}

// setUplinkStateLocked is setUplinkState with relaysMu held.
func (d *Daemon) setUplinkStateLocked(sl *uplinkSlot, state string) {
	wasUp := sl.get() == "up"
	sl.set(state)
	usable := d.slotConfigured(sl) && !d.deletionHolds()
	if state == "up" && usable {
		// Latched at the transition, so a relay that comes up and drops between two looks still counts (lanadvice.go).
		// A slot no longer configured (a late callback) never counts, nor does an up while a deletion hold is on;
		// relaysMu orders this with slot changes, holds and the advice.
		d.relayReachedUp.Store(true)
		d.relayLastUp.Store(time.Now().UnixNano())
	} else if wasUp && usable {
		// Leaving up is the last moment the relay was usable: the advice window counts from here (slice 2b review r1).
		d.relayLastUp.Store(time.Now().UnixNano())
	}
	d.publishRelaysLocked()
}

// slotConfigured reports whether sl is still one of the configured uplinks.
func (d *Daemon) slotConfigured(sl *uplinkSlot) bool {
	d.upMu.Lock()
	defer d.upMu.Unlock()
	return slices.Contains(d.slots, sl)
}

// publishRelaysLocked publishes a snapshot when the configured relays or their uplink states differ from the last
// published ones. A slot that is no longer configured is not read, so its late callbacks never show. relaysMu is held;
// it orders every relay change with its publication (relaysMu, then upMu and uplinkSlot.mu, then d.mu).
func (d *Daemon) publishRelaysLocked() {
	d.upMu.Lock()
	states := make([]SnapshotRelay, 0, len(d.slots))
	switch {
	case d.halted == "":
		for _, sl := range d.slots {
			states = append(states, SnapshotRelay{URL: sl.url, Uplink: sl.get(), Source: sl.source})
		}
	case listsHeldRelays(d.halted):
		// The gate's halt: the slots stopUplinks kept, or the configured relays when startUplinks dropped them.
		for _, sl := range d.slots {
			states = append(states, SnapshotRelay{URL: sl.url, Uplink: d.halted, Source: sl.source})
		}
		if len(d.slots) == 0 {
			for _, u := range d.configuredRelays() {
				states = append(states, SnapshotRelay{URL: u, Uplink: d.halted})
			}
		}
	}
	d.upMu.Unlock()
	slices.SortStableFunc(states, func(a, b SnapshotRelay) int { return sourceRank(a.Source) - sourceRank(b.Source) })
	d.mu.Lock()
	defer d.mu.Unlock()
	if slices.Equal(states, d.snapRelays) {
		return
	}
	d.snapRelays = states
	if d.lastView != nil {
		d.publishSnapshotLocked()
	}
}

// configuredRelays is config.json's relay list now. Callers hold upMu: cfgMu nests inside it, as in startUplinks'
// relayPlan.
func (d *Daemon) configuredRelays() []string {
	d.cfgMu.Lock()
	defer d.cfgMu.Unlock()
	return slices.Clone(d.cfg.RelayList())
}

// listsHeldRelays reports a halt of the zero-relay gate ("anonymous", "signed-out"): a node halted so with no uplink
// slot still lists its configured relays, each with the halt reason as its uplink (CONTRACT "Snapshot watch" and
// "Status"). The host builds a phone's pairing QR from that list, and the pairing invite is what lets the gate open
// those uplinks (reach.go), so an empty list there left a signed-out host with relays unable to show any QR. After an
// account deletion no invite opens them (deletionHolds), and a node that stopped or left has none: those list nothing.
func listsHeldRelays(halted string) bool {
	return halted == "anonymous" || halted == "signed-out"
}

// runContext returns the context passed to Run, or nil before Run starts.
func (d *Daemon) runContext() context.Context {
	d.upMu.Lock()
	defer d.upMu.Unlock()
	return d.runCtx
}

// stopUplinks ends every uplink. Terminal halt reasons ("stopped", "left") are never overwritten
// by non-terminal reasons like "anonymous" or "signed-out".
func (d *Daemon) stopUplinks(why string) {
	d.upMu.Lock()
	defer d.upMu.Unlock()
	for _, sl := range d.slots {
		sl.cancel()
	}
	d.cancelRenewalsLocked()
	d.fallbackOn = false
	if d.halted != "stopped" && d.halted != "left" {
		d.halted = why
	}
}

func (d *Daemon) onUplink(sl *uplinkSlot, up bool) {
	if up {
		d.offline.Reset()
		d.setUplinkState(sl, "up")
		if !sl.takesOver.Swap(false) {
			d.spawn(func() { d.pushAll(d.runCtx) })
		}
	} else if sl.get() == "up" {
		d.setUplinkState(sl, "connecting")
	}
	d.writeDaemonJSON(d.now())
}

// RelayState is one relay's uplink and its last ping round trip.
type RelayState struct {
	URL    string `json:"url"`
	Uplink string `json:"uplink"`
	RTTMs  int64  `json:"rttMs,omitempty"`
	RTTAt  int64  `json:"rttAt,omitempty"`
	Source string `json:"source,omitempty"`
}

func (d *Daemon) relayStates() []RelayState {
	d.upMu.Lock()
	defer d.upMu.Unlock()
	out := make([]RelayState, 0, len(d.slots))
	for _, sl := range d.slots {
		sl.mu.Lock()
		r := RelayState{URL: sl.url, Uplink: sl.state, Source: sl.source}
		if !sl.rttAt.IsZero() {
			r.RTTMs, r.RTTAt = max(sl.rtt.Milliseconds(), 1), sl.rttAt.UnixMilli()
		}
		sl.mu.Unlock()
		if d.halted != "" {
			r.Uplink = d.halted
		}
		out = append(out, r)
	}
	if len(d.slots) == 0 && listsHeldRelays(d.halted) {
		for _, u := range d.configuredRelays() {
			out = append(out, RelayState{URL: u, Uplink: d.halted})
		}
	}
	slices.SortStableFunc(out, func(a, b RelayState) int { return sourceRank(a.Source) - sourceRank(b.Source) })
	return out
}

// uplinkState is "up" when any uplink is up, else the best state among them.
func (d *Daemon) uplinkState() string {
	d.upMu.Lock()
	halted, slots := d.halted, slices.Clone(d.slots)
	d.upMu.Unlock()
	if halted != "" {
		return halted
	}
	best := "stopped"
	for _, sl := range slots {
		switch s := sl.get(); {
		case s == "up":
			return "up"
		case s == "connecting":
			best = s
		case s == "replaced" && best == "stopped":
			best = s
		}
	}
	return best
}

// anyReplaced reports an uplink that a newer one replaced (4409).
func (d *Daemon) anyReplaced() bool {
	for _, r := range d.relayStates() {
		if r.Uplink == "replaced" {
			return true
		}
	}
	return false
}

func (d *Daemon) every(ctx context.Context, period time.Duration, f func()) {
	t := time.NewTicker(period)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			f()
		}
	}
}

// jitterDuration returns a duration drawn uniformly from [period-period/4, period+period/4].
func jitterDuration(period time.Duration) time.Duration {
	quarter := period / 4
	if quarter <= 0 {
		return period
	}
	offset := time.Duration(randv2.Int64N(int64(2*quarter) + 1))
	return period - quarter + offset
}

func (d *Daemon) everyJittered(ctx context.Context, period time.Duration, f func()) {
	t := time.NewTimer(jitterDuration(period))
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			f()
			t.Reset(jitterDuration(period))
		}
	}
}

// markSeen records a member's session state; via is the relay that carried it ("" keeps the last).
func (d *Daemon) markSeen(noisePub []byte, online bool, via string) {
	m, ok := d.view().MemberByNoise(noisePub)
	if !ok {
		return
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	s := d.seen[m.SignPub]
	if s.Online != online {
		defer d.publishSnapshotLocked()
	}
	s.Online = online
	if online {
		s.At = d.now()
		s.sightings++
	}
	if via != "" {
		s.Relay = via
	}
	d.seen[m.SignPub] = s
}

// onMerged persists new records and publishes the new view; a failed save fails the sync that
// brought them, and goat2-pen ls shows it until a save succeeds.
func (d *Daemon) onMerged(added []*mesh.Record) error {
	err := d.saveMesh()
	d.viewChanged()
	if n := d.mesh().Len(); n >= mesh.MaxOrdinary {
		d.opt.Logf("mesh holds %d records: new members, names, locks and bindings are refused (revokes until %d); start a new mesh", n, mesh.MaxRecords)
	}
	return err
}

// saveMesh writes mesh.json and records the outcome for goat2-pen ls. While the set holds records it
// could not write, no sync is acknowledged and the daemon retries on each sync and every minute.
func (d *Daemon) saveMesh() error {
	err := d.mesh().Save()
	d.mu.Lock()
	was := d.saveErr
	d.saveErr = err
	d.mu.Unlock()
	if err != nil {
		d.opt.Logf("mesh save: %v; records received are not kept, so syncs are not acknowledged until a save succeeds", err)
	} else if was != nil {
		d.opt.Logf("mesh save: the state folder is writable again; every record is kept")
	}
	return err
}

// retrySave writes records that an earlier save could not.
func (d *Daemon) retrySave() {
	if d.mesh().Unsaved() {
		d.saveMesh()
	}
}

// viewChanged closes sessions of keys that are no longer members, tells watchers, rewrites known_hosts.
func (d *Daemon) viewChanged() {
	d.mu.Lock()
	// Read under d.mu, so a sweep always applies the newest view and a stale callback never sweeps an older one.
	v := d.view()
	if v == d.lastView {
		d.mu.Unlock()
		return
	}
	old := d.lastView
	d.lastView = v
	var doomed []*live
	// A client session closes only when the view makes its key a member or a revoked member.
	clients, _ := d.selectLocked(func(l *live) bool { return l.inv == nil && memberOrRevoked(v, l.remote) })
	_, selfOK := v.MemberByNoise(d.id.NoisePub)
	for k, l := range d.sessions {
		if l.deferred || l.client {
			continue
		}
		pub, _ := ident.DecodeKey(l.remote)
		if _, ok := v.MemberByNoise(pub); !ok || l.dial && !selfOK {
			doomed = append(doomed, l)
			delete(d.sessions, k)
		}
	}
	line := watchLine(v, d.now())
	for ch := range d.watchers {
		select {
		case ch <- line:
		default:
			close(ch)
			delete(d.watchers, ch)
		}
	}
	d.publishSnapshotLocked()
	d.mu.Unlock()
	d.offline.Reset()
	for _, l := range doomed {
		l.sec.Close(4401)
		if l.abort != nil {
			l.abort()
		}
	}
	for _, l := range clients {
		d.closeOwned(l, wire.CodeNotAdmitted)
	}
	if _, _, err := d.ownerGuard.ReconcileView(v); err != nil {
		d.opt.Logf("owner lineage reconcile: %v", err)
	}
	if old != nil && old.Account != nil && v.Account == nil {
		if _, err := d.AccountLogout(); err != nil {
			d.opt.Logf("clear unbound account: %v", err)
		}
	}
	if old != nil && len(v.Revoked) > len(old.Revoked) {
		d.spawn(d.roomKeyMemberRevoked) // a revoked member never keeps the account room key (account_room_key.go)
	}
	d.forgetRevoked(old, v)
	d.writeKnownHosts()
	d.pokeReach() // membership decides a signed-out node's relay uplinks (reach.go)
	d.pokeEntitlementRefresh()
	d.vouchViewChanged.Store(true)
	d.pokeVouch()
}

// register records a live session unless its peer is no longer a member. The check runs under d.mu,
// which viewChanged's sweep also holds, so a revoke cannot slip between the check and the sweep.
func (d *Daemon) register(l *live) (uint64, bool) {
	pub, _ := ident.DecodeKey(l.remote)
	d.mu.Lock()
	defer d.mu.Unlock()
	if _, ok := d.view().MemberByNoise(pub); !ok {
		return 0, false
	}
	d.nextLive++
	d.sessions[d.nextLive] = l
	return d.nextLive, true
}

func (d *Daemon) unregister(k uint64) {
	d.mu.Lock()
	defer d.mu.Unlock()
	delete(d.sessions, k)
}

// helloFrom records the version a peer announces in its sync hello.
func (d *Daemon) helloFrom(noisePub []byte) mesh.Hello {
	k := ident.B64.EncodeToString(noisePub)
	return func(pen string) {
		// One save at a time from snapshot to file, so an older snapshot never replaces a newer one.
		d.versionsSave.Lock()
		defer d.versionsSave.Unlock()
		d.mu.Lock()
		changed := d.versions[k] != pen
		d.versions[k] = pen
		var snapshot map[string]string
		if changed {
			snapshot = maps.Clone(d.versions)
		}
		d.mu.Unlock()
		if changed {
			if err := d.saveVersions(snapshot); err != nil {
				d.opt.Logf("%s: %v", VersionsFile, err)
			}
		}
	}
}

// announce is the version this node puts in its sync hellos.
func (d *Daemon) announce() string {
	switch d.opt.Announce {
	case "":
		return mesh.Version
	case "-":
		return ""
	}
	return d.opt.Announce
}
