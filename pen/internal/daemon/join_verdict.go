package daemon

import (
	"errors"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

// The refusal codes of AccountMeshJoinStatus.RefusalCode. They are for display: nothing here or in the app decides on
// them, since a member's text is behind some of them.
const (
	refusalDenied          = "denied_by_member"
	refusalRevoked         = "revoked"
	refusalNotMember       = "not_member"
	refusalBindingMismatch = "binding_mismatch"
	refusalAccountDeleting = "account_deleting"
	refusalOther           = "other"
)

// joinRefusal is this machine's own final verdict on a join: what it found cannot change by asking again.
type joinRefusal struct{ code, msg string }

func (e *joinRefusal) Error() string { return e.msg }

// joinVerdict is what a join error means for the flow. The zero value is "try again": a machine that went away, a relay
// that dropped the session or a close without an explained refusal says nothing about whether this machine may join.
type joinVerdict struct {
	alreadyMember bool
	refused       bool
	code          string
	deniedUntil   int64
}

// judgeJoin sorts err. Only a member's explained refusal or a result that cannot change is a refusal.
func judgeJoin(err error, now time.Time) joinVerdict {
	var own *joinRefusal
	if errors.As(err, &own) {
		return joinVerdict{refused: true, code: own.code}
	}
	var mismatch *mesh.MismatchError
	if errors.As(err, &mismatch) {
		return joinVerdict{refused: true, code: refusalOther}
	}
	var r *mesh.RefusedError
	if !errors.As(err, &r) {
		return joinVerdict{}
	}
	switch {
	case r.Reason == "already a member":
		return joinVerdict{alreadyMember: true}
	case strings.HasPrefix(r.Reason, "qr_rate_limited"):
		return joinVerdict{} // an older member that queues nothing past its QR limit
	}
	v := joinVerdict{refused: true, code: refusalCodeOf(r)}
	if v.code == refusalDenied {
		v.deniedUntil = clampDeniedUntil(r.DeniedUntilMs, now)
	}
	return v
}

// clampDeniedUntil keeps a member's word on when its denial ends within the longest denial there is.
func clampDeniedUntil(until int64, now time.Time) int64 {
	if until <= now.UnixMilli() {
		return 0
	}
	return min(until, now.Add(denyTTL(3)).UnixMilli())
}

func refusalCodeOf(r *mesh.RefusedError) string {
	has := func(parts ...string) bool {
		return slices.ContainsFunc(parts, func(p string) bool { return strings.Contains(r.Reason, p) })
	}
	switch {
	case r.NotMember:
		return refusalNotMember
	case strings.HasPrefix(r.Reason, "a member denied this machine"):
		return refusalDenied
	case has("this key was revoked"):
		return refusalRevoked
	case has("account deletion is in progress"):
		return refusalAccountDeleting
	case has("not bound to", "for another account", "another Google account", "another login service", "not signed by this login key"):
		return refusalBindingMismatch
	}
	return refusalOther
}

// refuserSet is the machines that refused this one during a join flow, by node id. A machine that refuses may hold a
// revoke the admitting member left out, so the join is adopted only once every one of them took part again: a refuser that
// goes offline must not make its refusal disappear. A nil set keeps nothing.
type refuserSet struct {
	mu sync.Mutex
	m  map[string]string
}

func newRefuserSet() *refuserSet { return &refuserSet{m: map[string]string{}} }

func (r *refuserSet) add(nodeID, name string) {
	if r == nil {
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[nodeID] = name
}

func (r *refuserSet) accepted(nodeID string) {
	if r == nil {
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.m, nodeID)
}

func (r *refuserSet) names() []string {
	if r == nil {
		return nil
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	out := make([]string, 0, len(r.m))
	for _, n := range r.m {
		out = append(out, n)
	}
	slices.Sort(out)
	return out
}

// joinFacts is what every status of one join flow carries, and the flow's refusers.
type joinFacts struct {
	listedHosts int
	fleetReset  bool
	refusers    *refuserSet
}

// listedHostCount counts the machines the login service lists for the account besides this one.
func listedHostCount(members []login.OfferedMember, self string) int {
	n := 0
	for _, m := range members {
		if m.IsHost() && m.NodeID != self {
			n++
		}
	}
	return n
}

func (f *joinFacts) stamp(st *AccountMeshJoinStatus) {
	if f == nil || st == nil {
		return
	}
	n := f.listedHosts
	st.ListedHostCount = &n
	st.FleetResetSupported = f.fleetReset
}

// heldSignIn is the sign-in a join flow keeps while its assertion lives, so that an invite join on the same machine can
// finish it (Daemon.join). The join controller owns it: zero runs when the flow ends signed in, is cancelled or replaced,
// or the assertion expires. The strings the HTTP decoder made (the entitlement among them) are Go strings and cannot be
// wiped; dropping the last reference is all there is for those.
type heldSignIn struct {
	tok            *login.Token
	prov, loginURL string
	zeroTok        func()
	timer          *time.Timer
	// reset is the started device code (loginStartKey) of a fleet reset sign-in, zero for an ordinary one, and accepted that
	// the service already made this mesh the account's. Such a sign-in finishes nothing but its reset.
	reset    [32]byte
	accepted bool
}

func (h *heldSignIn) isReset() bool { return h != nil && h.reset != [32]byte{} }

func (h *heldSignIn) zero() {
	if h == nil {
		return
	}
	if h.timer != nil {
		h.timer.Stop()
	}
	h.zeroTok()
	h.tok = nil
}

// holdSignInLocked makes tok the one sign-in the current join generation keeps until its assertion expires. The caller
// holds acctJoinMu.
func (d *Daemon) holdSignInLocked(tok *login.Token, prov, loginURL string) *heldSignIn {
	d.acctJoin.held.zero()
	d.acctJoin.held = nil
	if tok.Assertion == nil {
		return nil
	}
	cp, zero := cloneTokenSecrets(tok)
	h := &heldSignIn{tok: cp, prov: prov, loginURL: loginURL, zeroTok: zero}
	h.timer = time.AfterFunc(time.Unix(tok.Assertion.A.Exp, 0).Add(login.Skew).Sub(d.now()), func() {
		d.acctJoinMu.Lock()
		defer d.acctJoinMu.Unlock()
		if d.acctJoin.held == h {
			h.zero()
			d.acctJoin.held = nil
		}
	})
	d.acctJoin.held = h
	return h
}

// takeAccountJoin ends the account join like cancelAccountJoinNonBlocking(true) and hands its sign-in to the caller, who
// must zero it. gen is the generation the cancel produced: whatever the caller does with the sign-in stops being valid
// when a sign-out, a deletion or a newer sign-in moves it on.
func (d *Daemon) takeAccountJoin() (gen uint64, held *heldSignIn) {
	d.acctJoinMu.Lock()
	held = d.acctJoin.held
	d.acctJoin.held = nil
	d.acctJoinMu.Unlock()
	return d.cancelAccountJoinNonBlocking(true), held
}
