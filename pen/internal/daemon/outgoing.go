package daemon

import (
	"context"
	"errors"
	"sync"
	"time"
)

// beginOutgoingJoin marks this node as joining another mesh (an invite join or a code join, contract "Code join").
// From here until end runs, nothing may commit into this node's own mesh or replace it: invite, account and incoming
// code joins, approvals, bindings and adoptions all read joiningOut and refuse. Admissions that began before the flag
// finish first: invite and code admissions commit under admitMu (taken and released once here), account admissions and
// approvals are counted in accountAdmissions (waited for here, bounded by ctx). No lock is held afterwards, so the join
// never holds an admission lock while it waits on a peer, and two nodes joining each other both refuse at once.
func (d *Daemon) beginOutgoingJoin(ctx context.Context) (end func(), err error) {
	if !d.joiningOut.CompareAndSwap(0, 1) {
		return nil, errors.New("another join is running on this node")
	}
	var once sync.Once
	end = func() { once.Do(func() { d.joiningOut.Store(0) }) }
	d.admitMu.Lock()
	//nolint:staticcheck // An empty critical section on purpose: it waits for admissions already under way.
	d.admitMu.Unlock()
	for d.accountAdmissions.Load() != 0 {
		select {
		case <-ctx.Done():
			end()
			return nil, ctx.Err()
		case <-time.After(20 * time.Millisecond):
		}
	}
	return end, nil
}
