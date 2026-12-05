package daemon

import (
	"context"
	"errors"
	"os"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// signOutRequestFile asks the daemon to sign this node out when it next runs: goat2-pen logout leaves it when no daemon
// answered on the control socket (review r1 of goat2_p10_anon_gate, P1). Deleting the account files then is not
// enough: a daemon loads its account in New, before Run takes daemon.lock and opens the socket, so one that was
// starting would keep the account in memory, and its relay uplinks, until a restart.
const signOutRequestFile = "signout.pending"

// signOutPushWait bounds the push revocation a start-time sign-out runs before the daemon's first uplink.
const signOutPushWait = 5 * time.Second

// RequestSignOut records a sign-out no daemon answered. Every Run honours it once its control socket exists and before
// its first uplink, and the caller asks the socket once more after writing it: a daemon that checked before the write
// already serves that second request, and one that checks after it sees the file.
func RequestSignOut(st *state.Store) error {
	return st.WriteAtomic(signOutRequestFile, []byte("1\n"), 0o600)
}

// honourSignOutRequest runs a pending sign-out: the same AccountLogout a running daemon does, push revocation included,
// so the devices of the account_state.json it removes are revoked, not dropped. On failure the request stays for the
// next start.
func (d *Daemon) honourSignOutRequest(ctx context.Context) {
	if _, err := os.Stat(d.st.Path(signOutRequestFile)); errors.Is(err, os.ErrNotExist) {
		return
	}
	ctx, cancel := context.WithTimeout(ctx, signOutPushWait)
	defer cancel()
	if _, err := d.AccountLogoutContext(ctx); err != nil {
		d.opt.Logf("pending sign-out: %v (asked again at the next start)", err)
	}
}

// dropSignOutRequest ends a pending request: a sign-out answered it, or a sign-in on this node came after it.
func (d *Daemon) dropSignOutRequest() {
	if err := os.Remove(d.st.Path(signOutRequestFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		d.opt.Logf("%s: %v", signOutRequestFile, err)
	}
}
