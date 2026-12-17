package daemon

import (
	"context"
	"slices"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// fleetResetAccount is the account of the issue #6233 tests.
var fleetResetAccount = login.Account{AccountID: "acct_fleet_6233", Sub: "google-sub-6233", Email: "fleet@trygoat.ai", Provider: login.ProviderGoogle}

func sortedMemberIDs(ls LsReply) []string {
	var ids []string
	for _, m := range ls.Members {
		ids = append(ids, m.NodeID)
	}
	slices.Sort(ids)
	return ids
}

// fleetResetSetup signs an old one-machine mesh in to fleetResetAccount and returns the fake, the old mesh's id, and
// a running mesh of two machines (mac-mini founded it, mac-studio joined by invite) that is not bound to any account.
func fleetResetSetup(t *testing.T, ctx context.Context, rs *relaytest.Server) (*logintest.Server, string, *node, *node) {
	t.Helper()
	f := loginFake(t)
	f.Interval = 1
	acct := fleetResetAccount
	f.AutoApprove = &acct
	old := founder(t, ctx, rs, "old-macbook", nil)
	if _, err := old.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("old machine sign-in: %v", err)
	}
	oldMesh, nodes := f.Registry(acct.CanonicalAccountID())
	if oldMesh == "" || len(nodes) != 1 {
		t.Fatalf("the old machine's sign-in registered mesh %q with %d machines", oldMesh, len(nodes))
	}
	b := founder(t, ctx, rs, "mac-mini", nil)
	c := joiner(t, ctx, rs, b.invite(t, time.Minute), "mac-studio")
	return f, oldMesh, b, c
}

// Issue #6233 through the app's sign-in: the account still holds an older one-machine mesh and this machine is in a
// mesh of several machines. The sign-in keeps the mesh (conflict_non_solo, multi_member_mesh) and its reason names
// both ways on; once the account's fleet registration is reset, the next sign-in binds the multi-machine mesh as it is.
func TestDaemonSignInKeepsAMultiMachineMeshAndBindsItOnceTheAccountsFleetIsReset(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, oldMesh, b, c := fleetResetSetup(t, ctx, rs)
	key := fleetResetAccount.CanonicalAccountID()
	cur := b.ls(t).MeshID
	members := sortedMemberIDs(b.ls(t))
	if len(members) != 2 {
		t.Fatalf("mac-mini lists %v, want 2 members", members)
	}

	res, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("sign-in on the multi-machine mesh: %v", err)
	}
	mj := res.MeshJoin
	if mj == nil || mj.State != "conflict_non_solo" || mj.Blocker != "multi_member_mesh" || mj.MeshID != cur || mj.TargetMeshID != oldMesh {
		t.Fatalf("meshJoin = %+v, want conflict_non_solo/multi_member_mesh from %s to %s", mj, cur, oldMesh)
	}
	for _, want := range []string{oldMesh, "Leave this fleet", login.FleetResetHelpURL, "sign in again"} {
		if !strings.Contains(mj.Reason, want) {
			t.Fatalf("the conflict reason does not say %q: %s", want, mj.Reason)
		}
	}
	if strings.Contains(mj.Reason, "/reset") || strings.Contains(mj.Reason, "/device") {
		t.Fatalf("the conflict reason points at a sign-in page that has no reset: %s", mj.Reason)
	}
	// The host keeps the first 240 characters of a reason (goat2-host-ws sanitize_pen_error): all of it must fit.
	if n := utf8.RuneCountInString(mj.Reason); n > 240 {
		t.Fatalf("the conflict reason has %d characters, the host keeps 240: %s", n, mj.Reason)
	}
	if ls := b.ls(t); ls.MeshID != cur || !slices.Equal(sortedMemberIDs(ls), members) || ls.Account != nil {
		t.Fatalf("the refused sign-in changed the mesh: mesh %s (want %s), members %v (want %v), account %+v", ls.MeshID, cur, sortedMemberIDs(ls), members, ls.Account)
	}
	if got, nodes := f.Registry(key); got != oldMesh || len(nodes) != 1 {
		t.Fatalf("the refused sign-in changed the account's registration: mesh %q with %d machines, want %s with 1", got, len(nodes), oldMesh)
	}

	// The operator reset of the account's fleet registration (the login service has no self-service one yet).
	f.Reset(key)
	res, err = b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("sign-in after the reset: %v", err)
	}
	if mj := res.MeshJoin; mj == nil || mj.State != "bound" || mj.MeshID != cur || mj.MemberCount != 2 {
		t.Fatalf("meshJoin after the reset = %+v, want bound %s with 2 members", mj, cur)
	}
	ls := b.ls(t)
	if ls.MeshID != cur || !slices.Equal(sortedMemberIDs(ls), members) || ls.Account == nil || ls.Account.Sub != fleetResetAccount.Sub {
		t.Fatalf("after the reset: mesh %s (want %s), members %v (want %v), account %+v", ls.MeshID, cur, sortedMemberIDs(ls), members, ls.Account)
	}
	if got, nodes := f.Registry(key); got != cur || len(nodes) != 1 || nodes[0].NodeID != b.d.NodeID() {
		t.Fatalf("after the reset the account lists mesh %q with %v, want %s with mac-mini", got, nodes, cur)
	}
	// The binding reaches the other member, which keeps the same member list.
	waitUntil(t, 10*time.Second, "mac-studio sees the binding", func() bool {
		l := c.ls(t)
		return l.Account != nil && l.Account.Sub == fleetResetAccount.Sub && slices.Equal(sortedMemberIDs(l), members)
	})
}

