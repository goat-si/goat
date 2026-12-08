package daemon

import (
	"context"
	"errors"
	"os"
	"slices"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Relay recovery. A node that slept while its mesh moved to other relays (the relay it has configured retired, or
// still answers but nobody uses it) would stay unreachable until someone ran goat2-pen relay add. With
// Options.FallbackRelays (the CLI passes relays.List, this build's channel list, the same list a phone may dial) the
// node recovers on its own, and only ever onto relays on that list:
//
//   - Dials to members race the list's other relays after every configured and learned relay failed without the
//     member's answer (pathrace.OpenPathsFallback, as a phone does).
//   - A listed relay a member answered on, or reached this node on, is learned: kept in relays-learned.json and given
//     an uplink beside the configured ones. Nothing else ever adds to it, and every use filters it through the list
//     again, so a stale or edited file cannot name a relay off the list.
//   - When no configured or learned uplink has been up for RelayFallbackAfter, the node also opens uplinks on the
//     list's other relays ("fallback"), and closes them again once a configured or learned uplink is up.
//
// Recovery applies only to a node with at least one configured relay on the list: a node on private relays, or in
// direct / Tailscale-only mode, never dials a relay it was not given. config.json is never changed by it; an explicit
// relay change (op relays, a mesh replacement, a reconnect that loads another list) forgets what was learned.

const (
	relaySourceLearned  = "learned"
	relaySourceFallback = "fallback"
	learnedRelaysName   = "relays-learned.json"
	// defaultRelayFallbackAfter is how long a node waits with no configured or learned uplink up before it opens
	// fallback uplinks: past the first reconnect attempts of a relay that is only briefly gone.
	defaultRelayFallbackAfter = 30 * time.Second
	// recoveryChecks is how many checks span RelayFallbackAfter.
	recoveryChecks = 3
)

// learnedRelaysFile is relays-learned.json. Configured is the configured list the relays were learned under: a file
// learned under another list (config.json edited while the daemon was down) is ignored, as a live relay change forgets.
type learnedRelaysFile struct {
	Relays     []string `json:"relays"`
	Configured []string `json:"configured"`
}

// relayPlan is the relays a node uses: its configured ones, the learned ones and, when it is eligible for recovery,
// the list's remaining ones (fallback). Each relay origin appears once.
type relayPlan struct {
	configured, learned, fallback []string
}

// mesh is the relays the node's own sessions run on before any fallback: configured, then learned.
func (p relayPlan) mesh() []string { return append(slices.Clip(p.configured), p.learned...) }

// onList returns list's spelling of the relay u names (the same origin), or "" when u is on no entry.
func onList(list []string, u string) string {
	o, err := wire.RelayOrigin(u)
	if err != nil {
		return ""
	}
	for _, l := range list {
		if lo, err := wire.RelayOrigin(l); err == nil && lo == o {
			return l
		}
	}
	return ""
}

func (d *Daemon) relayPlan() relayPlan {
	d.cfgMu.Lock()
	p := relayPlan{configured: slices.Clone(d.cfg.RelayList())}
	stored := slices.Clone(d.learned)
	d.cfgMu.Unlock()
	if d.opt.FallbackRelays == nil {
		return p
	}
	list := d.opt.FallbackRelays()
	have := map[string]bool{}
	eligible := false
	for _, u := range p.configured {
		if o, err := wire.RelayOrigin(u); err == nil {
			have[o] = true
		}
		if onList(list, u) != "" {
			eligible = true
		}
	}
	if !eligible {
		return p
	}
	add := func(dst *[]string, u string) {
		o, err := wire.RelayOrigin(u)
		if err != nil || have[o] {
			return
		}
		have[o] = true
		*dst = append(*dst, u)
	}
	for _, u := range stored {
		if l := onList(list, u); l != "" {
			add(&p.learned, l)
		}
	}
	for _, l := range list {
		add(&p.fallback, l)
	}
	return p
}

// loadLearnedRelays reads relays-learned.json (New). A file that cannot be read counts as none; it is never trusted
// beyond the list (relayPlan filters every entry).
func loadLearnedRelays(d *Daemon) {
	var f learnedRelaysFile
	found, err := d.st.ReadJSON(learnedRelaysName, &f)
	if err != nil {
		d.opt.Logf("%s: %v (no learned relays)", learnedRelaysName, err)
		return
	}
	if !found {
		return
	}
	if !slices.Equal(f.Configured, d.cfg.RelayList()) {
		d.opt.Logf("%s: learned under other configured relays; forgetting them", learnedRelaysName)
		return
	}
	if len(f.Relays) > mesh.MaxTokenRelays {
		f.Relays = f.Relays[len(f.Relays)-mesh.MaxTokenRelays:]
	}
	d.learned = f.Relays
}

// noteMemberRelay learns u when an authenticated member answered this node on it, or reached it there, and u is one of
// the list's relays this node did not use yet (a fallback). Any other URL changes nothing.
func (d *Daemon) noteMemberRelay(u string) {
	if u == "" || u == relay.DirectLabel || d.opt.FallbackRelays == nil || !slices.Contains(d.relayPlan().fallback, u) {
		return
	}
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	// Decided again under relaysMu, which orders it with relay changes and with the other learners.
	if !slices.Contains(d.relayPlan().fallback, u) {
		return
	}
	d.cfgMu.Lock()
	configured := slices.Clone(d.cfg.RelayList())
	d.learned = append(slices.DeleteFunc(slices.Clone(d.learned), func(s string) bool { return s == u }), u)
	if len(d.learned) > mesh.MaxTokenRelays {
		d.learned = d.learned[len(d.learned)-mesh.MaxTokenRelays:]
	}
	learned := slices.Clone(d.learned)
	d.cfgMu.Unlock()
	if err := d.st.WriteJSON(learnedRelaysName, learnedRelaysFile{Relays: learned, Configured: configured}, 0o600); err != nil {
		d.opt.Logf("%s: %v (the relay is kept until the daemon stops)", learnedRelaysName, err)
	}
	d.opt.Logf("%s: a member answered on this relay; keeping an uplink on it (learned)", u)
	d.upMu.Lock()
	found := false
	for _, sl := range d.slots {
		if sl.url == u {
			sl.source, found = relaySourceLearned, true
		}
	}
	if !found && d.runCtx != nil && d.halted == "" {
		d.addSlotLocked(u, relaySourceLearned)
	}
	d.upMu.Unlock()
	d.publishRelaysLocked()
}

// forgetLearnedRelays drops what was learned after an explicit relay change: the person's (or the new mesh's) list
// stands on its own. Callers hold relaysMu across the change and this, so no learner decides on the old list and
// writes after it; the uplinks restart afterwards (the caller's startUplinks).
func (d *Daemon) forgetLearnedRelays() {
	d.cfgMu.Lock()
	had := len(d.learned) > 0
	d.learned = nil
	d.cfgMu.Unlock()
	if err := os.Remove(d.st.Path(learnedRelaysName)); err != nil && !errors.Is(err, os.ErrNotExist) && had {
		d.opt.Logf("%s: %v", learnedRelaysName, err)
	}
}

// setFallback opens (on) or closes the fallback uplinks.
func (d *Daemon) setFallback(on bool) {
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	d.upMu.Lock()
	if d.runCtx == nil || d.halted != "" {
		d.fallbackOn = false
		d.upMu.Unlock()
		return
	}
	if d.fallbackOn == on {
		d.upMu.Unlock()
		return
	}
	d.fallbackOn = on
	if on {
		fallback := d.relayPlan().fallback
		d.opt.Logf("no relay uplink up for %v; also dialing this build's relays %v", d.relayFallbackAfter(), fallback)
		for _, u := range fallback {
			if !slices.ContainsFunc(d.slots, func(sl *uplinkSlot) bool { return sl.url == u }) {
				d.addSlotLocked(u, relaySourceFallback)
			}
		}
	} else {
		kept := make([]*uplinkSlot, 0, len(d.slots))
		for _, sl := range d.slots {
			if sl.source == relaySourceFallback {
				sl.cancel()
			} else {
				kept = append(kept, sl)
			}
		}
		d.slots = kept
	}
	d.upMu.Unlock()
	d.publishRelaysLocked()
}

func (d *Daemon) relayFallbackAfter() time.Duration {
	if d.opt.RelayFallbackAfter > 0 {
		return d.opt.RelayFallbackAfter
	}
	return defaultRelayFallbackAfter
}

// relayRecoveryLoop opens the fallback uplinks once no configured or learned uplink was up for RelayFallbackAfter (on
// recoveryChecks checks in a row, so time asleep never counts), and closes them once one is up again.
func (d *Daemon) relayRecoveryLoop(ctx context.Context) {
	if d.opt.FallbackRelays == nil {
		return
	}
	down := 0
	d.every(ctx, max(d.relayFallbackAfter()/recoveryChecks, time.Millisecond), func() {
		defer d.recoveryTicks.Add(1)
		fallback := d.relayPlan().fallback
		d.upMu.Lock()
		halted, on := d.halted, d.fallbackOn
		primaryUp := slices.ContainsFunc(d.slots, func(sl *uplinkSlot) bool {
			return sl.source != relaySourceFallback && sl.get() == "up"
		})
		d.upMu.Unlock()
		switch {
		case len(fallback) == 0 || halted != "" || primaryUp:
			down = 0
			if on {
				d.setFallback(false)
			}
		default:
			if down++; down >= recoveryChecks && !on {
				d.setFallback(true)
			}
		}
	})
}

// sourceRank orders relays as status and snapshots show them: configured, learned, fallback.
func sourceRank(source string) int {
	switch source {
	case relaySourceLearned:
		return 1
	case relaySourceFallback:
		return 2
	}
	return 0
}
