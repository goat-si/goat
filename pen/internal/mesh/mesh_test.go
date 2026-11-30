package mesh

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"fmt"
	"math/rand/v2"
	"reflect"
	"sort"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func detID(seed byte) *ident.Identity {
	id, err := ident.FromSeeds(bytes.Repeat([]byte{seed}, 32), bytes.Repeat([]byte{seed ^ 0x5a}, 32))
	if err != nil {
		panic(err)
	}
	return id
}

func pub(id *ident.Identity) string { return ident.B64.EncodeToString(id.SignPub) }

// builder signs records with explicit prev so tests can shape the DAG.
type builder struct {
	t      *testing.T
	meshID string
	recs   []*Record
	n      map[string]uint64
	nonce  int
}

func newMesh(t *testing.T, founder *ident.Identity) (*builder, *Record) {
	b := &builder{t: t, n: map[string]uint64{}}
	card, err := MakeCard(founder, "-", "-", b.nextNonce(), "founder")
	if err != nil {
		t.Fatal(err)
	}
	r, err := Sign(founder, "-", TypeFound, 1, nil, 1, Fields{Card: card})
	if err != nil {
		t.Fatal(err)
	}
	b.meshID = MeshIDOf(r)
	b.n[pub(founder)] = 1
	b.recs = append(b.recs, r)
	return b, r
}

func (b *builder) nextNonce() string {
	b.nonce++
	nb := make([]byte, 16)
	nb[0], nb[1] = byte(b.nonce), byte(b.nonce>>8)
	return ident.B64.EncodeToString(nb)
}

func (b *builder) card(subject, inviter *ident.Identity, name string) *Card {
	c, err := MakeCard(subject, b.meshID, inviter.NodeID(), b.nextNonce(), name)
	if err != nil {
		b.t.Fatal(err)
	}
	return c
}

func (b *builder) sign(by *ident.Identity, typ string, prev []*Record, f Fields) *Record {
	b.n[pub(by)]++
	return b.signN(by, b.n[pub(by)], typ, prev, f)
}

func (b *builder) signN(by *ident.Identity, n uint64, typ string, prev []*Record, f Fields) *Record {
	hs := make([]string, len(prev))
	for i, p := range prev {
		hs[i] = p.Hash
	}
	r, err := Sign(by, b.meshID, typ, n, hs, int64(len(b.recs)+1), f)
	if err != nil {
		b.t.Fatal(err)
	}
	b.recs = append(b.recs, r)
	return r
}

func (b *builder) admit(by, subject *ident.Identity, prev ...*Record) *Record {
	return b.sign(by, TypeAdmit, prev, Fields{Card: b.card(subject, by, fmt.Sprintf("n%d", b.nonce))})
}

func (b *builder) view() *View { return Compute(b.meshID, b.recs) }

func isMember(v *View, id *ident.Identity) bool { _, ok := v.Members[pub(id)]; return ok }

type viewSummary struct {
	Members, Revoked []Member
	Order            []string
	Effective        []string
	Account          *Account
	Locked           bool
}

func summarize(v *View) viewSummary {
	var eff []string
	for h := range v.Effective {
		eff = append(eff, h)
	}
	sort.Strings(eff)
	return viewSummary{v.SortedMembers(), v.SortedRevoked(), v.Order, eff, v.Account, v.Locked}
}

