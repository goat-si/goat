package daemon

import (
	"context"
	"time"
)

// Relay uplinks of a signed-out node (Options.ZeroRelayAnonymous). The gate keeps a machine nobody is meant to reach
// off the relays before sign-in. It does not keep off a machine that is meant to be reached (coordinator rule,
// 2026-12-04, from DECISIONS.md "the device mesh keeps working when any one machine or relay is down"): a member of a
// mesh with another member (joined by invite, or it admitted one), or a node holding a live join invite, which must be
// answerable over a relay; and (coordinator decision 2026-12-04, option 1) a host a person paired a phone with, or that
// shows a pairing code: its goat2 registration lists a phone, or holds a pairing invite that has not expired (a burned
// one still counts until then, so the moment between the burn and the phone's listing does not drop the uplinks).

// defaultReachEvery is how often a signed-out node rechecks, so an invite that expires takes its uplinks with it.
const defaultReachEvery = 30 * time.Second

// meantToBeReached reports a signed-out node that something needs to reach over a relay. It takes no daemon lock
// beyond the mesh, invite and service books' own.
func (d *Daemon) meantToBeReached() bool {
	v := d.view()
	if _, member := v.Members[d.selfKey()]; !member {
		return false // revoked, or no longer in its mesh: nobody is meant to reach it
	}
	if len(v.Members) > 1 {
		return true
	}
	if d.inviteBook().AnyLive(d.now()) {
		return true
	}
	return d.svc.phoneReachable(d.now())
}

// phoneReachable reports a current goat2 registration that lists a phone or holds an unexpired pairing invite.
func (b *serviceBook) phoneReachable(now time.Time) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	reg := b.byName[clientsService]
	if reg == nil || reg.ended {
		return false
	}
	if len(reg.clients) > 0 {
		return true
	}
	return reg.invite != nil && now.Before(reg.invite.expires)
}

// hasSoloBlocker fails closed on solo mesh replacement whenever a live goat2 service registration
// holds paired clients, an unexpired pairing invite, or an unvouched initial client list.
func (b *serviceBook) hasSoloBlocker(now time.Time) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	reg := b.byName[clientsService]
	if reg == nil || reg.ended {
		return false
	}
	if len(reg.clients) > 0 {
		return true
	}
	if reg.invite != nil && now.Before(reg.invite.expires) {
		return true
	}
	if reg.gen == 0 || reg.vouched != reg.gen {
		return true
	}
	return false
}

// pokeReach asks the reach loop to recheck the uplinks; it never blocks, so a caller may hold any lock.
func (d *Daemon) pokeReach() {
	select {
	case d.reach <- struct{}{}:
	default:
	}
}

// reachLoop reconciles the uplinks of a gated node whenever something that decides its reachability changed, and
// every ReachEvery for expiries.
func (d *Daemon) reachLoop(ctx context.Context) {
	if !d.opt.ZeroRelayAnonymous {
		return
	}
	every := d.opt.ReachEvery
	if every <= 0 {
		every = defaultReachEvery
	}
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-d.reach:
		case <-t.C:
		}
		d.reconcileAccountUplinks(false)
		d.reachChecks.Add(1)
	}
}
