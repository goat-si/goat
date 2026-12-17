package host

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// stateFixtures is where Go writes the data homes lane P1-B's crates/goat2-pen-store/tests/state_*.rs round-trip:
// one folder per home, every file as Go wrote it (state.lock left out).
const stateFixtures = "testdata/state"

// stateHelperEnv turns TestStateHelper into the Go side of the Rust tests: lock holder, lock prober and Go
// load-and-save of a home. Unset, the test does nothing.
const stateHelperEnv = "P1B_STATE_HELPER"

// stateIdentityFile mirrors state.identityFile (unexported): the same members, so WriteJSON writes the same bytes.
type stateIdentityFile struct {
	SignSeed  string `json:"signSeed"`
	NoisePriv string `json:"noisePriv"`
}

// statePendingFile mirrors daemon.pendingFile, and stateSavedForget daemon.savedForget (both unexported).
type statePendingFile struct {
	Pending []daemon.Pending `json:"pending"`
	Denied  map[string]int64 `json:"denied"`
}

type stateSavedForget struct {
	daemon.PendingForget
	Refused bool `json:"refused,omitempty"`
}

func stateID(seed byte) *ident.Identity {
	s, n := bytes.Repeat([]byte{seed}, 32), bytes.Repeat([]byte{seed + 1}, 32)
	id, err := ident.FromSeeds(s, n)
	if err != nil {
		panic(err)
	}
	return id
}

func stateNonce(b byte) string { return ident.B64.EncodeToString(bytes.Repeat([]byte{b}, 16)) }

