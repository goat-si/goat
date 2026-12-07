package daemon

import (
	"context"
	"time"
)

// defaultLANAdviceWindow is how long a run waits for a relay uplink before it advises keeping connections on this
// network on (docs/design/pen-lan-off.md rule 5).
const defaultLANAdviceWindow = 3 * time.Minute

// lanAdviceLoop decides this run's advice for connections on this network, and publishes it in status and the
// snapshot; the host stores the first advice it sees as the person's setting. "off" as soon as any relay uplink is up
// (the node keeps working through it); after the window with no uplink up, "lan" when something reaches this node
// directly (meantToBeReached: another member, a live invite, a paired phone or pairing code) and "off" otherwise. A
// transient "connecting" never decides anything, and nothing is kept across runs: a restart starts the window again.
// Once decided the advice follows the node (followLANAdvice), so the host's reason line stays true (slice 2a review r2).
func (d *Daemon) lanAdviceLoop(ctx context.Context) {
	window := d.opt.LANAdviceWindow
	if window <= 0 {
		window = defaultLANAdviceWindow
	}
	every := min(window/10, 5*time.Second)
	if every < 10*time.Millisecond {
		every = 10 * time.Millisecond
	}
	start := time.Now()
	t := time.NewTicker(every)
	defer t.Stop()
	decided := false
	for {
		if !decided {
			if advice := d.publishLANAdvice(time.Since(start) >= window); advice != "" {
				d.opt.Logf("direct: advice for connections on this network: %s", advice)
				decided = true
			}
		} else if advice, changed := d.followLANAdvice(window); changed {
			d.opt.Logf("direct: advice for connections on this network is now %s", advice)
		}
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-t.C:
		}
	}
}

// publishLANAdvice decides and, once decided, publishes the advice in one step under relaysMu, so no relay transition
// or deletion hold lands between the look and the published answer (slice 2a review r1). Whether something reaches
// the node directly is read before relaysMu is taken: it is not relay state, and its locks stay out of relaysMu's order.
func (d *Daemon) publishLANAdvice(windowOver bool) string {
	reached := windowOver && d.meantToBeReached()
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	advice := d.lanAdviceLocked(windowOver, reached)
	if advice != "" {
		d.mu.Lock()
		d.lanAdvice = advice
		d.publishSnapshotLocked()
		d.mu.Unlock()
	}
	return advice
}

// decideLANAdvice is one look at the inputs without publishing; "" means undecided.
func (d *Daemon) decideLANAdvice(windowOver bool) string {
	reached := windowOver && d.meantToBeReached()
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	return d.lanAdviceLocked(windowOver, reached)
}

// lanAdviceLocked decides from the inputs; relaysMu is held. A relay counts once a configured uplink reached up during
// this run, even if it dropped again (latched in setUplinkState), unless a deletion hold is on: the hold keeps every
// uplink down, so the node has no usable relay (slice 1 review r2); setting a hold clears the latch and an up while
// one holds never sets it, so an up seen under a hold does not count once it lifts.
func (d *Daemon) lanAdviceLocked(windowOver, reached bool) string {
	if d.relayReachedUp.Load() && !d.deletionHolds() {
		return "off"
	}
	if !windowOver {
		return ""
	}
	if reached {
		return "lan"
	}
	return "off"
}

// followLANAdvice re-decides a decided advice from the node's state now and publishes a change: "off" while a relay
// uplink is up or was up within the window (a reconnect does not flip it), "lan" when none was and something reaches
// the node directly, "off" otherwise; a deletion hold counts as no relay. The host adopts only the first advice; later
// ones change only the reason it shows. Reachability is read before relaysMu, as in publishLANAdvice.
func (d *Daemon) followLANAdvice(window time.Duration) (string, bool) {
	reached := d.meantToBeReached()
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	advice := "off"
	if !d.relayUsableLocked(window) && reached {
		advice = "lan"
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	if advice == d.lanAdvice {
		return advice, false
	}
	d.lanAdvice = advice
	d.publishSnapshotLocked()
	return advice, true
}

// relayUsableLocked reports a configured relay uplink up now or up within window, with no deletion hold; relaysMu is
// held.
func (d *Daemon) relayUsableLocked(window time.Duration) bool {
	if d.deletionHolds() {
		return false
	}
	if last := d.relayLastUp.Load(); last != 0 && time.Since(time.Unix(0, last)) < window {
		return true
	}
	d.upMu.Lock()
	defer d.upMu.Unlock()
	for _, sl := range d.slots {
		if sl.get() == "up" {
			return true
		}
	}
	return false
}

// currentLANAdvice is the advice decided so far ("" while undecided).
func (d *Daemon) currentLANAdvice() string {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.lanAdvice
}
