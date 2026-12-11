package daemon

import (
	"context"
	"errors"
	"os"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// signOutRequestFile asks the daemon to sign this node out: goat2-pen logout leaves it when no control call reached a
// daemon (goat2_p10_anon_gate review r1 P1, r2 P1). Deleting the account files then is not enough: a daemon loads its
// account in New, before Run takes daemon.lock and opens the socket, so one that was starting would keep the account
// in memory and its relay uplinks; and a dial failure does not prove no daemon runs (a full listen backlog, a dial
// timeout), so a running one must find the request too.
const signOutRequestFile = "signout.pending"

// signOutPushWait bounds the push revocation a request's sign-out runs (at start before the first uplink, or in the
// loop).
const signOutPushWait = 5 * time.Second

// signOutEvery is how often a running daemon looks for a request.
const signOutEvery = time.Second

// RequestSignOut records a sign-out no control call delivered. Every Run honours it once its control socket exists and
// before its first uplink, and then every signOutEvery while it runs; a sign-out (by request, control op or a replicated
// unbind) or a sign-in on the node ends it. A daemon that started before the write and is serving may have dialed its
// uplinks with the account by then: it signs out when the caller's next call or its own loop reaches it.
func RequestSignOut(st *state.Store) error {
	return st.WriteAtomic(signOutRequestFile, []byte("1\n"), 0o600)
}

// SignOutPending reports a request no daemon has answered yet.
func SignOutPending(st *state.Store) bool {
	_, err := os.Stat(st.Path(signOutRequestFile))
	return !errors.Is(err, os.ErrNotExist)
}

// signOutLoop honours a request a running daemon's control socket never delivered.
func (d *Daemon) signOutLoop(ctx context.Context) {
	d.every(ctx, signOutEvery, func() {
		d.honourSignOutRequest(ctx)
		d.signOutChecks.Add(1)
	})
}

// honourSignOutRequest runs a pending sign-out: the same AccountLogout a running daemon does, push revocation included,
// so the devices of the account_state.json it removes are revoked, not dropped. On failure the request stays for the
// next check. Whether it still applies is decided again under acctSave (accountLogout): a sign-in since the check below
// ended it.
func (d *Daemon) honourSignOutRequest(ctx context.Context) {
	if !SignOutPending(d.st) {
		return
	}
	ctx, cancel := context.WithTimeout(ctx, signOutPushWait)
	defer cancel()
	if _, _, err := d.accountLogout(ctx, true); err != nil {
		d.opt.Logf("pending sign-out: %v (asked again at the next check)", err)
	}
}

// dropSignOutRequest ends a pending request: a sign-out answered it, or a sign-in on this node came after it. Callers
// hold acctSave.
func (d *Daemon) dropSignOutRequest() {
	if err := os.Remove(d.st.Path(signOutRequestFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		d.opt.Logf("%s: %v", signOutRequestFile, err)
	}
}

// signInEndsRequestLocked is every sign-in's last step under acctSave: a node signed in now counts a sign-in and ends a
// request written before it, in the same hold in which accountLogout decides whether a request still applies.
func (d *Daemon) signInEndsRequestLocked() {
	if !d.signedIn() {
		return
	}
	d.bumpAcctGenLocked()
	d.dropSignOutRequest()
}
