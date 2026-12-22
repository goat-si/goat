package daemon

import (
	"slices"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
)

// raftService is the service stream of GOAT's control record.
const raftService = "goat2-raft"

// raftOfflineWait bounds how long a relay's 4404 holds back a Raft stream: a machine that is back must be able to take
// part in its group before the others start an election.
const raftOfflineWait = 5 * time.Second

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