// randomDAG generates a 30-record mesh history with concurrent branches and every record type.
func randomDAG(t *testing.T, rng *rand.Rand) *builder {
	ids := []*ident.Identity{}
	for i := range 8 {
		ids = append(ids, detID(byte(i+1)))
	}
	b, found := newMesh(t, ids[0])
	last := map[string]*Record{pub(ids[0]): found}
	joined := []*ident.Identity{ids[0]}
	waiting := ids[1:]
	signed := map[*ident.Identity]int{}
	admitOf := map[string]*Record{}
	for len(b.recs) < 30 {
		signer := joined[rng.IntN(len(joined))]
		if signed[signer] >= 12 {
			continue
		}
		signed[signer]++
		prev := map[*Record]bool{}
		if r := last[pub(signer)]; r != nil {
			prev[r] = true
		}
		for range rng.IntN(3) {
			prev[b.recs[rng.IntN(len(b.recs))]] = true
		}
		if len(prev) == 0 {
			prev[found] = true
		}
		ps := make([]*Record, 0, len(prev))
		for p := range prev {
			ps = append(ps, p)
		}
		sort.Slice(ps, func(i, j int) bool { return ps[i].Hash < ps[j].Hash })
		var r *Record
		switch k := rng.IntN(12); {
		case k < 3 && len(waiting) > 0:
			subject := waiting[0]
			waiting = waiting[1:]
			r = b.admit(signer, subject, ps...)
			admitOf[pub(subject)] = r
			joined = append(joined, subject)
			last[pub(subject)] = r // the new member's first record builds on its admit
		case k < 5:
			subject := joined[rng.IntN(len(joined))]
			r = b.sign(signer, TypeName, ps, Fields{Subject: pub(subject), Name: fmt.Sprintf("name-%d", len(b.recs))})
		case k < 7:
			r = b.sign(signer, TypeHostKeys, ps, Fields{Keys: []string{fmt.Sprintf("ssh-ed25519 AAAA%d", len(b.recs))}})
		case k < 8 && len(joined) > 2:
			// The founder is never revoked, so later records still have a live signer.
			subject := joined[1+rng.IntN(len(joined)-1)]
			// A revoke names only keys introduced in its past, so it builds on the subject's admit too.
			if a := admitOf[pub(subject)]; !prev[a] {
				ps = append(ps, a)
				sort.Slice(ps, func(i, j int) bool { return ps[i].Hash < ps[j].Hash })
			}
			r = b.sign(signer, TypeRevoke, ps, Fields{Subjects: []string{pub(subject)}, Compromised: rng.IntN(2) == 0})
		case k == 10:
			// Account records bind, rebind and unbind; lock records (k == 11) turn lock mode on and off.
			var acct *Account
			if s := rng.IntN(3); s > 0 {
				key := LoginKey{Kid: login.Kid(signer.NoisePub), Pub: ident.B64.EncodeToString(signer.NoisePub)}
				acct = &Account{LoginURL: "https://login.example", LoginKey: key, Sub: fmt.Sprintf("sub-%d", s)}
			}
			r = b.sign(signer, TypeAccount, ps, Fields{Bind: acct})
		case k == 11:
			r = b.sign(signer, TypeLock, ps, Fields{On: rng.IntN(2) == 0})
		default:
			r = b.sign(signer, TypeName, ps, Fields{Subject: pub(signer), Name: fmt.Sprintf("self-%d", len(b.recs))})
		}
		last[pub(signer)] = r
	}
	return b
}

func TestSameSetInAnyArrivalOrderGivesTheSameView(t *testing.T) {
	for seed := range uint64(5) {
		rng := rand.New(rand.NewPCG(seed, 7))
		b := randomDAG(t, rng)
		perSigner := map[string]int{}
		for _, r := range b.recs {
			if perSigner[r.B.By]++; perSigner[r.B.By] > MaxPoolPerSigner {
				t.Fatalf("seed %d: a signer has more records than the pool holds per signer", seed)
			}
		}
		// Baseline: the store fed in signing order (it drops records from keys not yet introduced).
		base := NewStore(nil, b.meshID)
		base.Merge(b.recs)
		want := summarize(base.View())
		t.Logf("seed %d: %d stored, %d effective", seed, len(want.Order), len(want.Effective))
		if len(want.Order) < 20 || len(want.Effective) < 10 {
			t.Fatalf("seed %d: %d records stored, %d effective", seed, len(want.Order), len(want.Effective))
		}
		for range 40 {
			perm := rng.Perm(len(b.recs))
			s := NewStore(nil, b.meshID)
			for _, i := range perm {
				var copyRec Record
				raw, _ := json.Marshal(b.recs[i])
				if err := json.Unmarshal(raw, &copyRec); err != nil {
					t.Fatal(err)
				}
				if _, err := s.Merge([]*Record{&copyRec}); err != nil {
					t.Fatal(err)
				}
			}
			if got := summarize(s.View()); !reflect.DeepEqual(got, want) {
				t.Fatalf("seed %d: view differs for arrival order %v", seed, perm)
			}
		}
	}
}

