package cli

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func assertSignedOwnerRecord(t *testing.T, s *mesh.Store, id *ident.Identity, wantOwner string) {
	t.Helper()
	if !s.Shared() {
		t.Fatal("expected a v2 (Shared) mesh")
	}
	v := s.View()
	if v.Owner == nil {
		t.Fatal("mesh View().Owner is nil; want signed owner metadata")
	}
	if v.Owner.OwnerName != wantOwner {
		t.Fatalf("View().Owner.OwnerName = %q, want %q", v.Owner.OwnerName, wantOwner)
	}
	if v.Owner.Lamport != 1 {
		t.Fatalf("View().Owner.Lamport = %d, want 1", v.Owner.Lamport)
	}
	if v.Owner.SignerNodeID != id.NodeID() {
		t.Fatalf("View().Owner.SignerNodeID = %q, want %q", v.Owner.SignerNodeID, id.NodeID())
	}
	if v.Owner.UpdatedAt <= 0 {
		t.Fatalf("View().Owner.UpdatedAt = %d, want > 0", v.Owner.UpdatedAt)
	}
	var ownerRec *mesh.Record
	for _, r := range s.Records() {
		if r.B.Type == mesh.TypeOwner {
			ownerRec = r
			break
		}
	}
	if ownerRec == nil {
		t.Fatal("no signed owner record found in mesh store")
	}
	if err := ownerRec.Verify(); err != nil {
		t.Fatalf("owner record Verify() failed: %v", err)
	}
	if ownerRec.B.V != mesh.EpochShared {
		t.Fatalf("owner record version = %d, want %d", ownerRec.B.V, mesh.EpochShared)
	}
	if ownerRec.B.OwnerName == nil || *ownerRec.B.OwnerName != wantOwner {
		t.Fatalf("owner record OwnerName = %v, want %q", ownerRec.B.OwnerName, wantOwner)
	}
	if ownerRec.B.Lamport == nil || *ownerRec.B.Lamport != 1 {
		t.Fatalf("owner record Lamport = %v, want 1", ownerRec.B.Lamport)
	}
	if wantBy := ident.B64.EncodeToString(id.SignPub); ownerRec.B.By != wantBy {
		t.Fatalf("owner record signer = %q, want %q", ownerRec.B.By, wantBy)
	}
	if v.Owner.RecordHash != ownerRec.Hash {
		t.Fatalf("View().Owner.RecordHash = %q, want %q", v.Owner.RecordHash, ownerRec.Hash)
	}
	if !v.Locked {
		t.Fatal("View().Locked = false on newly founded owner mesh, want fail-closed true")
	}
}

func assertNoStateCreated(t *testing.T, dir string) {
	t.Helper()
	for _, name := range []string{"mesh.json", "identity.json"} {
		if _, err := os.Stat(filepath.Join(dir, name)); !errors.Is(err, os.ErrNotExist) {
			t.Fatalf("%s should not exist after rejected command (err=%v)", name, err)
		}
	}
}

func TestUpWithOwnerInitializesSignedV2Mesh(t *testing.T) {
	cases := []struct {
		label string
		owner string
	}{
		{"ascii", "Alice Kim"},
		{"unicode", "준"},
		{"max_64_runes", strings.Repeat("한", 64)},
	}
	for _, tc := range cases {
		t.Run(tc.label, func(t *testing.T) {
			rs := relaytest.New()
			defer rs.Close()
			st := tmpStore(t)
			t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
			t.Setenv("GOAT2_PEN_HOME", st.Dir)
			t.Setenv("GOAT2_PEN_SERVICE", "none")
			t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
			t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
			t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })

			var out, errOut bytes.Buffer
			if code := RunUp([]string{"--no-service", "--relay", rs.URL, "--name", "founder", "--owner", tc.owner}, &out, &errOut); code != 0 {
				t.Fatalf("goat2-pen up --owner %q exit %d: %s", tc.owner, code, errOut.String())
			}
			id, err := st.LoadIdentity()
			if err != nil {
				t.Fatalf("LoadIdentity: %v", err)
			}
			s, err := mesh.Load(st)
			if err != nil {
				t.Fatalf("mesh.Load: %v", err)
			}
			assertSignedOwnerRecord(t, s, id, tc.owner)
		})
	}
}

