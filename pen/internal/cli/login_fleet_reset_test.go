package cli

import (
	"context"
	"slices"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// memberIDs is the sorted node ids of ls's members.
func memberIDs(ls daemon.LsReply) []string {
	var ids []string
	for _, m := range ls.Members {
		ids = append(ids, m.NodeID)
	}
	slices.Sort(ids)
	return ids
}

// Issue #6233: the account still holds an older one-machine mesh, and this machine is in a mesh of several machines.
// goat2-pen login refuses to touch the mesh and names both ways on: leave it to join the account's mesh, or keep it
// and have the account's fleet registration reset. Once the registration is reset, the same goat2-pen login binds
// the multi-machine mesh as it is (foundAndBind).
func TestLoginKeepsAMultiMachineMeshAndBindsItOnceTheAccountsFleetIsReset(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := logintest.New()
	f.MinPoll = 0
	f.AutoApprove = &login.Account{Sub: "1001", Email: "me@example.com"}
	f.Start()
	defer f.Close()
	loginSeams(t, ctx, rs)
	flags := func(name string) []string {
		return []string{"--login-url", f.URL, "--relay", rs.URL, "--name", name, "--yes", "--no-service"}
	}

	old := tmpStore(t)
	t.Setenv("GOAT2_PEN_HOME", old.Dir)
	var out, errOut strings.Builder
	if code := RunLogin(flags("old"), &out, &errOut); code != 0 {
		t.Fatalf("login on the old machine: exit %d: %s", code, errOut.String())
	}
	oldMesh, _ := f.Registry("1001")

	a, b := meshOfTwo(t, ctx, rs)
	cur := lsOf(t, a).MeshID
	members := memberIDs(lsOf(t, a))
	t.Setenv("GOAT2_PEN_HOME", a.Dir)
	out.Reset()
	errOut.Reset()
	if code := RunLogin(flags("a"), &out, &errOut); code == 0 {
		t.Fatalf("login into a multi-machine mesh while the account holds %s succeeded:\n%s", oldMesh, out.String())
	}
	msg := errOut.String()
	for _, want := range []string{oldMesh, "goat2-pen leave", login.FleetResetHelpURL, "goat2-pen login again"} {
		if !strings.Contains(msg, want) {
			t.Fatalf("the refusal does not say %q:\n%s", want, msg)
		}
	}
	if strings.Contains(msg, "/reset") || strings.Contains(msg, "/device") {
		t.Fatalf("the refusal points at a sign-in page that has no reset:\n%s", msg)
	}
	if ls := lsOf(t, a); ls.MeshID != cur || !slices.Equal(memberIDs(ls), members) || ls.Account != nil {
		t.Fatalf("the refused login changed the mesh: mesh %s (want %s), members %v (want %v), account %+v", ls.MeshID, cur, memberIDs(ls), members, ls.Account)
	}
	if got, nodes := f.Registry("1001"); got != oldMesh || len(nodes) != 1 {
		t.Fatalf("the refused login changed the account's registration: mesh %q with %d machines, want %s with 1", got, len(nodes), oldMesh)
	}

	// The operator reset of the account's fleet registration (the login service has no self-service one yet).
	f.Reset("1001")
	out.Reset()
	errOut.Reset()
	if code := RunLogin(flags("a"), &out, &errOut); code != 0 {
		t.Fatalf("login after the reset: exit %d: %s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "Bind this machine's mesh "+cur+" (2 members)") {
		t.Fatalf("login after the reset did not offer to bind the 2-member mesh:\n%s", out.String())
	}
	if got, nodes := f.Registry("1001"); got != cur || len(nodes) != 1 {
		t.Fatalf("after the reset the account lists mesh %q with %d machines, want %s with this one", got, len(nodes), cur)
	}
	ls := lsOf(t, a)
	if ls.MeshID != cur || !slices.Equal(memberIDs(ls), members) || ls.Account == nil || ls.Account.Sub != "1001" {
		t.Fatalf("after the reset: mesh %s (want %s), members %v (want %v), account %+v", ls.MeshID, cur, memberIDs(ls), members, ls.Account)
	}
	if got := memberIDs(lsOf(t, b)); !slices.Equal(got, members) {
		t.Fatalf("the other member lists %v, want %v", got, members)
	}
}

// A mesh of several machines bound to another Google account gets no reset advice: binding it to this account after a
// reset would replace that binding.
func TestMultiMemberRefusalOfferingNoResetForAMeshBoundToAnotherAccount(t *testing.T) {
	tok := &login.Token{Account: login.Account{Sub: "1001", Email: "me@example.com"}, Mesh: &login.OfferedMesh{MeshID: "oldmesh"}}
	other := twoMemberView(t, &mesh.Account{Sub: "2002"})
	err := multiMemberRefusal("curmesh", other, tok)
	if err == nil || !strings.Contains(err.Error(), "goat2-pen leave") || !strings.Contains(err.Error(), "bound to another account") || strings.Contains(err.Error(), "2002") ||
		strings.Contains(err.Error(), login.FleetResetHelpURL) {
		t.Fatalf("refusal for a mesh bound to another account: %v", err)
	}
	for _, acct := range []*mesh.Account{nil, {Sub: "1001"}} {
		err := multiMemberRefusal("curmesh", twoMemberView(t, acct), tok)
		if err == nil || !strings.Contains(err.Error(), login.FleetResetHelpURL) || !strings.Contains(err.Error(), "mesh oldmesh") {
			t.Fatalf("refusal for a mesh bound to %+v: %v", acct, err)
		}
	}
}

// twoMemberView is a view of two members bound to acct (nil: unbound).
func twoMemberView(t *testing.T, acct *mesh.Account) *mesh.View {
	t.Helper()
	return &mesh.View{Members: map[string]mesh.Member{"a": {Name: "a"}, "b": {Name: "b"}}, Account: acct}
}