func TestCanonicalOrderComparesRawHashBytesNotBase64Text(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	// Find two siblings whose base64url text order disagrees with their raw byte order.
	var x, y *Record
	for i := 0; x == nil; i++ {
		r1 := b.signN(f, 2, TypeName, []*Record{found}, Fields{Subject: pub(f), Name: fmt.Sprintf("a%d", i)})
		r2 := b.signN(f, 2, TypeName, []*Record{found}, Fields{Subject: pub(f), Name: fmt.Sprintf("b%d", i)})
		b.recs = b.recs[:1]
		raw1, _ := ident.B64.DecodeString(r1.Hash)
		raw2, _ := ident.B64.DecodeString(r2.Hash)
		if (r1.Hash < r2.Hash) != (bytes.Compare(raw1, raw2) < 0) {
			x, y = r1, r2
		}
	}
	order := CanonicalOrder([]*Record{found, x, y})
	first, _ := ident.B64.DecodeString(order[1].Hash)
	second, _ := ident.B64.DecodeString(order[2].Hash)
	if bytes.Compare(first, second) > 0 {
		t.Fatalf("ready records ordered by text: %s before %s", order[1].Hash, order[2].Hash)
	}
}

func TestBodiesAndCardsWithKeysDifferingOnlyByCaseAreMalformed(t *testing.T) {
	f := detID(1)
	_, found := newMesh(t, f)
	resign := func(body []byte) *Record {
		return &Record{Body: body, Sig: ed25519.Sign(f.SignPriv, digest(recordPrefix(), body))}
	}
	by := []byte(`"by":"` + pub(f) + `"`)
	both := bytes.Replace(found.Body, by, append(append([]byte{}, by...), []byte(`,"By":"`+pub(f)+`"`)...), 1)
	onlyUpper := bytes.Replace(found.Body, []byte(`"by":`), []byte(`"By":`), 1)
	for name, body := range map[string][]byte{"by and By": both, "By only": onlyUpper} {
		if err := resign(body).Verify(); err == nil {
			t.Fatalf("%s: a body with a case-variant key verified", name)
		}
	}
	cb := found.B.Card.Body
	upper := bytes.Replace(cb, []byte(`"nodeId":`), []byte(`"NodeId":`), 1)
	c := &Card{Body: upper, Sig: ed25519.Sign(f.SignPriv, digest(cardPrefix(), upper))}
	if err := c.Verify(); err == nil {
		t.Fatal("a card with a case-variant key verified")
	}
}

func TestViewExposesTheLatestHostkeysUserAndRejectsABadOne(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	keys := []string{"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl"}
	h1 := b.sign(f, TypeHostKeys, []*Record{found}, Fields{Keys: keys, User: "alice"})
	b.sign(f, TypeHostKeys, []*Record{h1}, Fields{Keys: keys, User: "ubuntu"})
	if got := b.view().Members[pub(f)].User; got != "ubuntu" {
		t.Fatalf("view user %q, want the latest hostkeys user ubuntu", got)
	}
	if !bytes.Contains(h1.Body, []byte(`"user":"alice"`)) {
		t.Fatalf("user is not in the signed body: %s", h1.Body)
	}
	for _, bad := range []string{"Root", "9lives", "a b", "abcdefghijklmnopqrstuvwxyz0123456"} {
		if _, err := Sign(f, b.meshID, TypeHostKeys, 9, []string{h1.Hash}, 1, Fields{Keys: keys, User: bad}); err == nil {
			t.Fatalf("user %q was accepted", bad)
		}
	}
	named, err := Sign(f, b.meshID, TypeName, 9, []string{h1.Hash}, 1, Fields{Subject: pub(f), Name: "f"})
	if err != nil {
		t.Fatal(err)
	}
	body := append(bytes.TrimSuffix(named.Body, []byte("}")), []byte(`,"user":"alice"}`)...)
	forged := &Record{Body: body, Sig: ed25519.Sign(f.SignPriv, digest(recordPrefix(), body))}
	if err := forged.Verify(); err == nil {
		t.Fatal("user was accepted on a name record")
	}
}

func TestNonMembersAdmitHasNoEffect(t *testing.T) {
	f, x, y := detID(1), detID(2), detID(3)
	b, found := newMesh(t, f)
	b.admit(x, y, found)
	v := b.view()
	if isMember(v, y) || isMember(v, x) || len(v.Members) != 1 {
		t.Fatal("an outsider admitted someone")
	}
}