// A mesh of several machines that is already bound to an account gets its own blocker, whose reason says to leave it:
// the reset advice would lead to replacing that binding, and unbinding changes the whole fleet without ending the
// conflict.
func TestDaemonSignInReportsABoundMultiMachineMeshAsBound(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, oldMesh, b, _ := fleetResetSetup(t, ctx, rs)
	bindTo(t, b, f, f.Key())
	cur := b.ls(t).MeshID
	members := sortedMemberIDs(b.ls(t))
	res, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("sign-in on the bound multi-machine mesh: %v", err)
	}
	mj := res.MeshJoin
	if mj == nil || mj.State != "conflict_non_solo" || mj.Blocker != "multi_member_mesh_bound" || mj.TargetMeshID != oldMesh {
		t.Fatalf("meshJoin = %+v, want conflict_non_solo/multi_member_mesh_bound", mj)
	}
	if strings.Contains(mj.Reason, login.FleetResetHelpURL) || strings.Contains(strings.ToLower(mj.Reason), "unbind") || !strings.Contains(mj.Reason, "leave this fleet") {
		t.Fatalf("a bound multi-machine mesh got reset or unbind advice, or no leave advice: %s", mj.Reason)
	}
	ls := b.ls(t)
	if ls.MeshID != cur || !slices.Equal(sortedMemberIDs(ls), members) || ls.Account == nil || ls.Account.Sub != testSub {
		t.Fatalf("the refused sign-in changed the bound mesh: mesh %s, members %v, account %+v", ls.MeshID, sortedMemberIDs(ls), ls.Account)
	}
}

// An account whose registered fleet lists no machines (every one forgotten) leaves a lone machine waiting for nobody:
// the reason names the registered fleet and the reset, and points at no page the login service does not have.
func TestDaemonSignInToAnAccountWithAnEmptyFleetNamesTheReset(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	f.Interval = 1
	acct := fleetResetAccount
	f.AutoApprove = &acct
	old := founder(t, ctx, rs, "old-macbook", nil)
	if _, err := old.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("old machine sign-in: %v", err)
	}
	oldMesh, _ := f.Registry(acct.CanonicalAccountID())
	if err := login.New(f.URL).Forget(ctx, old.id, old.id.NodeID(), time.Now()); err != nil {
		t.Fatalf("forget the old machine: %v", err)
	}
	if _, nodes := f.Registry(acct.CanonicalAccountID()); len(nodes) != 0 {
		t.Fatalf("the account still lists %v", nodes)
	}
	lone := founder(t, ctx, rs, "lone", nil)
	res, err := lone.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("sign-in: %v", err)
	}
	mj := res.MeshJoin
	if mj == nil || mj.State != "waiting_for_online_member" || mj.TargetMeshID != oldMesh {
		t.Fatalf("meshJoin = %+v, want waiting_for_online_member for %s", mj, oldMesh)
	}
	if !strings.Contains(mj.Reason, oldMesh) || !strings.Contains(mj.Reason, login.FleetResetHelpURL) || utf8.RuneCountInString(mj.Reason) > 240 {
		t.Fatalf("the waiting reason does not name the fleet and the reset in 240 characters: %s", mj.Reason)
	}
}
