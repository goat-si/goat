package daemon

import (
	"context"
	"errors"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

var errLostRace = errors.New("another relay answered first")

// OpenSession reaches nodeID for a kind 0x01 session by running the handshake on every relay at
// once and keeping the first whose message 2 verifies: that relay's path reached the node and
// back fastest, which a pong from the relay alone does not show. Only the winner is confirmed;
// every other link closes 1000 unconfirmed, so its responder never opens the stream. A 4401 or
// 4400 close on any relay is the node's answer and ends the race; a message 2 that fails to
// verify here (session.ErrBadMessage2) may be a relay's forgery, so the race goes on.
func OpenSession(ctx context.Context, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, error) {
	sec, _, err := openSessionVia(ctx, relays, nodeID, start)
	return sec, err
}

// openSessionVia is OpenSession that also names the relay that won the race.
func openSessionVia(ctx context.Context, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, error) {
	return openPathsVia(ctx, nil, relays, nodeID, start)
}

// directHeadStart is how long the relays wait for the direct candidates before they join the race (PRD mesh-design
// "경주": direct 300 ms first, then the relays alongside); they start at once when every direct candidate has failed.
// Atomic: every push races paths while tests may change it.
var directHeadStart atomic.Int64

func init() { directHeadStart.Store(int64(300 * time.Millisecond)) }

// DirectHeadStart is the relays' wait for the direct candidates.
func DirectHeadStart() time.Duration { return time.Duration(directHeadStart.Load()) }

// setDirectHeadStart changes it and returns the restore (tests).
func setDirectHeadStart(d time.Duration) func() {
	old := directHeadStart.Swap(int64(d))
	return func() { directHeadStart.Store(old) }
}

// openPathsVia races direct candidates (URLs of members' direct listeners, contract "Direct listener") and relays for
// one session: the direct candidates first, the relays after DirectHeadStart or as soon as every direct candidate has
// failed. It is the relay race with more entries, so the first verified message 2 wins whichever path it came on. A
// session won by a direct candidate is named relay.DirectLabel, so its traffic counts as direct.
func openPathsVia(ctx context.Context, direct, relays []string, nodeID string, start func(context.Context, relay.Conn) (*session.Pending, error)) (*session.Secure, string, error) {
	// Each URL races once: a URL given twice, or as both a direct candidate and a relay, is one direct candidate.
	isDirect := map[string]bool{}
	var paths []string
	for _, u := range direct {
		if !isDirect[u] {
			isDirect[u] = true
			paths = append(paths, u)
		}
	}
	direct = paths
	seen := map[string]bool{}
	for _, u := range relays {
		if !isDirect[u] && !seen[u] {
			seen[u] = true
			paths = append(paths, u)
		}
	}
	if len(paths) == 0 {
		return nil, "", errors.New("relay: no relays")
	}
	// directFailed closes once every direct candidate has failed (at once when there are none).
	directFailed := make(chan struct{})
	directLeft := len(direct)
	var headStart time.Duration
	if directLeft == 0 {
		close(directFailed)
	} else {
		headStart = DirectHeadStart()
	}
	var failMu sync.Mutex
	failed := func(u string) {
		if !isDirect[u] {
			return
		}
		failMu.Lock()
		defer failMu.Unlock()
		if directLeft--; directLeft == 0 {
			close(directFailed)
		}
	}
	relays = paths
	emit := relay.Tracer(relay.TraceOf(ctx))
	// Losers finish their dial (an aborted WebSocket handshake would reach the node as 1006)
	// within the race's bound, then close 1000.
	dctx, dcancel := context.WithTimeout(ctx, relay.DialRaceTimeout)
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
	conns := map[string]relay.Conn{}
	// decideLocked ends the race for every link but keep's (none for ""); it reports false when
	// the race already ended. The caller holds mu, so one winner or one refusal ends it, never both.
	decideLocked := func(keep string) bool {
		if decided {
			return false
		}
		decided = true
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
			if !isDirect[u] && len(direct) > 0 {
				// Relay-only races start every relay at once, as before direct paths existed.
				wait := time.NewTimer(headStart)
				select {
				case <-wait.C:
				case <-directFailed:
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
			dialer := relay.Dial
			if isDirect[u] {
				dialer = relay.DialDirect
			}
			c, err := dialer(dctx, u, nodeID)
			if err != nil {
				failed(u)
				emit(relay.DialEvent(dctx), u)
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
				// another host, so its close before message 2 verifies is that candidate's failure alone.
				refusal := nodeRefused(err) && !isDirect[u]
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
		dcancel()
	}
	var handshakeErr, offline, last error
	for i := range relays {
		r := <-results
		if r.pending != nil {
			go drain(len(relays) - i - 1)
			emit("winner", r.url)
			sec, err := r.pending.Confirm()
			if err != nil {
				r.pending.Abort(wire.CodeNormal)
				if isDirect[r.url] {
					// Close codes travel outside Noise, and a direct socket is plain ws: no close on it is the node's.
					return nil, "", &directPathError{err.Error()}
				}
				return nil, "", err
			}
			emit("confirmed", r.url)
			if isDirect[r.url] {
				return sec, relay.DirectLabel, nil
			}
			return sec, r.url, nil
		}
		if r.refusal {
			go drain(len(relays) - i - 1)
			return nil, "", r.err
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
	dcancel()
	for _, err := range []error{handshakeErr, offline, last} {
		if err != nil {
			return nil, "", err
		}
	}
	return nil, "", errDirectFailed
}

// directPathError is a direct winner's failure after its handshake: it carries no close code (none on a direct path is
// the node's), and a caller that can still use the relays tries them.
type directPathError struct{ msg string }

func (e *directPathError) Error() string { return "direct path: " + e.msg }

// errDirectFailed ends a race in which only direct candidates ran and all failed: no close among them is the node's.
var errDirectFailed = errors.New("no direct path answered")

// nodeRefused reports a close only the node sends: 4401, or 4400 from the far side. A message 2
// that failed to verify here also carries 4400 but may be a relay's forgery.
func nodeRefused(err error) bool {
	code := relay.CodeOf(err)
	return (code == wire.CodeNotAdmitted || code == wire.CodeCrypto) && !errors.Is(err, session.ErrBadMessage2)
}

// openMember opens a kind 0x01 session with payload to the member nodeID whose Noise key is noise.
func openMember(ctx context.Context, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, error) {
	sec, _, err := openMemberVia(ctx, relays, id, nodeID, noise, payload)
	return sec, err
}

// openMemberVia is openMember that also names the relay the session runs on.
func openMemberVia(ctx context.Context, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, string, error) {
	if ControlStream(payload) {
		ctx = relay.WithControl(ctx)
	}
	return openSessionVia(ctx, relays, nodeID, func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, nodeID, noise, id, nil, payload)
	})
}

// ControlServices are the service streams a relay carries as control (contract "Relay metering"):
// GOAT 2's commands, events and approvals, and its control record. Terminal and file bytes go on
// other service names, which are metered.
var ControlServices = map[string]bool{"goat2": true, "goat2.raft": true}

// ControlStream reports whether a session with payload is control: mesh sync, a join, an account
// session, a pairing or a control service. tcp and every other service are metered.
func ControlStream(p session.Payload) bool {
	switch p.Stream {
	case "mesh", "join", "account", "service-pair":
		return true
	case "service":
		return ControlServices[p.Name]
	}
	return false
}

// openMemberPathsVia is openMemberVia with direct candidates raced ahead of the relays (openPathsVia).
func openMemberPathsVia(ctx context.Context, direct, relays []string, id *ident.Identity, nodeID string, noise []byte, payload session.Payload) (*session.Secure, string, error) {
	if ControlStream(payload) {
		ctx = relay.WithControl(ctx)
	}
	return openPathsVia(ctx, direct, relays, nodeID, func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
		return session.InitiateHandshake(ctx, conn, session.KindSession, nodeID, noise, id, nil, payload)
	})
}