func TestCompromisedRevokeRemovesTheKeysTheSubjectAdmittedTransitively(t *testing.T) {
	f, a, bb, c, d := detID(1), detID(2), detID(3), detID(4), detID(5)
	b, found := newMesh(t, f)
	ra := b.admit(f, a, found)
	rd := b.admit(f, d, ra)
	rb := b.admit(a, bb, rd)
	rc := b.admit(bb, c, rb)
	b.sign(f, TypeRevoke, []*Record{rc}, Fields{Subjects: []string{pub(a)}, Compromised: true})
	v := b.view()
	for _, k := range []*ident.Identity{a, bb, c} {
		if isMember(v, k) {
			t.Fatalf("%s survived a compromised revoke of its admitter chain", k.NodeID())
		}
		if _, ok := v.Revoked[pub(k)]; !ok {
			t.Fatal("not marked revoked")
		}
	}
	if !isMember(v, f) || !isMember(v, d) {
		t.Fatal("unrelated members were removed")
	}
}

func TestPlainRevokeKeepsTheSubjectsAdmits(t *testing.T) {
	f, a, bb := detID(1), detID(2), detID(3)
	b, found := newMesh(t, f)
	ra := b.admit(f, a, found)
	rb := b.admit(a, bb, ra)
	b.sign(f, TypeRevoke, []*Record{rb}, Fields{Subjects: []string{pub(a)}})
	v := b.view()
	if isMember(v, a) || !isMember(v, bb) {
		t.Fatal("plain revoke must remove only its subject")
	}
}

func TestRevokedKeyCannotBeReadmitted(t *testing.T) {
	f, a := detID(1), detID(2)
	b, found := newMesh(t, f)
	ra := b.admit(f, a, found)
	rv := b.sign(f, TypeRevoke, []*Record{ra}, Fields{Subjects: []string{pub(a)}})
	b.admit(f, a, rv)
	if isMember(b.view(), a) {
		t.Fatal("revoked key came back")
	}
}

func TestUsedCardNonceDoesNotAdmitTwice(t *testing.T) {
	f, a, c := detID(1), detID(2), detID(3)
	b, found := newMesh(t, f)
	ca := b.card(a, f, "a")
	ra := b.sign(f, TypeAdmit, []*Record{found}, Fields{Card: ca})
	cc, err := MakeCard(c, b.meshID, f.NodeID(), ca.C.Nonce, "c")
	if err != nil {
		t.Fatal(err)
	}
	b.sign(f, TypeAdmit, []*Record{ra}, Fields{Card: cc})
	v := b.view()
	if !isMember(v, a) || isMember(v, c) {
		t.Fatal("a card nonce admitted twice")
	}
}

func TestForkSameSignerAndCounterHasNoEffect(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	r1 := b.signN(f, 2, TypeName, []*Record{found}, Fields{Subject: pub(f), Name: "left"})
	r2 := b.signN(f, 2, TypeName, []*Record{found}, Fields{Subject: pub(f), Name: "right"})
	first, second := r1, r2
	if bytes.Compare(r2.Sum[:], r1.Sum[:]) < 0 {
		first, second = r2, r1
	}
	v := b.view()
	if !v.Effective[first.Hash] || v.Effective[second.Hash] {
		t.Fatal("both forks took effect, or the wrong one")
	}
	if v.Members[pub(f)].Name != first.B.Name {
		t.Fatalf("name %q, want %q", v.Members[pub(f)].Name, first.B.Name)
	}
}

func TestRecordWhosePredecessorIsNotInItsPastHasNoEffect(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	b.signN(f, 2, TypeName, []*Record{found}, Fields{Subject: pub(f), Name: "two"})
	skip := b.signN(f, 3, TypeName, []*Record{found}, Fields{Subject: pub(f), Name: "three"})
	if b.view().Effective[skip.Hash] {
		t.Fatal("n=3 took effect without n=2 in its past")
	}
}

func TestDuplicateNoisePubAdmitHasNoEffect(t *testing.T) {
	f, a := detID(1), detID(2)
	clash, _ := ident.FromSeeds(bytes.Repeat([]byte{9}, 32), bytes.Repeat([]byte{2 ^ 0x5a}, 32))
	b, found := newMesh(t, f)
	ra := b.admit(f, a, found)
	b.admit(f, clash, ra)
	if isMember(b.view(), clash) {
		t.Fatal("a second member with the same noisePub was admitted")
	}
}

