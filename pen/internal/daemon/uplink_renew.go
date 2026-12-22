package daemon

import (
	"context"
	"crypto/sha256"
	"errors"
	"slices"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
)

// Uplink renewal after a routine entitlement refresh.
//
// A relay that checks entitlements reads the JWT on the uplink's upgrade and closes the uplink when that JWT expires
// (relayserver armEntitlementExpiry), so an uplink must move to the refreshed token before the old one runs out. The
// refresh loop renews about five minutes before expiry. Before this, an allowed -> allowed refresh redialed every
// uplink at once: each relay saw the node go offline at the same moment, every relayed session ended together, and
// races in that window could only land on whichever relay came back first.
//
// renewUplinks instead renews one relay at a time, in configured order, and each renewal is make-before-break: a
// second uplink to the same relay dials with the new token while the old one keeps serving, and the old one is
// retired only once the relay took the new one (its first pong, or the relay replacing the old socket with 4409).
// The relay therefore always has an authenticated uplink for the node. Sessions the relay carried on the old uplink
// still end when the relay replaces it (contract "Node side of the uplink"); only an in-band token renewal in the
// relay protocol could keep them.

const (
	// defaultUplinkRenewGap is the pause between two relays' renewals, so the sessions the first one ended can
	// reconnect before the next relay renews.
	defaultUplinkRenewGap = 3 * time.Second
	// defaultUplinkRenewTimeout bounds the wait for a renewed uplink to be taken by its relay; past it the renewal of
	// that relay is given up and its old uplink keeps running (it redials with the current token when it drops).
	defaultUplinkRenewTimeout = 20 * time.Second
)

func (d *Daemon) uplinkRenewGap() time.Duration {
	if d.opt.UplinkRenewGap > 0 {
		return d.opt.UplinkRenewGap
	}
	return defaultUplinkRenewGap
}

func (d *Daemon) uplinkRenewTimeout() time.Duration {
	if d.opt.UplinkRenewTimeout > 0 {
		return d.opt.UplinkRenewTimeout
	}
	return defaultUplinkRenewTimeout
}

// tokenDigest identifies an entitlement token without keeping a second copy of it.
func tokenDigest(tok string) [32]byte { return sha256.Sum256([]byte(tok)) }

// renewUplinks moves every uplink to the current entitlement token, one relay at a time (see above). A later call
// supersedes a renewal still under way: that run stops before its next relay, and the new one starts only once it has
// ended, so two renewals never hold fresh uplinks for the same slot at once. A renewal already waiting for its relay
// is never cut short by this: its fresh uplink may have sent its answer, and a relay that authenticated a socket the
// node had already closed would replace the live uplink with it and lose the node.
func (d *Daemon) renewUplinks() {
	parent := d.runContext()
	if parent == nil {
		return
	}
	ctx, cancel := context.WithCancel(parent)
	done := make(chan struct{})
	d.renewMu.Lock()
	if d.renewCancel != nil {
		d.renewCancel()
	}
	prev := d.renewDone
	d.renewCancel, d.renewDone = cancel, done
	d.renewMu.Unlock()
	d.spawn(func() {
		defer close(done)
		defer cancel()
		if prev != nil {
			<-prev
		}
		d.renewUplinksRun(parent, ctx)
	})
}

// renewUplinksRun renews the slots in turn; ctx ends when a later renewal supersedes this one, run when the daemon stops.
func (d *Daemon) renewUplinksRun(run, ctx context.Context) {
	if ctx.Err() != nil {
		return
	}
	tok := d.entitlementToken()
	want := tokenDigest(tok)
	d.upMu.Lock()
	if d.halted != "" {
		d.upMu.Unlock()
		return
	}
	slots := slices.Clone(d.slots)
	d.upMu.Unlock()
	// A slot that is not up has no socket to lose: it dials with the new token now instead of after its backoff.
	for _, sl := range slots {
		if sl.get() != "up" {
			sl.up.Redial()
		}
	}
	renewed := 0
	for _, sl := range slots {
		if ctx.Err() != nil {
			return
		}
		if sl.get() != "up" || sl.dialedDigest() == want {
			continue
		}
		// A relay that takes in-band renewals (contract v1.21) gets the token on the live socket: no new socket, and
		// the sessions the uplink carries go on. Others, and a renewal the relay refuses, replace the socket.
		if d.renewInBand(ctx, sl, tok, want) {
			continue
		}
		if renewed > 0 {
			t := time.NewTimer(d.uplinkRenewGap())
			select {
			case <-ctx.Done():
				t.Stop()
				return
			case <-t.C:
			}
		}
		if d.renewSlot(run, sl) {
			renewed++
		}
	}
}

// inBandRenewTimeout bounds the wait for a relay's answer to an in-band renewal.
const inBandRenewTimeout = 10 * time.Second

// renewInBand hands sl's relay tok on its live socket; true once the relay took it.
func (d *Daemon) renewInBand(ctx context.Context, sl *uplinkSlot, tok string, want [32]byte) bool {
	if !sl.up.AuthRefreshOffered() {
		return false
	}
	rctx, cancel := context.WithTimeout(ctx, inBandRenewTimeout)
	defer cancel()
	if err := sl.up.RefreshAuth(rctx, tok); err != nil {
		if !errors.Is(err, relay.ErrAuthRefreshUnsupported) && ctx.Err() == nil {
			d.opt.Logf("%s: in-band entitlement renewal failed (%v); renewing the uplink socket", sl.url, err)
		}
		return false
	}
	sl.setDialed(want)
	d.opt.Logf("%s: uplink renewed in band with the refreshed entitlement", sl.url)
	return true
}

