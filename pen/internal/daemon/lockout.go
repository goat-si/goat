package daemon

import "errors"

// ErrRemoteSelfLockoutBlocked refuses a remote caller's logout, unbind, or account switch.
var ErrRemoteSelfLockoutBlocked = errors.New("remote_self_lockout_blocked")

func rejectRemoteSelfLockout(req Request) error {
	if req.Caller == "remote" {
		return ErrRemoteSelfLockoutBlocked
	}
	return nil
}