// orphan is a record from a throwaway key whose prev names a record nobody has.
func orphan(t *testing.T, meshID string, i int) *Record {
	k, _ := ident.Generate(nil)
	missing := HashOf([]byte(fmt.Sprintf("missing %d", i)))
	r, err := Sign(k, meshID, TypeName, 2, []string{missing}, 1, Fields{Subject: pub(k), Name: "x"})
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestFullPoolOfOrphansStillLetsTheNodeSignAndMergeARevokeAndIsNotSaved(t *testing.T) {
	f, a := detID(1), detID(2)
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s, err := Found(st, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	card, _ := MakeCard(a, s.MeshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{7}, 16)), "a")
	if _, err := s.Append(f, TypeAdmit, 2, Fields{Card: card}); err != nil {
		t.Fatal(err)
	}
	var orphans []*Record
	for i := range MaxPool {
		orphans = append(orphans, orphan(t, s.MeshID, i))
	}
	s.Merge(orphans)
	if _, err := s.Append(f, TypeRevoke, 3, Fields{Subjects: []string{pub(a)}}); err != nil {
		t.Fatalf("revoke with a full pool: %v", err)
	}
	if _, ok := s.View().Revoked[pub(a)]; !ok {
		t.Fatal("revoke did not take effect")
	}
	var saved storeFile
	if _, err := st.ReadJSON("mesh.json", &saved); err != nil || len(saved.Pool) != 0 {
		t.Fatalf("pool persisted: %d records, %v", len(saved.Pool), err)
	}
}

func TestReadyRecordFromAKeyNotIntroducedInItsPastIsDropped(t *testing.T) {
	f := detID(1)
	s, err := Found(nil, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	outsider := detID(9)
	r, _ := Sign(outsider, s.MeshID, TypeName, 1, []string{s.Records()[0].Hash}, 1, Fields{Subject: pub(outsider), Name: "o"})
	if added, _ := s.Merge([]*Record{r}); len(added) != 0 || s.Len() != 1 || len(s.pool) != 0 {
		t.Fatalf("stored %d, pooled %d records from a key never admitted", len(added), len(s.pool))
	}
}

func TestPoolHoldsAtMost16PerSignerAndDropsTheOldest(t *testing.T) {
	f, a := detID(1), detID(2)
	b, found := newMesh(t, f)
	admitA := b.admit(f, a, found)
	var waiting []*Record
	prev := admitA
	for i := range 17 {
		prev = b.sign(a, TypeName, []*Record{prev}, Fields{Subject: pub(a), Name: fmt.Sprintf("a%d", i)})
		waiting = append(waiting, prev)
	}
	s := NewStore(nil, b.meshID)
	s.Merge([]*Record{found})
	// Each of a's records names a missing parent, so each waits; one signer may hold 16.
	for _, r := range waiting {
		s.Merge([]*Record{r})
	}
	if len(s.pool) != 16 {
		t.Fatalf("pool holds %d of one signer's records, want 16", len(s.pool))
	}
	if _, ok := s.pool[waiting[0].Hash]; ok {
		t.Fatal("the oldest record was kept and a newer one dropped")
	}
}

func TestRevokeFitsTheRoomReservedUnderTheCapSyncsAndReloads(t *testing.T) {
	f, a := detID(1), detID(2)
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s, err := Found(nil, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	card, _ := MakeCard(a, s.MeshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{7}, 16)), "a")
	if _, err := s.Append(f, TypeAdmit, 2, Fields{Card: card}); err != nil {
		t.Fatal(err)
	}
	for {
		if _, err := s.Append(f, TypeName, 3, Fields{Subject: pub(f), Name: "f"}); err != nil {
			break
		}
	}
	if s.Len() != MaxOrdinary {
		t.Fatalf("ordinary records stopped at %d, want %d", s.Len(), MaxOrdinary)
	}
	if _, err := s.Append(f, TypeRevoke, 4, Fields{Subjects: []string{pub(a)}}); err != nil {
		t.Fatalf("revoke in the reserved room: %v", err)
	}
	recs := s.Records()
	peer := NewStore(nil, s.MeshID)
	peer.Merge(recs[:len(recs)-1])
	x, y := relay.Pipe()
	y.(relay.QueueLimiter).SetQueueLimit(relay.MaxQueued)
	x.(relay.QueueLimiter).SetQueueLimit(relay.MaxQueued)
	errc := make(chan error, 1)
	go func() { errc <- SyncRespond(context.Background(), y, peer, nil, nil) }()
	if err := SyncInitiate(context.Background(), x, s, nil, nil); err != nil {
		t.Fatalf("sync of a capped set: %v", err)
	}
	if err := <-errc; err != nil {
		t.Fatal(err)
	}
	if _, ok := peer.View().Revoked[pub(a)]; !ok || peer.Len() != len(recs) {
		t.Fatalf("peer holds %d of %d records, revoke taken: %v", peer.Len(), len(recs), ok)
	}
	s.st = st
	if err := s.Save(); err != nil {
		t.Fatal(err)
	}
	back, err := Load(st)
	if err != nil {
		t.Fatal(err)
	}
	if back.Len() != len(recs) {
		t.Fatalf("reload kept %d of %d records", back.Len(), len(recs))
	}
}

