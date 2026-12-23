package daemon

import (
	"slices"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// raftService is the service stream of GOAT's control record.
const raftService = "goat2-raft"

// raftOfflineWait bounds how long a relay's 4404 holds back a Raft stream. Raft paces its dials to an unreachable
// machine itself, and the two waits add up: in restart sweeps with this memory in front, 2 s led to elections (18 in
// 960 runs) and 1 s to none.
const raftOfflineWait = time.Second

// startOfflineDial starts the offline memory's side of one op service.dial to member m, over plan's relays with the
// entitlement token tok. The caller has checked m against the view: the memory never stands in for that.
func (d *Daemon) startOfflineDial(m mesh.Member, service, tok string, plan relayPlan) *pathrace.OfflineDial {
	wait := pathrace.OfflineMaxWait
	if service == raftService {
		wait = raftOfflineWait
	}
	digest := tokenDigest(tok)
	basis := strings.Join([]string{
		string(digest[:]),
		networkBasis(d.interfaceAddrs()),
		strings.Join(plan.mesh(), "\n"),
		strings.Join(plan.fallback, "\n"),
	}, "\x00")
	return d.offline.Dial(m.NodeID, m.NoisePub, wait, basis)
}

// noteDialOffline shows member m offline and counts it as behind, as a failed push does, when the dial that off belongs to found it gone: its
// race ended 4404 (err), so no direct address answered either, and every relay said so twice in a row. seenBefore is
// sightings before the dial: a member seen since is there, whatever the relays answered earlier in the dial.
func (d *Daemon) noteDialOffline(m mesh.Member, off *pathrace.OfflineDial, err error, seenBefore uint64) {
	if relay.CodeOf(err) != wire.CodeOffline {
		return
	}
	if d.markDialOffline(m, off, seenBefore) {
		d.pushed.note(m.NodeID, pushedSet{}, "offline")
	}
}

func (d *Daemon) markDialOffline(m mesh.Member, off *pathrace.OfflineDial, seenBefore uint64) bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	s := d.seen[m.SignPub]
	// Under d.mu, which orders this with every sighting; a reset meanwhile makes Offline false.
	if !s.Online || s.sightings != seenBefore || !off.Offline() {
		return false
	}
	s.Online = false
	d.seen[m.SignPub] = s
	d.publishSnapshotLocked()
	return true
}

// sightings is how often m was seen online so far.
func (d *Daemon) sightings(m mesh.Member) uint64 {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.seen[m.SignPub].sightings
}

// networkBasis names the networks this machine is on: its usable interface addresses. Loopback, link-local and
// carrier-less ones are left out, so a virtual interface that comes and goes is not a network change.
func networkBasis(addrs []IfaceAddr) string {
	var out []string
	for _, a := range addrs {
		if a.Loopback || a.NoCarrier || a.Addr.IsLoopback() || a.Addr.IsLinkLocalUnicast() {
			continue
		}
		out = append(out, a.Name+" "+a.Addr.String())
	}
	slices.Sort(out)
	return strings.Join(out, "\n")
}