func stateCheck(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

// stateMesh founds a mesh of version v for founder and grows it with members and records, all deterministic, and
// saves it to st's mesh.json.
func stateMesh(t *testing.T, st *state.Store, v int, founder *ident.Identity, extra func(s *mesh.Store, at int64)) *mesh.Store {
	t.Helper()
	card, err := mesh.MakeCard(founder, "-", "-", stateNonce(1), "founder")
	stateCheck(t, err)
	found, err := mesh.SignV(v, founder, "-", mesh.TypeFound, 1, nil, 1_700_000_000_000, mesh.Fields{Card: card})
	stateCheck(t, err)
	s, err := mesh.FromJoin(st, mesh.MeshIDOf(found), []*mesh.Record{found})
	stateCheck(t, err)
	s.SetSelf(ident.B64.EncodeToString(founder.SignPub))
	if v == mesh.EpochShared {
		s.SetLineageShares()
	}
	at := int64(1_700_000_000_100)
	for i, peer := range []*ident.Identity{stateID(40), stateID(50)} {
		c, err := mesh.MakeCard(peer, s.MeshID, founder.NodeID(), stateNonce(byte(10+i)), fmt.Sprintf("peer-%d", i))
		stateCheck(t, err)
		_, err = s.Append(founder, mesh.TypeAdmit, at, mesh.Fields{Card: c})
		stateCheck(t, err)
		at += 100
	}
	_, err = s.Append(founder, mesh.TypeHostKeys, at, mesh.Fields{Keys: []string{"ssh-ed25519 AAAAC3Nz host<&>"}, User: "jun"})
	stateCheck(t, err)
	_, err = s.Append(founder, mesh.TypeAddrs, at+1, mesh.Fields{Addrs: []string{"100.64.1.2:47021"}})
	stateCheck(t, err)
	if extra != nil {
		extra(s, at+2)
	}
	stateCheck(t, s.Save())
	return s
}

func stateBind() *mesh.Account {
	pub := bytes.Repeat([]byte{7}, 32)
	return &mesh.Account{LoginURL: "https://login.example", LoginKey: mesh.LoginKey{Kid: login.Kid(pub), Pub: ident.B64.EncodeToString(pub)}, Sub: "sub-1"}
}

// stateBase writes the files every home has: channel (by OpenDir), identity.json and config.json.
func stateBase(t *testing.T, dir string, seed byte, cfg state.Config) (*state.Store, *ident.Identity) {
	t.Helper()
	st, err := state.OpenDir(dir)
	stateCheck(t, err)
	id := stateID(seed)
	stateCheck(t, st.WriteJSON("identity.json", stateIdentityFile{ident.B64.EncodeToString(id.SignPriv.Seed()), ident.B64.EncodeToString(id.NoisePriv)}, 0o600))
	stateCheck(t, st.SaveConfig(cfg))
	return st, id
}

// stateHomes builds every fixture home under root.
func stateHomes(t *testing.T, root string) {
	home := func(name string) string { return filepath.Join(root, name) }

	// A v1 mesh with every codec in a plain shape.
	st, id := stateBase(t, home("solo-v1"), 20, state.Config{Relays: []string{"https://a.example", "https://b.example"}, Name: "solo", DownloadRelay: "https://a.example"})
	stateMesh(t, st, 1, id, func(s *mesh.Store, at int64) {
		_, err := s.Append(id, mesh.TypeName, at, mesh.Fields{Subject: ident.B64.EncodeToString(stateID(40).SignPub), Name: "renamed"})
		stateCheck(t, err)
	})
	stateCheck(t, st.WriteJSON(daemon.VersionsFile, map[string]string{"zz": "1.1", "aa": "1.0", "<&>": "2.0"}, 0o600))
	stateCheck(t, st.WriteJSON(daemon.ForgetsFile, []stateSavedForget{
		{daemon.PendingForget{NodeID: "n1", LoginURL: "https://l.example"}, true},
		{daemon.PendingForget{NodeID: "n2", LoginURL: "https://l.example"}, false},
	}, 0o600))
	stateCheck(t, st.WriteJSON("offers.json", []mesh.Invite{{ID: "inv1", Secret: bytes.Repeat([]byte{3}, 32), ExpiresAt: 1_900_000_000_000}}, 0o600))
	stateCheck(t, st.WriteJSON("pending.json", statePendingFile{Denied: map[string]int64{}}, 0o600))

	// A shared-epoch mesh with an owner, a v1 config with one relay, relays switched off, bound offers and a fence.
	st, id = stateBase(t, home("shared-v2"), 30, state.Config{Name: "shared", RelaysOff: true})
	stateMesh(t, st, mesh.EpochShared, id, func(s *mesh.Store, at int64) {
		_, err := s.SetOwnerProfile(id, mesh.OwnerProfile{OwnerName: "Jun \u00e9 <owner>", AccountID: "acct-1", Avatar: "\U0001F410"}, at)
		stateCheck(t, err)
	})
	sub := &mesh.Subject{SignPub: ident.B64.EncodeToString(stateID(60).SignPub), NoisePub: ident.B64.EncodeToString(stateID(60).NoisePub), Name: "bound"}
	stateCheck(t, st.WriteJSON("offers.json", []mesh.Invite{
		{ID: "live", Secret: bytes.Repeat([]byte{4}, 32), ExpiresAt: 1_900_000_000_000},
		{ID: "bnd", Secret: bytes.Repeat([]byte{5}, 32), ExpiresAt: 1_900_000_000_000, Subject: sub, MintID: "mint-1"},
		{ID: "burned", Subject: sub, MintID: "mint-2", State: mesh.InviteBurned, Nonce: stateNonce(9), At: 1_800_000_000_000},
		{MintID: "fence", State: mesh.InviteCancelled, At: 1_800_000_000_001},
	}, 0o600))
	stateCheck(t, st.WriteJSON(daemon.ForgetsFile, []stateSavedForget{}, 0o600))

	// Single-relay v1 config and an offers book with a bound entry in the earlier form.
	st, _ = stateBase(t, home("legacy"), 70, state.Config{})
	stateCheck(t, st.WriteAtomic("config.json", []byte("{\"relay\":\"https://only.example\",\"name\":\"legacy\"}\n"), 0o600))
	legacy := fmt.Sprintf("[{\"id\":\"old\",\"secret\":\"%s\",\"expiresAt\":1900000000000,\"subject\":{\"signPub\":\"%s\",\"noisePub\":\"%s\",\"name\":\"bound\"}},{\"id\":\"plain\",\"secret\":\"%s\",\"expiresAt\":1}]\n",
		"BgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgY=", sub.SignPub, sub.NoisePub, "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=")
	stateCheck(t, st.WriteAtomic("offers.json", []byte(legacy), 0o600))

	// D7a homes: a plain base plus one held state each, and negative controls that must start.
	d7a := func(name string, f func(st *state.Store, id *ident.Identity)) {
		st, id := stateBase(t, home("d7a-"+name), 80, state.Config{Name: "d7a"})
		f(st, id)
	}
	for _, f := range []string{"entitlement.token", "login.json", "account-signed-out", "signout.pending", "delete_intent.json",
		"account-deleted.hold", "account-room-state.json", "account-room-key.json", "temp-web-revocations.json"} {
		d7a(strings.ReplaceAll(f, ".", "-"), func(st *state.Store, _ *ident.Identity) {
			stateCheck(t, st.WriteAtomic(f, []byte{}, 0o600))
		})
	}
	d7a("account-state", func(st *state.Store, _ *ident.Identity) {
		stateCheck(t, st.WriteJSON("account_state.json", daemon.LocalAccountState{AccountID: "acct-1", LoginURL: "https://login.example"}, 0o600))
	})
	d7a("ok-account-state-empty", func(st *state.Store, _ *ident.Identity) {
		stateCheck(t, st.WriteJSON("account_state.json", daemon.LocalAccountState{AccountID: "  ", PushDeviceIDs: []string{"d"}}, 0o600))
	})
	d7a("pending", func(st *state.Store, id *ident.Identity) {
		// One request with a card that verifies, one whose card does not (Go's loadPending keeps only the first).
		joiner := stateID(95)
		good, err := mesh.MakeCard(joiner, "meshid", id.NodeID(), stateNonce(20), "joiner")
		stateCheck(t, err)
		bad, err := mesh.MakeCard(joiner, "meshid", id.NodeID(), stateNonce(21), "joiner")
		stateCheck(t, err)
		bad.Sig[0] ^= 1
		req := func(c *mesh.Card, at int64) daemon.Pending {
			return daemon.Pending{ID: "ABCD EFGH", Fingerprint: ident.Fingerprint(joiner.NoisePub), Name: "joiner", NodeID: joiner.NodeID(),
				SignPub: ident.B64.EncodeToString(joiner.SignPub), Email: "who@example.com", Sub: "sub-9", Assertion: "assertion-hash", At: at, Card: c,
				RequestID: "req", QRExpiresAt: 5, QRUsed: true, AcctGen: 3}
		}
		stateCheck(t, st.WriteJSON("pending.json", statePendingFile{
			Pending: []daemon.Pending{req(good, 1_700_000_000_000), req(bad, 1_700_000_000_001)},
			Denied:  map[string]int64{"key": 1, "<k>": 2},
		}, 0o600))
	})
	d7a("ok-pending-empty", func(st *state.Store, _ *ident.Identity) {
		stateCheck(t, st.WriteJSON("pending.json", statePendingFile{Pending: []daemon.Pending{}, Denied: map[string]int64{}}, 0o600))
	})
	d7a("mesh-bound", func(st *state.Store, id *ident.Identity) {
		stateMesh(t, st, 1, id, func(s *mesh.Store, at int64) {
			_, err := s.Append(id, mesh.TypeAccount, at, mesh.Fields{Bind: stateBind()})
			stateCheck(t, err)
		})
	})
	d7a("ok-mesh-unbound", func(st *state.Store, id *ident.Identity) {
		stateMesh(t, st, 1, id, func(s *mesh.Store, at int64) {
			_, err := s.Append(id, mesh.TypeAccount, at, mesh.Fields{Bind: stateBind()})
			stateCheck(t, err)
			_, err = s.Append(id, mesh.TypeAccount, at+1, mesh.Fields{})
			stateCheck(t, err)
		})
	})
	d7a("mesh-locked", func(st *state.Store, id *ident.Identity) {
		stateMesh(t, st, 1, id, func(s *mesh.Store, at int64) {
			_, err := s.Append(id, mesh.TypeLock, at, mesh.Fields{On: true})
			stateCheck(t, err)
		})
	})
	d7a("ok-mesh-unlocked", func(st *state.Store, id *ident.Identity) {
		stateMesh(t, st, 1, id, func(s *mesh.Store, at int64) {
			_, err := s.Append(id, mesh.TypeLock, at, mesh.Fields{On: true})
			stateCheck(t, err)
			_, err = s.Append(id, mesh.TypeLock, at+1, mesh.Fields{On: false})
			stateCheck(t, err)
		})
	})
	d7a("ok-owner-account-id", func(st *state.Store, id *ident.Identity) {
		stateMesh(t, st, mesh.EpochShared, id, func(s *mesh.Store, at int64) {
			_, err := s.SetOwnerProfile(id, mesh.OwnerProfile{OwnerName: "o", AccountID: "acct-1"}, at)
			stateCheck(t, err)
		})
	})
	d7a("joined-bound", func(st *state.Store, id *ident.Identity) {
		other, err := state.OpenDir(filepath.Join(root, ".joined-src"))
		stateCheck(t, err)
		stateMesh(t, other, 1, stateID(90), func(s *mesh.Store, at int64) {
			_, err := s.Append(stateID(90), mesh.TypeAccount, at, mesh.Fields{Bind: stateBind()})
			stateCheck(t, err)
		})
		b, err := os.ReadFile(other.Path("mesh.json"))
		stateCheck(t, err)
		stateCheck(t, st.WriteAtomic(daemon.JoinedFile, b, 0o600))
		stateCheck(t, os.RemoveAll(other.Dir))
	})
	// Lock files are not part of a home's state.
	stateCheck(t, filepath.WalkDir(root, func(p string, d os.DirEntry, err error) error {
		if err == nil && !d.IsDir() && d.Name() == "state.lock" {
			return os.Remove(p)
		}
		return err
	}))
}

// stateTree lists every file under root with its bytes.
func stateTree(t *testing.T, root string) map[string][]byte {
	t.Helper()
	out := map[string][]byte{}
	stateCheck(t, filepath.WalkDir(root, func(p string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		b, err := os.ReadFile(p)
		rel, _ := filepath.Rel(root, p)
		out[filepath.ToSlash(rel)] = b
		return err
	}))
	return out
}

// TestStateFixtures writes testdata/state with -update-host-vectors and otherwise checks that Go writes exactly the
// same homes now.
func TestStateFixtures(t *testing.T) {
	tmp := t.TempDir()
	stateHomes(t, tmp)
	got := stateTree(t, tmp)
	if *updateHostVectors {
		stateCheck(t, os.RemoveAll(stateFixtures))
		for rel, b := range got {
			p := filepath.Join(stateFixtures, filepath.FromSlash(rel))
			stateCheck(t, os.MkdirAll(filepath.Dir(p), 0o755))
			stateCheck(t, os.WriteFile(p, b, 0o644))
		}
	}
	want := stateTree(t, stateFixtures)
	var names []string
	for k := range got {
		names = append(names, k)
	}
	for k := range want {
		if _, ok := got[k]; !ok {
			names = append(names, k)
		}
	}
	slices.Sort(names)
	for _, k := range names {
		if !bytes.Equal(got[k], want[k]) {
			t.Errorf("%s/%s is not what Go writes now; run with -update-host-vectors", stateFixtures, k)
		}
	}
}

// TestStateHelper is the Go side of the Rust state tests (crates/goat2-pen-store/tests/state_go_interop.rs), run from
// the compiled test binary with P1B_STATE_HELPER set:
//
//	hold <path>      take the lock on path (WaitLock), print "locked", release at stdin EOF
//	try <path>       TryLock on path and print "got" or "busy"
//	rewrite <dir>    load every state file Go knows in the home and write it back as Go writes it, then print "done"
//	open <dir>       state.OpenDir and print "opened" or the error
//
// A "dev:" prefix on the argument runs it as the Dev channel.
func TestStateHelper(t *testing.T) {
	mode := os.Getenv(stateHelperEnv)
	if mode == "" {
		t.Skip("only the Go side of the Rust state tests (" + stateHelperEnv + " unset)")
	}
	verb, arg, _ := strings.Cut(mode, " ")
	if rest, ok := strings.CutPrefix(arg, "dev:"); ok {
		old := state.Channel
		state.Channel, arg = "dev", rest
		defer func() { state.Channel = old }()
	}
	out := os.Stdout
	switch verb {
	case "hold":
		release, err := state.WaitLock(arg)
		stateCheck(t, err)
		fmt.Fprintln(out, "locked")
		_, _ = io.Copy(io.Discard, bufio.NewReader(os.Stdin))
		release()
	case "try":
		release, err := state.TryLock(arg)
		switch {
		case err == nil:
			release()
			fmt.Fprintln(out, "got")
		case err == state.ErrLocked:
			fmt.Fprintln(out, "busy")
		default:
			t.Fatal(err)
		}
	case "open":
		if _, err := state.OpenDir(arg); err != nil {
			fmt.Fprintln(out, "error:", err)
		} else {
			fmt.Fprintln(out, "opened")
		}
	case "rewrite":
		st, err := state.OpenDir(arg)
		stateCheck(t, err)
		stateRewrite(t, st)
		fmt.Fprintln(out, "done")
	default:
		t.Fatalf("unknown helper verb %q", verb)
	}
}

// stateRewrite loads every file the way its Go owner loads it and saves it the way its owner saves it.
func stateRewrite(t *testing.T, st *state.Store) {
	t.Helper()
	exists := func(name string) bool { _, err := os.Stat(st.Path(name)); return err == nil }
	if _, err := st.LoadIdentity(); err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}
	if c, found, err := st.LoadConfigFound(); err != nil {
		t.Fatal(err)
	} else if found {
		stateCheck(t, st.SaveConfig(c))
	}
	if exists("mesh.json") {
		s, err := mesh.Load(st)
		stateCheck(t, err)
		stateCheck(t, s.Save())
	}
	if exists("offers.json") {
		// LoadInvites rewrites an earlier-form book itself; then the book is written as commitLocked writes it.
		_, err := mesh.LoadInvites(st)
		stateCheck(t, err)
		var list []mesh.Invite
		_, err = st.ReadJSON("offers.json", &list)
		stateCheck(t, err)
		if list == nil {
			list = []mesh.Invite{}
		}
		stateCheck(t, st.WriteJSON("offers.json", list, 0o600))
	}
	if exists("pending.json") {
		var f statePendingFile
		_, err := st.ReadJSON("pending.json", &f)
		stateCheck(t, err)
		var keep []daemon.Pending
		for _, p := range f.Pending {
			if p.Card != nil && p.Card.Verify() == nil {
				keep = append(keep, p)
			}
		}
		denied := map[string]int64{}
		for k, v := range f.Denied {
			denied[k] = v
		}
		stateCheck(t, st.WriteJSON("pending.json", statePendingFile{Pending: keep, Denied: denied}, 0o600))
	}
	if exists(daemon.ForgetsFile) {
		var saved []stateSavedForget
		_, err := st.ReadJSON(daemon.ForgetsFile, &saved)
		stateCheck(t, err)
		refused := map[daemon.PendingForget]bool{}
		var list []daemon.PendingForget
		for _, s := range saved {
			list = append(list, s.PendingForget)
			if s.Refused {
				refused[s.PendingForget] = true
			}
		}
		out := []stateSavedForget{}
		for _, f := range list {
			out = append(out, stateSavedForget{f, refused[f]})
		}
		stateCheck(t, st.WriteJSON(daemon.ForgetsFile, out, 0o600))
	}
	if exists(daemon.VersionsFile) {
		v := map[string]string{}
		if _, err := st.ReadJSON(daemon.VersionsFile, &v); err != nil || v == nil {
			v = map[string]string{}
		}
		stateCheck(t, st.WriteJSON(daemon.VersionsFile, v, 0o600))
	}
}

// TestStateMirrors keeps the mirrored file shapes equal to their unexported Go originals.
func TestStateMirrors(t *testing.T) {
	st, err := state.OpenDir(t.TempDir())
	stateCheck(t, err)
	id, _, err := st.EnsureIdentity()
	stateCheck(t, err)
	b, err := os.ReadFile(st.Path("identity.json"))
	stateCheck(t, err)
	var f stateIdentityFile
	stateCheck(t, json.Unmarshal(b, &f))
	stateCheck(t, st.WriteJSON("mirror.json", f, 0o600))
	m, err := os.ReadFile(st.Path("mirror.json"))
	stateCheck(t, err)
	if !bytes.Equal(b, m) || f.SignSeed != ident.B64.EncodeToString(id.SignPriv.Seed()) {
		t.Fatalf("identity mirror differs: %s vs %s", b, m)
	}
}