func TestReloadOfTheNodesOwnSetAppliesNoCap(t *testing.T) {
	f := detID(1)
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s, err := Found(nil, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	prev := s.Records()[0]
	all := []*Record{prev}
	for i := range MaxRecords + 10 {
		r, err := Sign(f, s.MeshID, TypeName, uint64(i+2), []string{prev.Hash}, 1, Fields{Subject: pub(f), Name: "f"})
		if err != nil {
			t.Fatal(err)
		}
		all, prev = append(all, r), r
	}
	if err := st.WriteJSON("mesh.json", storeFile{MeshID: s.MeshID, Records: all, Pool: []*Record{}}, 0o600); err != nil {
		t.Fatal(err)
	}
	back, err := Load(st)
	if err != nil {
		t.Fatal(err)
	}
	if back.Len() != len(all) {
		t.Fatalf("reload kept %d of %d saved records", back.Len(), len(all))
	}
}

func TestRevokesStopAt4096AndOthersAt3840(t *testing.T) {
	f, a := detID(1), detID(2)
	s, err := Found(nil, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	card, _ := MakeCard(a, s.MeshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{7}, 16)), "a")
	if _, err := s.Append(f, TypeAdmit, 2, Fields{Card: card}); err != nil {
		t.Fatal(err)
	}
	for s.Len() < MaxOrdinary {
		if _, err := s.Append(f, TypeName, 3, Fields{Subject: pub(f), Name: "f"}); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := s.Append(f, TypeName, 4, Fields{Subject: pub(f), Name: "g"}); err == nil {
		t.Fatal("a name record was stored past 3840")
	}
	for s.Len() < MaxRecords {
		if _, err := s.Append(f, TypeRevoke, 5, Fields{Subjects: []string{pub(a)}}); err != nil {
			t.Fatalf("revoke %d under 4096: %v", s.Len(), err)
		}
	}
	if _, err := s.Append(f, TypeRevoke, 6, Fields{Subjects: []string{pub(a)}}); err == nil {
		t.Fatal("a revoke was stored past 4096")
	}
}

func TestStoreDropsForeignAndForgedRecordsAndPoolsOrphans(t *testing.T) {
	f, a := detID(1), detID(2)
	b, found := newMesh(t, f)
	ra := b.admit(f, a, found)
	other, _ := newMesh(t, detID(7))
	forged := *ra
	forged.Sig = bytes.Repeat([]byte{1}, 64)
	s := NewStore(nil, b.meshID)
	added, err := s.Merge([]*Record{ra, other.recs[0], &forged})
	if err != nil || len(added) != 0 || s.Len() != 0 {
		t.Fatalf("stored %d before its prev arrived", len(added))
	}
	added, _ = s.Merge([]*Record{found})
	if len(added) != 2 || s.Len() != 2 {
		t.Fatalf("pooled record was not released: %d", len(added))
	}
}

// lineCounter counts records lines sent through a link.
type lineCounter struct {
	relay.Conn
	records int
}

func (l *lineCounter) Send(p []byte) error {
	l.records += bytes.Count(p, []byte(`{"t":"records"`))
	return l.Conn.Send(p)
}

func TestThreeHundredRecordsSyncAcrossSeveralLinesAndPushIsTakenOnDone(t *testing.T) {
	f := detID(1)
	full, err := Found(nil, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	for i := range 299 {
		if _, err := full.Append(f, TypeName, int64(i), Fields{Subject: pub(f), Name: fmt.Sprintf("n%d", i)}); err != nil {
			t.Fatal(err)
		}
	}
	peer := NewStore(nil, full.MeshID)
	peer.Merge(full.Records()[:1])
	a, b := relay.Pipe()
	counter := &lineCounter{Conn: a}
	errc := make(chan error, 1)
	go func() { errc <- SyncRespond(context.Background(), b, peer, nil, nil) }()
	if err := SyncInitiate(context.Background(), counter, full, nil, nil); err != nil {
		t.Fatal(err)
	}
	if peer.Len() != 300 {
		t.Fatalf("peer holds %d records when the initiator saw done", peer.Len())
	}
	if err := <-errc; err != nil {
		t.Fatal(err)
	}
	if counter.records != 5 {
		t.Fatalf("%d records lines, want 5 of at most 64", counter.records)
	}
	if !reflect.DeepEqual(summarize(peer.View()), summarize(full.View())) {
		t.Fatal("views differ after sync")
	}
}

func TestOversizedLineAndOverlongHaveClose4400(t *testing.T) {
	f := detID(1)
	_, found := newMesh(t, f)
	many := Msg{T: "records"}
	for range LineRecords + 1 {
		many.Records = append(many.Records, found)
	}
	manyLine, _ := json.Marshal(many)
	bigLine, _ := json.Marshal(Msg{T: "refused", Reason: string(bytes.Repeat([]byte("x"), MaxLine))})
	for _, line := range [][]byte{
		bytes.Repeat([]byte("x"), MaxLine+1),
		[]byte(`{"t":"hello","have":[` + string(bytes.Repeat([]byte(`"a",`), maxHave)) + `"a"]}` + "\n"),
		append(bigLine, '\n'),
		append(manyLine, '\n'),
	} {
		a, b := relay.Pipe()
		for len(line) > 0 {
			n := min(len(line), maxRecord)
			a.Send(line[:n])
			line = line[n:]
		}
		c := &Lines{L: b}
		if _, err := c.Read(context.Background()); relay.CodeOf(err) != wire.CodeCrypto {
			t.Fatalf("got %v, want 4400", err)
		}
		if _, err := a.Recv(context.Background()); relay.CodeOf(err) != wire.CodeCrypto {
			t.Fatalf("peer saw %v, want 4400", err)
		}
	}
}

func TestRevokeNamingAKeyNeverIntroducedInItsPastIsDropped(t *testing.T) {
	f := detID(1)
	s, err := Found(nil, f, "f", 1)
	if err != nil {
		t.Fatal(err)
	}
	stranger := detID(9)
	r, _ := Sign(f, s.MeshID, TypeRevoke, 2, []string{s.Records()[0].Hash}, 1, Fields{Subjects: []string{pub(stranger)}})
	if added, _ := s.Merge([]*Record{r}); len(added) != 0 || s.Len() != 1 {
		t.Fatalf("stored a revoke of a key no found or admit introduced (added %d)", len(added))
	}
}

func TestViewExposesTheLatestAddrsAndTheRecordTakesOnlyCanonicalAddresses(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	a1 := b.sign(f, TypeAddrs, []*Record{found}, Fields{Addrs: []string{"100.64.1.2:47021"}})
	b.sign(f, TypeAddrs, []*Record{a1}, Fields{Addrs: []string{"100.64.1.3:47021", "[fd7a:115c:a1e0::1]:47021"}})
	if got := b.view().Members[pub(f)].Addrs; len(got) != 2 || got[0] != "100.64.1.3:47021" {
		t.Fatalf("view addrs %v, want the latest record's", got)
	}
	for _, bad := range [][]string{
		{"100.64.1.2"}, {"100.64.1.2:0"}, {"100.64.1.2:65536"}, {"host.example:47021"}, {"[fe80::1%en0]:47021"},
		{"[::ffff:100.64.1.2]:47021"}, {"[FD7A:115C:A1E0::1]:47021"}, {"100.64.1.2:047021"},
		{"100.64.1.2:1", "100.64.1.2:1"},
		{"1.1.1.1:1", "1.1.1.2:1", "1.1.1.3:1", "1.1.1.4:1", "1.1.1.5:1", "1.1.1.6:1", "1.1.1.7:1", "1.1.1.8:1", "1.1.1.9:1"},
	} {
		if _, err := Sign(f, b.meshID, TypeAddrs, 9, []string{a1.Hash}, 1, Fields{Addrs: bad}); err == nil {
			t.Fatalf("addrs %q was accepted", bad)
		}
	}
	named, err := Sign(f, b.meshID, TypeName, 9, []string{a1.Hash}, 1, Fields{Subject: pub(f), Name: "f"})
	if err != nil {
		t.Fatal(err)
	}
	body := append(bytes.TrimSuffix(named.Body, []byte("}")), []byte(`,"addrs":[]}`)...)
	forged := &Record{Body: body, Sig: ed25519.Sign(f.SignPriv, digest(recordPrefix(), body))}
	if err := forged.Verify(); err == nil {
		t.Fatal("addrs was accepted on a name record")
	}
}

func TestAddrsNullOnAnotherRecordTypeIsRefused(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	named, err := Sign(f, b.meshID, TypeName, 2, []string{found.Hash}, 1, Fields{Subject: pub(f), Name: "f"})
	if err != nil {
		t.Fatal(err)
	}
	body := append(bytes.TrimSuffix(named.Body, []byte("}")), []byte(`,"addrs":null}`)...)
	forged := &Record{Body: body, Sig: ed25519.Sign(f.SignPriv, digest(recordPrefix(), body))}
	if err := forged.Verify(); err == nil {
		t.Fatal("addrs:null was accepted on a name record")
	}
}

func TestAddrsNullOnAnAddrsRecordIsRefused(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	ok, err := Sign(f, b.meshID, TypeAddrs, 2, []string{found.Hash}, 1, Fields{Addrs: []string{}})
	if err != nil {
		t.Fatal(err)
	}
	body := bytes.Replace(ok.Body, []byte(`"addrs":[]`), []byte(`"addrs":null`), 1)
	forged := &Record{Body: body, Sig: ed25519.Sign(f.SignPriv, digest(recordPrefix(), body))}
	if err := forged.Verify(); err == nil {
		t.Fatal("addrs:null was accepted on an addrs record")
	}
}

func TestViewTellsAnEmptyAddrsRecordFromNone(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	if m := b.view().Members[pub(f)]; m.AddrsN != 0 {
		t.Fatalf("no addrs record yet, view says n %d", m.AddrsN)
	}
	a1 := b.sign(f, TypeAddrs, []*Record{found}, Fields{Addrs: []string{"100.64.1.2:47021"}})
	b.sign(f, TypeAddrs, []*Record{a1}, Fields{Addrs: []string{}})
	if m := b.view().Members[pub(f)]; len(m.Addrs) != 0 || m.AddrsN != 3 {
		t.Fatalf("after a withdrawal the view shows %v (n %d), want none (n 3)", m.Addrs, m.AddrsN)
	}
}

// Replay may meet a signer's addrs records out of counter order (a record between them is missing, so prev does not
// order them): the newest still wins.
func TestViewKeepsTheNewestAddrsWhateverTheReplayOrder(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	a2, err := Sign(f, b.meshID, TypeAddrs, 2, []string{found.Hash}, 1, Fields{Addrs: []string{"100.64.1.2:47021"}})
	if err != nil {
		t.Fatal(err)
	}
	missing := ident.B64.EncodeToString(make([]byte, 32)) // record 3, never seen
	var a4 *Record
	for at := int64(1); ; at++ {
		r, err := Sign(f, b.meshID, TypeAddrs, 4, []string{missing, found.Hash}, at, Fields{Addrs: []string{}})
		if err != nil {
			t.Fatal(err)
		}
		if bytes.Compare(r.Sum[:], a2.Sum[:]) < 0 { // replayed before a2
			a4 = r
			break
		}
	}
	v := compute(b.meshID, []*Record{found, a2, a4}, map[string]bool{missing: true}, true)
	if m := v.Members[pub(f)]; len(m.Addrs) != 0 || m.AddrsN != 4 {
		t.Fatalf("view shows %v (n %d), want the withdrawal (n 4)", m.Addrs, m.AddrsN)
	}
}
