// Package pathrace opens a kind 0x01 (or service-pair) session to a node by racing its paths: direct candidates first
// (contract "Direct listener"), then every relay (contract "Several relays"). It is shared by the node (internal/daemon)
// and the reference phone (internal/phoneoracle), so it holds nothing but the race.
package pathrace

import (
	"context"
	"errors"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

var errLostRace = errors.New("another relay answered first")

type cancellationKey struct{}

// WithCancellationCheck checks an external owner's cancellation at confirmation
// even if the goroutine forwarding it to the dial context has not run yet.
func WithCancellationCheck(ctx context.Context, canceled func() bool) context.Context {
	return context.WithValue(ctx, cancellationKey{}, canceled)
}

func setupError(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if canceled, ok := ctx.Value(cancellationKey{}).(func() bool); ok && canceled() {
		return context.Canceled
	}
	return nil
}

// Open reaches nodeID for a kind 0x01 session by running the handshake on every relay at
// once and keeping the first whose message 2 verifies: that relay's path reached the node and
// back fastest, which a pong from the relay alone does not show. Only the winner is confirmed;
// every other link closes 1000 unconfirmed, so its responder never opens the stream. A 4401 or
// 4400 close on any relay is the node's answer and ends the race; a message 2 that fails to
// verify here (session.ErrBadMessage2) may be a relay's forgery, so the race goes on.
func Open(ctx context.Context, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, error) {
	sec, _, err := OpenVia(ctx, relays, nodeID, start)
	return sec, err
}

// OpenVia is Open that also names the relay that won the race.
func OpenVia(ctx context.Context, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, error) {
	return OpenPaths(ctx, nil, relays, nodeID, start)
}

// directHeadStart is how long the relays wait for the direct candidates before they join the race (PRD mesh-design
// "경주", shortened from 300 ms to 100 ms in mobile PRD Phase 0); they start at once when every direct candidate has
// failed, or when a relay won this node's last race with direct candidates (relayWinners).
// Atomic: every push races paths while tests may change it.
var directHeadStart atomic.Int64

// defaultDirectHeadStart is the relays' wait when the node's last race did not go to a relay.
const defaultDirectHeadStart = 100 * time.Millisecond

// fallbackHeadStart is how long fallback relays wait, after the caller's relays start, for one of those relays to win
// before they join the race. A saved relay that answers over a short path wins well inside it, so fallbacks are not
// dialed; one that answers only over a long path (owner's home ISP routes a workers.dev relay through Los Angeles, about
// 140 ms per round trip and 600 ms or more for a confirmed session, while the Oracle Seoul relay confirms in about 50 ms)
// no longer holds the session: the allowlisted relay that answers first wins. Atomic for tests, like directHeadStart.
var fallbackHeadStart atomic.Int64

// defaultFallbackHeadStart is the fallback relays' wait for the caller's relays.
const defaultFallbackHeadStart = 250 * time.Millisecond

// primaryHeadStart is how long the caller's later relays wait for its first relay, the node's primary, before they join
// the race; they start at once when the primary has failed. A node lists its fast, dedicated relay first, and the
// later ones as backups that may answer over a much longer path (a workers.dev relay measured at 2.4 s against 0.1 s
// for the primary): racing them all at once let a backup that answered first on one dial hold a link for hours.
// Atomic for tests, like directHeadStart.
var primaryHeadStart atomic.Int64

// defaultPrimaryHeadStart is the later relays' wait for the primary relay.
const defaultPrimaryHeadStart = 150 * time.Millisecond

func init() {
	directHeadStart.Store(int64(defaultDirectHeadStart))
	fallbackHeadStart.Store(int64(defaultFallbackHeadStart))
	primaryHeadStart.Store(int64(defaultPrimaryHeadStart))
}

// PrimaryHeadStart is the caller's later relays' wait for its first relay.
func PrimaryHeadStart() time.Duration { return time.Duration(primaryHeadStart.Load()) }

// SetPrimaryHeadStart changes it and returns the restore (tests).
func SetPrimaryHeadStart(d time.Duration) func() {
	old := primaryHeadStart.Swap(int64(d))
	return func() { primaryHeadStart.Store(old) }
}

// FallbackHeadStart is the fallback relays' wait for the caller's relays to win.
func FallbackHeadStart() time.Duration { return time.Duration(fallbackHeadStart.Load()) }

// SetFallbackHeadStart changes it and returns the restore (tests).
func SetFallbackHeadStart(d time.Duration) func() {
	old := fallbackHeadStart.Swap(int64(d))
	return func() { fallbackHeadStart.Store(old) }
}

// DirectHeadStart is the relays' wait for the direct candidates.
func DirectHeadStart() time.Duration { return time.Duration(directHeadStart.Load()) }

// SetDirectHeadStart changes it and returns the restore (tests). It also forgets every remembered relay winner, at the
// change and at the restore, so a test's head start is never cut to zero by an earlier test's race.
func SetDirectHeadStart(d time.Duration) func() {
	old := directHeadStart.Swap(int64(d))
	ForgetRelayWinners()
	return func() {
		directHeadStart.Store(old)
		ForgetRelayWinners()
	}
}

// maxRelayWinners bounds relayWinners: past it, one remembered node is forgotten for each new one.
const maxRelayWinners = 1024

// relayWinners holds the nodes whose last race with direct candidates was won by a relay (mobile PRD Phase 0). Their
// next race starts the relays together with the direct candidates: a direct candidate that just lost (another
// network, a stale address, a listener that is off) most likely loses again, and waiting the head start for it only
// delays the session. A direct win, which still happens when it answers first, takes the node out again. Kept for the
// process lifetime, bounded by maxRelayWinners.
var relayWinners = struct {
	sync.Mutex
	m map[string]struct{}
}{m: map[string]struct{}{}}

// RelayWonLast reports whether a relay won nodeID's last race with direct candidates.
func RelayWonLast(nodeID string) bool {
	relayWinners.Lock()
	defer relayWinners.Unlock()
	_, ok := relayWinners.m[nodeID]
	return ok
}

// noteWinner records who won a race with direct candidates for nodeID.
func noteWinner(nodeID string, relayWon bool) {
	relayWinners.Lock()
	defer relayWinners.Unlock()
	if !relayWon {
		delete(relayWinners.m, nodeID)
		return
	}
	if _, ok := relayWinners.m[nodeID]; ok {
		return
	}
	if len(relayWinners.m) >= maxRelayWinners {
		for k := range relayWinners.m {
			delete(relayWinners.m, k)
			break
		}
	}
	relayWinners.m[nodeID] = struct{}{}
}

// ForgetRelayWinners empties relayWinners (tests) and the default DialMemory.
func ForgetRelayWinners() {
	relayWinners.Lock()
	clear(relayWinners.m)
	relayWinners.Unlock()
	ForgetDialMemory()
}

// ForgetNodeRelayWinner forgets that a relay won nodeID's last race, so the next race to it gives the direct candidates
// their head start again. A node calls it for its members when its own direct listener comes on (direct.set from off
// to tailnet or lan): a relay win from while it had none says nothing about the paths from now on.
func ForgetNodeRelayWinner(nodeID string) {
	relayWinners.Lock()
	delete(relayWinners.m, nodeID)
	relayWinners.Unlock()
	ForgetNodeDialMemory(nodeID)
}

// OpenPaths races direct candidates (URLs of members' direct listeners, contract "Direct listener") and relays for
// one session: the direct candidates first, the relays after DirectHeadStart or as soon as every direct candidate has
// failed, and together with the direct candidates when a relay won nodeID's last such race (RelayWonLast). It is the
// relay race with more entries, so the first verified message 2 wins whichever path it came on. A session won by a
// direct candidate is named relay.DirectLabel, so its traffic counts as direct.
func OpenPaths(ctx context.Context, direct, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, error) {
	sec, used, _, err := OpenPathsWinner(ctx, direct, relays, nodeID, start)
	return sec, used, err
}

// OpenPathsWinner is OpenPaths that also returns the URL that won: the direct candidate's own URL when the label is
// relay.DirectLabel, else the relay's URL (the same as the label). A pipe names the address class of a direct win from it
// (contract "Exact dial and the ready line").
func OpenPathsWinner(ctx context.Context, direct, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, string, error) {
	return OpenPathsFallback(ctx, direct, relays, nil, nodeID, start)
}

// OpenPathsFallback is OpenPathsWinner with fallback relays: they join the race as soon as every relay in relays has
// failed without the node's own answer (when relays is empty, as soon as every direct candidate has failed), without
// waiting for direct candidates that are still pending, or when none of relays has won within FallbackHeadStart of
// starting (a relay that answers only over a long path). A phone passes its build's allowlisted relays here, so a node
// that moved to another of them after the phone paired is reached on the phone's next dial instead of only through a
// direct candidate (on cellular a LAN or tailnet address goes nowhere). A fallback relay that is also a direct
// candidate or a relay is raced once, as that.
func OpenPathsFallback(ctx context.Context, direct, relays, fallback []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, string, error) {
	// Each URL races once: a URL given twice, or as both a direct candidate and a relay, is one direct candidate; a
	// relay given under two spellings of its origin (a phone's wss://host and a node's https://host) is one relay.
	// Relays are told apart by origin, direct candidates by their exact URL: a direct candidate dials without
	// credentials, redirects or tunnels, so a relay on the same host is still a path of its own.
	mem := dialMemoryOf(ctx)
	netFP := networkFingerprintOf(ctx)
	orderedDirect, rememberedDirect := mem.OrderCandidates(nodeID, netFP, direct)
	isDirect := make(map[string]bool, len(orderedDirect))
	paths := make([]string, 0, len(orderedDirect)+len(relays)+len(fallback))
	for _, u := range orderedDirect {
		isDirect[u] = true
		paths = append(paths, u)
	}
	direct = paths
	relayTaken := map[string]bool{}
	take := func(u string) bool {
		if isDirect[u] {
			return false
		}
		k := wire.RelayKey(u)
		if relayTaken[k] {
			return false
		}
		relayTaken[k] = true
		return true
	}
	for _, u := range relays {
		if take(u) {
			paths = append(paths, u)
		}
	}
	primaryLeft := len(paths) - len(direct)
	// The caller's first relay is the node's primary: the caller's later relays wait PrimaryHeadStart for it.
	primaryRelay := ""
	if primaryLeft > 1 {
		primaryRelay = paths[len(direct)]
	}
	isFallback := map[string]bool{}
	for _, u := range fallback {
		if take(u) {
			isFallback[u] = true
			paths = append(paths, u)
		}
	}
	if len(paths) == 0 {
		return nil, "", "", errors.New("relay: no relays")
	}
	// absent are the relays that just answered 4404 for this node (offline_memory.go): they fail without a dial.
	off := offlineDialOf(ctx)
	absent := map[string]bool{}
	for _, u := range paths[len(direct):] {
		absent[u] = off.offline(u)
	}
	// directFailed closes once every direct candidate has failed (at once when there are none).
	directFailed := make(chan struct{})
	directLeft := len(direct)
	var headStart time.Duration
	if directLeft == 0 {
		close(directFailed)
	} else if !RelayWonLast(nodeID) {
		headStart = DirectHeadStart()
	}
	// primaryFailed closes once every relay that is not a fallback has failed; with none, it is directFailed.
	primaryFailed := directFailed
	hasPrimary := primaryLeft > 0
	if primaryLeft > 0 {
		primaryFailed = make(chan struct{})
	}
	var failMu sync.Mutex
	// primaryRelayFailed closes once the caller's first relay has failed.
	primaryRelayFailed := make(chan struct{})
	// rememberedFailed closes once the remembered direct candidate fails so other direct
	// candidates join immediately instead of waiting out DialMemoryHeadStart.
	rememberedFailed := make(chan struct{})
	rememberedClosed := false
	dialMemHeadStart := DialMemoryHeadStart()
	hasRememberedWait := rememberedDirect != "" && len(direct) > 1 && dialMemHeadStart > 0
	failed := func(u string) {
		failMu.Lock()
		defer failMu.Unlock()
		if u == primaryRelay && primaryRelay != "" {
			close(primaryRelayFailed)
		}
		if u == rememberedDirect && rememberedDirect != "" && !rememberedClosed {
			rememberedClosed = true
			close(rememberedFailed)
		}
		switch {
		case isDirect[u]:
			if directLeft--; directLeft == 0 {
				close(directFailed)
			}
		case !isFallback[u]:
			if primaryLeft--; primaryLeft == 0 {
				close(primaryFailed)
			}
		}
	}
	relays = paths
	emit := relay.Tracer(relay.TraceOf(ctx))
	// Losers finish their dial (an aborted WebSocket handshake would reach the node as 1006)
	// within the race's bound, then close 1000. Direct dials use a child context cancelled as
	// soon as the race decides so unreachable or blackholed LAN/overlay candidates abort at once.
	dctx, dcancel := context.WithTimeout(ctx, relay.DialRaceTimeout)
	directCtx, directCancel := context.WithCancel(dctx)
	type result struct {
		url     string
		pending *session.Pending
		err     error
		// handshake marks an error from a socket that connected.
		handshake bool
		// refusal marks the node's own answer (a 4401 or 4400 close), which ended the race.
		refusal bool
	}
	results := make(chan result, len(relays))
	var mu sync.Mutex
	decided := false
	decidedCh := make(chan struct{})
	conns := map[string]relay.Conn{}
	// decideLocked ends the race for every link but keep's (none for ""); it reports false when
	// the race already ended. The caller holds mu, so one winner or one refusal ends it, never both.
	decideLocked := func(keep string) bool {
		if decided {
			return false
		}
		decided = true
		close(decidedCh)
		directCancel()
		for u, c := range conns {
			if u != keep {
				go func() {
					c.Close(wire.CodeNormal)
					emit("loser closed", u)
				}()
			}
		}
		return true
	}
	for _, u := range relays {
		go func() {
			if absent[u] {
				failed(u)
				emit("remembered offline", u)
				results <- result{url: u, err: &relay.CloseError{Code: wire.CodeOffline}}
				return
			}
			if isDirect[u] && hasRememberedWait && u != rememberedDirect {
				// Non-remembered direct candidates give the live remembered candidate a short
				// head start, waking immediately if it fails or the race decides.
				wait := time.NewTimer(dialMemHeadStart)
				select {
				case <-wait.C:
				case <-rememberedFailed:
				case <-decidedCh:
				case <-directCtx.Done():
				}
				wait.Stop()
				mu.Lock()
				lost := decided
				mu.Unlock()
				if lost {
					results <- result{url: u, err: errLostRace}
					return
				}
				if err := directCtx.Err(); err != nil {
					failed(u)
					results <- result{url: u, err: err}
					return
				}
			}
			if isFallback[u] {
				// A fallback relay waits for every relay the caller named to fail without the node's answer, or for
				// FallbackHeadStart after those relays start without one of them winning (a long path).
				var slow <-chan time.Time
				if hasPrimary {
					wait := time.NewTimer(headStart + FallbackHeadStart())
					defer wait.Stop()
					slow = wait.C
				}
				select {
				case <-primaryFailed:
				case <-slow:
				case <-decidedCh:
				case <-dctx.Done():
				}
				mu.Lock()
				lost := decided
				mu.Unlock()
				if lost {
					results <- result{url: u, err: errLostRace}
					return
				}
				if err := dctx.Err(); err != nil {
					results <- result{url: u, err: err}
					return
				}
				emit("fallback", u)
			} else if !isDirect[u] && len(direct) > 0 && headStart > 0 {
				// Relay-only races, and races after a relay won the last one, start every relay at once.
				wait := time.NewTimer(headStart)
				select {
				case <-wait.C:
				case <-directFailed:
				case <-decidedCh:
				case <-dctx.Done():
				}
				wait.Stop()
				mu.Lock()
				lost := decided
				mu.Unlock()
				if lost {
					// A direct path won within its head start: this relay is never dialed.
					results <- result{url: u, err: errLostRace}
					return
				}
			}
			if primaryRelay != "" && !isDirect[u] && !isFallback[u] && u != primaryRelay {
				// A later relay of the caller's: the primary gets PrimaryHeadStart first, unless it has failed.
				wait := time.NewTimer(PrimaryHeadStart())
				select {
				case <-wait.C:
				case <-primaryRelayFailed:
				case <-decidedCh:
				case <-dctx.Done():
				}
				wait.Stop()
				mu.Lock()
				lost := decided
				mu.Unlock()
				if lost {
					results <- result{url: u, err: errLostRace}
					return
				}
				if err := dctx.Err(); err != nil {
					results <- result{url: u, err: err}
					return
				}
			}
			var c relay.Conn
			var err error
			if isDirect[u] {
				c, err = relay.DialDirect(directCtx, u, nodeID)
			} else {
				c, err = relay.Dial(dctx, u, nodeID)
			}
			if err != nil {
				mu.Lock()
				wasDecided := decided
				mu.Unlock()
				if isDirect[u] && !wasDecided && setupError(ctx) == nil && dctx.Err() == nil {
					mem.EvictOnFailure(nodeID, netFP, u)
				}
				if !isDirect[u] && !wasDecided && setupError(ctx) == nil {
					off.ended(u, err)
				}
				failed(u)
				if isDirect[u] {
					emit(relay.DialEvent(directCtx), u)
				} else {
					emit(relay.DialEvent(dctx), u)
				}
				results <- result{url: u, err: err}
				return
			}
			emit("ws", u)
			mu.Lock()
			lost := decided
			if !lost {
				conns[u] = c
			}
			mu.Unlock()
			if lost {
				c.Close(wire.CodeNormal)
				emit("loser closed", u)
				results <- result{url: u, err: errLostRace}
				return
			}
			p, err := start(ctx, c)
			if err != nil {
				// A refusal ends the race only on a relay: a direct address comes from a record and may be stale or
				// another host, so its close before message 2 verifies is that candidate's failure alone. The node's
				// explained refusal is message 2 itself, which verified against the node's key: it ends the race on
				// any path (contract v1.8).
				refusal := (NodeRefused(err) && !isDirect[u]) || explainedRefusal(err)
				mu.Lock()
				delete(conns, u)
				lost := decided
				if refusal && !lost {
					decideLocked("")
				}
				mu.Unlock()
				if lost {
					results <- result{url: u, err: errLostRace}
					return
				}
				if isDirect[u] && setupError(ctx) == nil && dctx.Err() == nil {
					mem.EvictOnFailure(nodeID, netFP, u)
				}
				if !isDirect[u] && setupError(ctx) == nil {
					off.ended(u, err)
				}
				failed(u)
				if errors.Is(err, session.ErrBadMessage2) {
					emit("bad answer", u)
				} else {
					emit(relay.ClosedEvent(err), u)
				}
				c.Close(wire.CodeNormal)
				results <- result{url: u, err: err, handshake: true, refusal: refusal}
				return
			}
			emit("answer", u)
			if !isDirect[u] {
				off.answered(u)
			}
			mu.Lock()
			won := decideLocked(u)
			mu.Unlock()
			if !won {
				p.Abort(wire.CodeNormal)
				emit("loser closed", u)
				results <- result{url: u, err: errLostRace}
				return
			}
			results <- result{url: u, pending: p}
		}()
	}
	drain := func(left int) {
		for range left {
			if r := <-results; r.pending != nil {
				r.pending.Abort(wire.CodeNormal)
			}
		}
		directCancel()
		dcancel()
	}
	var handshakeErr, offline, last error
	for i := range relays {
		r := <-results
		if r.pending != nil {
			go drain(len(relays) - i - 1)
			emit("winner", r.url)
			// A queued response can win even after cancellation. Do not confirm a
			// discarded session: a roaming phone could evict its working socket.
			// Check the caller, not dctx (drain cancels that on every win).
			if err := setupError(ctx); err != nil {
				r.pending.Abort(wire.CodeNormal)
				return nil, "", "", err
			}
			sec, err := r.pending.Confirm()
			if err != nil {
				r.pending.Abort(wire.CodeNormal)
				if isDirect[r.url] {
					if setupError(ctx) == nil {
						mem.EvictOnFailure(nodeID, netFP, r.url)
					}
					// Close codes travel outside Noise, and a direct socket is plain ws: no close on it is the node's.
					return nil, "", "", &DirectPathError{err.Error()}
				}
				return nil, "", "", err
			}
			emit("confirmed", r.url)
			if err := setupError(ctx); err != nil {
				// Confirmation was already on the wire. Release the session
				// without recording a path from the previous network.
				sec.Close(wire.CodeNormal)
				return nil, "", "", err
			}
			if len(direct) > 0 {
				noteWinner(nodeID, !isDirect[r.url])
			}
			if isDirect[r.url] {
				mem.Record(nodeID, netFP, r.url)
				return sec, relay.DirectLabel, r.url, nil
			}
			if rememberedDirect != "" {
				mem.EvictOnFailure(nodeID, netFP, rememberedDirect)
			}
			return sec, r.url, r.url, nil
		}
		if r.refusal {
			go drain(len(relays) - i - 1)
			return nil, "", "", r.err
		}
		if isDirect[r.url] {
			// A direct candidate's close is unauthenticated (it may be a stale address or another host): it never
			// becomes the race's answer, which callers read as the node's (a "refused" push counts as taken).
			continue
		}
		code := relay.CodeOf(r.err)
		switch {
		case code == wire.CodeOffline:
			offline = r.err
		case r.handshake && handshakeErr == nil:
			handshakeErr = r.err
		}
		last = r.err
	}
	directCancel()
	dcancel()
	for _, err := range []error{handshakeErr, offline, last} {
		if err != nil {
			return nil, "", "", err
		}
	}
	return nil, "", "", ErrDirectFailed
}

// DirectPathError is a direct winner's failure after its handshake: it carries no close code (none on a direct path is
// the node's), and a caller that can still use the relays tries them.
type DirectPathError struct{ msg string }

func (e *DirectPathError) Error() string { return "direct path: " + e.msg }

// ErrDirectFailed ends a race in which only direct candidates ran and all failed: no close among them is the node's.
var ErrDirectFailed = errors.New("no direct path answered")

// NodeRefused reports a close only the node sends: 4401, or 4400 from the far side. A message 2
// that failed to verify here also carries 4400 but may be a relay's forgery.
func NodeRefused(err error) bool {
	code := relay.CodeOf(err)
	return (code == wire.CodeNotAdmitted || code == wire.CodeCrypto) && !errors.Is(err, session.ErrBadMessage2)
}

// explainedRefusal reports the node's explained refusal (session.RefusedError), read from a message 2 that verified.
func explainedRefusal(err error) bool {
	var refused *session.RefusedError
	return errors.As(err, &refused)
}

// ControlServices are the service streams a relay carries as control (contract "Relay metering"):
// GOAT 2's commands, events and approvals, and its control record. Terminal and file bytes go on
// other service names, which are metered.
var ControlServices = map[string]bool{"goat2": true, "goat2-raft": true}

// ControlStream reports whether a session with payload is control: mesh sync, a join, an account
// session (and its phone admission and room key sync), a pairing, a phone's ask for direct addresses or a control service. tcp and every other
// service are metered.
func ControlStream(p session.Payload) bool {
	switch p.Stream {
	case "mesh", "join", "account", "account-phone", "account-room-key", "service-pair", "addrs":
		return true
	case "service":
		return ControlServices[p.Name]
	}
	return false
}