func TestUpWithInvalidOwnerFailsCleanlyWithoutCreatingState(t *testing.T) {
	invalid := []struct {
		label string
		owner string
	}{
		{"empty", ""},
		{"spaces_only", "   "},
		{"nbsp_and_tab", "\u00a0\t"},
		{"65_ascii_runes", strings.Repeat("a", 65)},
		{"65_unicode_runes", strings.Repeat("준", 65)},
		{"newline", "Alice\nBob"},
		{"nul", "Alice\x00"},
		{"bidi_override", "Alice\u202eBob"},
	}
	for _, tc := range invalid {
		t.Run(tc.label, func(t *testing.T) {
			dir := filepath.Join(t.TempDir(), "state")
			t.Setenv("GOAT2_PEN_HOME", dir)
			t.Setenv("GOAT2_PEN_SERVICE", "none")

			var out, errOut bytes.Buffer
			code := RunUp([]string{"--no-service", "--relay", "https://relay.example.com", "--owner", tc.owner}, &out, &errOut)
			if code == 0 {
				t.Fatalf("goat2-pen up --owner %q exited 0; want failure", tc.owner)
			}
			if !strings.Contains(errOut.String(), "invalid --owner") {
				t.Fatalf("stderr = %q; want message mentioning invalid --owner", errOut.String())
			}
			assertNoStateCreated(t, dir)
		})
	}
}