// renewSlot replaces old with a fresh uplink to the same relay once the relay took the fresh one; false when old is
// no longer a live slot or the relay did not take the fresh uplink in time (old then keeps running).
// It waits until the relay took the fresh uplink, UplinkRenewTimeout passed, a restart of the uplinks dropped the
// renewal, or the daemon stopped (ctx).
func (d *Daemon) renewSlot(ctx context.Context, old *uplinkSlot) bool {
	d.relaysMu.Lock()
	d.upMu.Lock()
	if d.halted != "" || d.runCtx == nil || !slices.Contains(d.slots, old) {
		d.upMu.Unlock()
		d.relaysMu.Unlock()
		return false
	}
	fresh := d.newSlotLocked(old.url, old.source, old)
	d.renewing = append(d.renewing, fresh)
	d.upMu.Unlock()
	d.relaysMu.Unlock()

	t := time.NewTimer(d.uplinkRenewTimeout())
	taken := false
	select {
	case <-fresh.taken:
		taken = true
	case <-t.C:
	case <-fresh.dropped:
	case <-ctx.Done():
	}
	t.Stop()
	// A fresh uplink the relay already took is kept even when the wait ended for another reason: the relay has dropped
	// the old socket for it, and cancelling it would leave the relay without the node.
	select {
	case <-fresh.taken:
		taken = true
	default:
	}

	d.relaysMu.Lock()
	d.upMu.Lock()
	tracked := slices.Contains(d.renewing, fresh)
	d.renewing = slices.DeleteFunc(d.renewing, func(s *uplinkSlot) bool { return s == fresh })
	i := slices.Index(d.slots, old)
	old.renewal.Store(nil)
	if !taken || !tracked || i < 0 || d.halted != "" {
		fresh.retired.Store(true)
		fresh.cancel()
		d.noteAbandonedRenewalLocked(old.url)
		replaced := old.replacedDuringRenewal.Load()
		d.upMu.Unlock()
		// The old slot's drops were held back while the renewal ran: report what it is now, under relaysMu, which
		// orders this with the slot's own later callbacks (they no longer see the renewal).
		wentDown := i >= 0 && !old.connected.Load() && old.get() == "up"
		if wentDown {
			d.setUplinkStateLocked(old, "connecting")
		}
		d.relaysMu.Unlock()
		if wentDown {
			d.writeDaemonJSON(d.now())
		}
		if replaced && i >= 0 {
			// The relay took the fresh uplink and dropped the old one, then the fresh one went: dial again at once.
			old.up.Redial()
		}
		if !taken && ctx.Err() == nil {
			d.opt.Logf("%s: the relay did not take the renewed uplink in time; keeping the current one", old.url)
		}
		return false
	}
	old.retired.Store(true)
	d.slots[i] = fresh
	old.cancel()
	fresh.renews.Store(nil)
	d.upMu.Unlock()
	// The fresh slot's own callbacks have kept its state since it dialed (they run under relaysMu, so they come before
	// or after this, never inside it); the swap only publishes it and latches the relay-up marks it now counts for.
	d.setUplinkStateLocked(fresh, fresh.get())
	d.relaysMu.Unlock()
	d.writeDaemonJSON(d.now())
	d.opt.Logf("%s: uplink renewed with the refreshed entitlement", old.url)
	if old.lostDuringRenewal.Load() {
		// The relay had no uplink of this node for a while: a recovery, which syncs with everyone.
		d.spawn(func() { d.pushAll(d.runCtx) })
	}
	return true
}

// cancelRenewalsLocked ends every renewal uplink still waiting for its relay (upMu held): the slots it would replace
// are being stopped or rebuilt.
func (d *Daemon) cancelRenewalsLocked() {
	for _, sl := range d.renewing {
		sl.retired.Store(true)
		sl.cancel()
		sl.markDropped()
		d.noteAbandonedRenewalLocked(sl.url)
	}
	d.renewing = nil
}

// abandonedRenewalWindow is how long after giving up a renewal uplink a 4409 on the same relay is taken for that
// uplink's late authentication: past the relay's authentication timeout (10 s) for the given-up socket, with margin.
const abandonedRenewalWindow = 30 * time.Second

// noteAbandonedRenewalLocked records that a renewal uplink to url was given up (upMu held). Its answer may still reach
// the relay, which would then replace the node's live uplink there with a socket the node has closed.
func (d *Daemon) noteAbandonedRenewalLocked(url string) {
	if d.renewAbandoned == nil {
		d.renewAbandoned = map[string]time.Time{}
	}
	d.renewAbandoned[url] = time.Now()
}

// takeAbandonedRenewal reports, once, whether a renewal uplink to url was given up within abandonedRenewalWindow: a
// 4409 on url now is most likely that socket's late authentication, not another pen with this node's identity.
func (d *Daemon) takeAbandonedRenewal(url string) bool {
	d.upMu.Lock()
	defer d.upMu.Unlock()
	at, ok := d.renewAbandoned[url]
	delete(d.renewAbandoned, url)
	return ok && time.Since(at) < abandonedRenewalWindow
}

// uplinksRenewedTo reports whether every slot is up on tok (tests).
func (d *Daemon) uplinksRenewedTo(tok string) bool {
	want := tokenDigest(tok)
	d.upMu.Lock()
	defer d.upMu.Unlock()
	for _, sl := range d.slots {
		if sl.get() != "up" || sl.dialedDigest() != want {
			return false
		}
	}
	return len(d.slots) > 0
}
