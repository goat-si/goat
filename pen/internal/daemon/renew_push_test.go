package daemon

import (
	"context"
	"fmt"
	"slices"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// pushLog records the node's member pushes and answers each with what answers names for the member ("taken" if none).
type pushLog struct {
	mu      sync.Mutex
	names   []string
	answers map[string]string
}

func (l *pushLog) push(_ context.Context, m mesh.Member, _ time.Duration) string {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.names = append(l.names, m.Name)
	if a := l.answers[m.Name]; a != "" {
		return a
	}
	return "taken"
}

func (l *pushLog) answer(name, a string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.answers = map[string]string{name: a}
}

// take returns the members pushed to since the last take, sorted.
func (l *pushLog) take() []string {
	l.mu.Lock()
	defer l.mu.Unlock()
	out := l.names
	l.names = nil
	slices.Sort(out)
	return out
}

func (l *pushLog) count() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return len(l.names)
}

// quiet fails when the node pushes to anyone within 300 ms.
func (l *pushLog) quiet(t *testing.T, what string) {
	t.Helper()
	for end := time.Now().Add(300 * time.Millisecond); time.Now().Before(end); {
		if n := l.take(); len(n) > 0 {
			t.Fatalf("%s pushed to %v, want nobody", what, n)
		}
		<-time.After(10 * time.Millisecond)
	}
}

// renewingMesh is an absentMesh of three members on two relays that renew by replacing the uplink socket; renew moves
// every uplink to a new token.
func renewingMesh(t *testing.T, ctx context.Context) (am *absentMesh, log *pushLog, renew func()) {
	t.Helper()
	pub, priv := genEntKey(t)
	log = &pushLog{}
	tokens := 0
	var nodeID string
	token := func() string {
		tokens++
		return rotateToken(t, priv, nodeID, fmt.Sprintf("jti_push_%d", tokens))
	}
	am = startAbsentMesh(t, ctx, []*relaytest.Server{legacyRelay(t, pub), legacyRelay(t, pub)}, []string{"", "", ""}, func(d *Daemon) {
		nodeID = d.nodeID
		d.opt.Now = time.Now
		d.opt.ZeroRelayAnonymous = true
		d.opt.UplinkRenewGap = 100 * time.Millisecond
		d.pushFunc = log.push
		d.localAcct = &LocalAccountState{AccountID: "acct_rotate_01", EntitlementRaw: []byte(token())}
	})
	return am, log, func() {
		t.Helper()
		next := token()
		if !am.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", next) {
			t.Fatal("the refresh was refused")
		}
		waitCondition(t, 10*time.Second, func() bool { return am.d.uplinksRenewedTo(next) })
	}
}

// A renewed uplink that replaces a live one tells only the members that missed something: nobody when everyone is
// current, a member whose last push was not taken, and everyone once the record set moved on without a push. A first
// uplink and one that comes back after a loss still tell everyone.
func TestARenewedUplinkPushesOnlyToMembersThatAreBehind(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, renew := renewingMesh(t, ctx)
	all := []string{"absent-a", "absent-b", "absent-c"}
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 2*len(all) })
	if got := log.take(); len(got) != 2*len(all) {
		t.Fatalf("two first uplinks pushed to %v, want each member twice", got)
	}

	renew()
	log.quiet(t, "renewing both uplinks with every member current")

	// absent-b misses the revoke of absent-a: its relay is busy.
	log.answer("absent-b", "not taken: the relay is busy (4429); run goat2-pen push to retry")
	if _, err := am.d.revoke(ctx, am.member(t, 0).SignPub, false); err != nil {
		t.Fatal(err)
	}
	if got := log.take(); !slices.Equal(got, []string{"absent-b", "absent-c"}) {
		t.Fatalf("the revoke was pushed to %v", got)
	}
	log.answer("", "")
	renew()
	waitFor(t, 5*time.Second, "the member that missed the revoke was not told at the renewal", func() bool { return log.count() > 0 })
	if got := log.take(); !slices.Equal(got, []string{"absent-b"}) {
		t.Fatalf("the renewal pushed to %v, want absent-b alone, once", got)
	}
	log.quiet(t, "the renewal after the missed revoke arrived")

	// A record nobody was told of makes every member's last push too old.
	if _, err := am.d.mesh().Append(am.id, mesh.TypeName, 9, mesh.Fields{Subject: am.d.selfKey(), Name: "home-2"}); err != nil {
		t.Fatal(err)
	}
	am.d.viewChanged()
	renew()
	waitFor(t, 5*time.Second, "the renewal did not bring the new record to every member", func() bool { return log.count() >= 2 })
	if got := log.take(); !slices.Equal(got, []string{"absent-b", "absent-c"}) {
		t.Fatalf("the renewal pushed to %v, want both members once", got)
	}

	am.relays[0].DropUplink(am.d.NodeID())
	waitFor(t, 10*time.Second, "an uplink that came back after a loss did not push to every member", func() bool { return log.count() >= 2 })
	if got := log.take(); !slices.Equal(got, []string{"absent-b", "absent-c"}) {
		t.Fatalf("the recovered uplink pushed to %v, want both members once", got)
	}
}

// A relay that loses the live uplink before it takes the renewal had no uplink of the node for a while. That is a
// recovery: every member is told, though the renewal uplink had already sent its answer when the old one was lost.
func TestAnUplinkLostDuringItsRenewalStillPushesToEveryMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	am, log, _ := renewingMesh(t, ctx)
	waitFor(t, 10*time.Second, "the first uplinks did not push to every member", func() bool { return log.count() >= 6 })
	log.take()
	am.d.upMu.Lock()
	old := am.d.slots[0]
	am.d.upMu.Unlock()
	release := am.relays[0].HoldNextUplinkMessage()
	defer release()
	renewed := make(chan bool, 1)
	go func() { renewed <- am.d.renewSlot(ctx, old) }()
	waitCondition(t, 5*time.Second, func() bool { return old.renewal.Load() != nil && old.renewal.Load().connected.Load() })
	log.quiet(t, "a renewal uplink with every member current")
	am.relays[0].DropUplink(am.d.NodeID())
	waitFor(t, 5*time.Second, "the loss of the old uplink was not noted", old.lostDuringRenewal.Load)
	release()
	if !<-renewed {
		t.Fatal("the relay did not take the renewal")
	}
	waitFor(t, 5*time.Second, "nobody was told after the uplink was lost", func() bool { return log.count() >= 3 })
}