func TestUpWithOwnerRejectsExistingMeshWithoutModifyingIt(t *testing.T) {
	st := tmpStore(t)
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.FoundWithOwner(st, id, "founder", "Alice Kim", 1000); err != nil {
		t.Fatal(err)
	}
	// Put a down marker on disk too to confirm we fail before touching state.
	if err := st.WriteAtomic(downMarker, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	beforeMesh, err := os.ReadFile(st.Path("mesh.json"))
	if err != nil {
		t.Fatal(err)
	}

	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")

	var out, errOut bytes.Buffer
	code := RunUp([]string{"--no-service", "--relay", "https://relay.example.com", "--owner", "Bob"}, &out, &errOut)
	if code == 0 {
		t.Fatal("goat2-pen up --owner Bob on existing mesh exited 0; want failure")
	}
	if !strings.Contains(errOut.String(), "--owner can only be used when initializing a new mesh") {
		t.Fatalf("stderr = %q; want existing-mesh refusal", errOut.String())
	}
	afterMesh, err := os.ReadFile(st.Path("mesh.json"))
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(beforeMesh, afterMesh) {
		t.Fatal("mesh.json was modified after rejected goat2-pen up --owner")
	}
	s, err := mesh.Load(st)
	if err != nil {
		t.Fatal(err)
	}
	if s.View().Owner == nil || s.View().Owner.OwnerName != "Alice Kim" || s.View().Owner.Lamport != 1 {
		t.Fatalf("existing owner metadata changed: %+v", s.View().Owner)
	}
	if _, err := os.Stat(st.Path(downMarker)); err != nil {
		t.Fatalf("downMarker should not be removed when --owner is rejected: %v", err)
	}
}

func TestJoinRejectsOwnerFlag(t *testing.T) {
	cases := []struct {
		label string
		args  []string
	}{
		{"after_token", []string{"not-even-a-valid-token", "--owner", "Alice"}},
		{"before_token", []string{"--owner", "Alice", "not-even-a-valid-token"}},
		{"empty_after_token", []string{"not-even-a-valid-token", "--owner", ""}},
		{"empty_no_token", []string{"--owner", ""}},
		{"equals_syntax", []string{"--owner=Alice", "not-even-a-valid-token"}},
	}
	for _, tc := range cases {
		t.Run(tc.label, func(t *testing.T) {
			dir := filepath.Join(t.TempDir(), "state")
			t.Setenv("GOAT2_PEN_HOME", dir)

			var out, errOut bytes.Buffer
			code := RunJoin(tc.args, &out, &errOut)
			if code == 0 {
				t.Fatalf("goat2-pen join %v exited 0; want failure", tc.args)
			}
			if !strings.Contains(errOut.String(), "--owner cannot be used when joining an existing mesh") {
				t.Fatalf("stderr = %q; want join --owner refusal", errOut.String())
			}
			assertNoStateCreated(t, dir)
		})
	}
}

func TestLoginWithOwnerFoundsAndRejectsExistingMesh(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := logintest.New()
	f.MinPoll = 0
	f.AutoApprove = &login.Account{Sub: "2001", Email: "alice@example.com"}
	f.Start()
	defer f.Close()
	loginSeams(t, ctx, rs)

	// 1. Invalid --owner fails before opening state or contacting the login service.
	t.Run("invalid_owner", func(t *testing.T) {
		dir := filepath.Join(t.TempDir(), "state")
		t.Setenv("GOAT2_PEN_HOME", dir)
		var out, errOut strings.Builder
		code := RunLogin([]string{"--login-url", f.URL, "--relay", rs.URL, "--name", "bad", "--owner", "", "--yes", "--no-service"}, &out, &errOut)
		if code == 0 {
			t.Fatal("RunLogin with empty --owner exited 0; want failure")
		}
		if !strings.Contains(errOut.String(), "invalid --owner") {
			t.Fatalf("stderr = %q; want invalid --owner error", errOut.String())
		}
		assertNoStateCreated(t, dir)
	})

	// 2. First login with --owner "Alice Kim" founds a new v2 mesh with signed owner metadata.
	a := tmpStore(t)
	t.Setenv("GOAT2_PEN_HOME", a.Dir)
	var out, errOut strings.Builder
	if code := RunLogin([]string{"--login-url", f.URL, "--relay", rs.URL, "--name", "a", "--owner", "Alice Kim", "--yes", "--no-service"}, &out, &errOut); code != 0 {
		t.Fatalf("first login with --owner: exit %d: %s", code, errOut.String())
	}
	aid, err := a.LoadIdentity()
	if err != nil {
		t.Fatal(err)
	}
	sa, err := mesh.Load(a)
	if err != nil {
		t.Fatal(err)
	}
	assertSignedOwnerRecord(t, sa, aid, "Alice Kim")
	aBeforeMesh, err := os.ReadFile(a.Path("mesh.json"))
	if err != nil {
		t.Fatal(err)
	}

	// 3. Re-running login with --owner on a machine that already has a local mesh fails cleanly without modifying it.
	out.Reset()
	errOut.Reset()
	if code := RunLogin([]string{"--login-url", f.URL, "--relay", rs.URL, "--name", "a", "--owner", "Bob", "--yes", "--no-service"}, &out, &errOut); code == 0 {
		t.Fatal("RunLogin with --owner on existing local mesh exited 0; want failure")
	}
	if !strings.Contains(errOut.String(), "--owner can only be used when initializing a new mesh") {
		t.Fatalf("stderr = %q; want local existing-mesh refusal", errOut.String())
	}
	aAfterMesh, err := os.ReadFile(a.Path("mesh.json"))
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(aBeforeMesh, aAfterMesh) {
		t.Fatal("local mesh.json was modified after rejected RunLogin --owner")
	}

	// 4. Second machine with no local mesh joining the existing account mesh with --owner "Bob" fails cleanly.
	b := tmpStore(t)
	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	out.Reset()
	errOut.Reset()
	if code := RunLogin([]string{"--login-url", f.URL, "--relay", rs.URL, "--name", "b", "--owner", "Bob", "--yes", "--no-service"}, &out, &errOut); code == 0 {
		t.Fatal("RunLogin with --owner joining existing account mesh exited 0; want failure")
	}
	if !strings.Contains(errOut.String(), "--owner cannot be used when joining an existing mesh") {
		t.Fatalf("stderr = %q; want account-join --owner refusal", errOut.String())
	}
	if _, err := os.Stat(b.Path("mesh.json")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("b should not have a mesh.json after rejected login --owner (err=%v)", err)
	}
	if memberCount(t, a) != 1 {
		t.Fatalf("mesh member count = %d, want 1", memberCount(t, a))
	}
	sa2, err := mesh.Load(a)
	if err != nil {
		t.Fatal(err)
	}
	if sa2.View().Owner == nil || sa2.View().Owner.OwnerName != "Alice Kim" {
		t.Fatalf("existing mesh owner changed after rejected join: %+v", sa2.View().Owner)
	}
}
