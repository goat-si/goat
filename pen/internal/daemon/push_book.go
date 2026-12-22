package daemon

import (
	"context"
	"sync"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

// pushBook remembers, for each member, the record set its last push carried, so that a renewed uplink can leave out the
// members that miss nothing.
type pushBook struct {
	mu    sync.Mutex
	taken map[string]pushedSet // by nodeId; a member whose last push was not taken has none
}

type pushedSet struct {
	store    *mesh.Store
	revision uint64
}

func (b *pushBook) note(nodeID string, carried pushedSet, result string) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if result != "taken" || carried.store == nil {
		delete(b.taken, nodeID)
		return
	}
	if b.taken == nil {
		b.taken = map[string]pushedSet{}
	}
	b.taken[nodeID] = carried
}

// behind returns the members whose last push was not taken or carried another set than cur, and forgets every node that
// is not among members.
func (b *pushBook) behind(members []mesh.Member, cur pushedSet) []mesh.Member {
	b.mu.Lock()
	defer b.mu.Unlock()
	var out []mesh.Member
	kept := make(map[string]pushedSet, len(members))
	for _, m := range members {
		set, ok := b.taken[m.NodeID]
		if ok {
			kept[m.NodeID] = set
		}
		if !ok || set != cur {
			out = append(out, m)
		}
	}
	b.taken = kept
	return out
}

// recordSet names the node's record set as it is now.
func (d *Daemon) recordSet() pushedSet {
	st := d.mesh()
	if st == nil {
		return pushedSet{}
	}
	return pushedSet{store: st, revision: st.Revision()}
}

// pushBehind syncs with the members that missed something: those whose last push was not taken, and those whose last
// push is older than the current record set.
func (d *Daemon) pushBehind(ctx context.Context) []PushResult {
	cur := d.recordSet()
	return d.pushTo(ctx, d.pushed.behind(d.view().SortedMembers(), cur))
}
