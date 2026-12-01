package mesh

import (
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"math/rand"
	"slices"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// ADR-0026: a key a member admits joins that member's lineage, so admitting keys never opens new room;
// the founder alone is lineage 0.
func TestAKeyAdmittedByAMemberJoinsThatMembersLineage(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	m, x, y := detID(2), detID(5), detID(6)
	am := b.admit(f, m, found)
	ax := b.admit(m, x, am)
	ay := b.admit(x, y, ax)
	named := b.sign(y, TypeName, []*Record{ay}, Fields{Subject: pub(y), Name: "y"})
	want := nonceLineage(am.B.Card.C.Nonce)
	got := Lineages(b.meshID, b.recs)
	for _, c := range []struct {
		name string
		r    *Record
		want int
	}{{"found", found, 0}, {"the founder's admit", am, 0}, {"its subject admitting", ax, want}, {"a grandchild admitting", ay, want}, {"a grandchild's record", named, want}} {
		if k, ok := got[c.r.Hash]; !ok || k != c.want {
			t.Errorf("%s: lineage %d (known %v), want %d", c.name, k, ok, c.want)
		}
	}
	if want < 1 || want >= MaxLineages {
		t.Fatalf("a founder's admit starts lineage %d, want 1 to %d", want, MaxLineages-1)
	}
}

// Review of #2963: a founder's admit arriving later must not renumber the lineages of the others, or
// records dropped for a full share could have fitted. The lineage comes from the invite nonce alone.
func TestALaterFounderAdmitDoesNotRenumberTheOthers(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	last := found
	var subjects []*Record
	for i := 0; i < 20; i++ {
		s := detID(byte(10 + i))
		last = b.admit(f, s, last)
		subjects = append(subjects, b.sign(s, TypeName, []*Record{last}, Fields{Subject: pub(s), Name: "s"}))
	}
	all := Lineages(b.meshID, b.recs)
	// A node that has not received the founder's first five admits yet (each admit is followed by its
	// subject's name record) gives the remaining subjects the lineages they keep later.
	partial := Lineages(b.meshID, append([]*Record{found}, b.recs[11:]...))
	for _, r := range subjects[5:] {
		k, ok := partial[r.Hash]
		if !ok || k != all[r.Hash] {
			t.Fatalf("a subject's lineage is %d (known %v) without the earlier admits, %d with them", k, ok, all[r.Hash])
		}
	}
}

// Review of #2963: a key admitting itself does not change how it was introduced (its depth stays defined).
// A member cannot replay another key's card: verification refuses an admit whose card names another inviter.
func TestASelfAdmitDoesNotMoveAKey(t *testing.T) {
	f, m, n, k := detID(1), detID(2), detID(3), detID(4)
	b, found := newMesh(t, f)
	am := b.admit(f, m, found)
	an := b.admit(f, n, am)
	ak := b.admit(m, k, an)
	before := Lineages(b.meshID, b.recs)
	self := b.admit(k, k, ak)
	named := b.sign(k, TypeName, []*Record{self}, Fields{Subject: pub(k), Name: "k"})
	keys, _ := introductions(b.meshID, b.recs, false)
	if got := keys[pub(k)]; got.lineage != before[ak.Hash] || got.depth != 2 {
		t.Fatalf("k moved to lineage %d at depth %d, want lineage %d at depth 2", got.lineage, got.depth, before[ak.Hash])
	}
	if l := Lineages(b.meshID, b.recs)[named.Hash]; l != before[ak.Hash] {
		t.Fatalf("k's record is charged to lineage %d, want %d", l, before[ak.Hash])
	}
}

// A record whose signer was never admitted is charged to no lineage.
func TestARecordWhoseSignerWasNeverAdmittedHasNoLineage(t *testing.T) {
	f, outsider := detID(1), detID(9)
	b, found := newMesh(t, f)
	r := b.sign(outsider, TypeName, []*Record{found}, Fields{Subject: pub(outsider), Name: "o"})
	if k, ok := Lineages(b.meshID, b.recs)[r.Hash]; ok {
		t.Fatalf("outsider's record got lineage %d", k)
	}
}

// Every node agrees: the lineages do not depend on the order records are given in.
func TestLineagesDoNotDependOnRecordOrder(t *testing.T) {
	f := detID(1)
	b, found := newMesh(t, f)
	last := found
	for i := 0; i < 6; i++ {
		s := detID(byte(20 + i))
		last = b.admit(f, s, last)
		last = b.admit(s, detID(byte(40+i)), last)
	}
	want := Lineages(b.meshID, b.recs)
	rng := rand.New(rand.NewSource(1))
	for i := 0; i < 20; i++ {
		recs := append([]*Record(nil), b.recs...)
		rng.Shuffle(len(recs), func(i, j int) { recs[i], recs[j] = recs[j], recs[i] })
		got := Lineages(b.meshID, recs)
		if len(got) != len(want) {
			t.Fatalf("shuffle %d: %d records with a lineage, want %d", i, len(got), len(want))
		}
		for h, k := range want {
			if got[h] != k {
				t.Fatalf("shuffle %d: record %s lineage %d, want %d", i, h, got[h], k)
			}
		}
	}
}

// Regression #2979: lineages anchor on the found record of the mesh itself. A set that also holds another mesh's
// self-signed found record (and an admit by that founder) gives the same lineages whichever comes first, and
// keeps neither foreign record.
func TestLineagesAnchorOnTheMeshsOwnFoundRecordWhateverTheOrder(t *testing.T) {
	f, m, x := detID(1), detID(2), detID(3)
	b, found := newMesh(t, f)
	am := b.admit(f, m, found)
	b.admit(m, x, am)
	g := detID(7)
	other, otherFound := newMesh(t, g)
	otherAdmit := other.admit(g, detID(8), otherFound)
	want := Lineages(b.meshID, b.recs)
	for name, recs := range map[string][]*Record{
		"other mesh first": append([]*Record{otherFound, otherAdmit}, b.recs...),
		"other mesh last":  append(slices.Clone(b.recs), otherFound, otherAdmit),
	} {
		t.Run(name, func(t *testing.T) {
			got := Lineages(b.meshID, recs)
			if len(got) != len(want) {
				t.Fatalf("%d records have a lineage, want %d (the mesh's own)", len(got), len(want))
			}
			for h, l := range want {
				if k, ok := got[h]; !ok || k != l {
					t.Fatalf("record %s: lineage %d (known %v), want %d", h, k, ok, l)
				}
			}
			_, kept := introductions(b.meshID, recs, true)
			for _, r := range kept {
				if r == otherFound || r == otherAdmit {
					t.Fatalf("kept the other mesh's %s record", r.B.Type)
				}
			}
		})
	}
}

func detIDN(n uint32) *ident.Identity {
	var buf [8]byte
	binary.LittleEndian.PutUint32(buf[:4], n)
	signSeed := sha256.Sum256(buf[:4])
	binary.LittleEndian.PutUint32(buf[4:], ^n)
	noiseSeed := sha256.Sum256(buf[:])
	id, err := ident.FromSeeds(signSeed[:], noiseSeed[:])
	if err != nil {
		panic(err)
	}
	return id
}

func detNonce(n uint32) string {
	var b [16]byte
	binary.LittleEndian.PutUint32(b[:4], n)
	return ident.B64.EncodeToString(b[:])
}

// Founder can admit FounderAdmits (256) nodes directly in a shared-epoch mesh and all 256 are kept.
func TestFounderCanAdmit256NodesDirectlyInSharedEpoch(t *testing.T) {
	founder := detIDN(1)
	s, err := FoundV(EpochShared, nil, founder, "founder", 1)
	if err != nil {
		t.Fatal(err)
	}
	if !s.Shared() {
		t.Fatal("shared-epoch store is not using lineage shares")
	}
	admits := make([]*Record, 0, FounderAdmits)
	subjects := make([]*ident.Identity, 0, FounderAdmits)
	for i := 0; i < FounderAdmits; i++ {
		sub := detIDN(uint32(100 + i))
		card, err := MakeCard(sub, s.MeshID, founder.NodeID(), detNonce(uint32(1+i)), fmt.Sprintf("node-%03d", i))
		if err != nil {
			t.Fatal(err)
		}
		r, err := s.Append(founder, TypeAdmit, int64(10+i), Fields{Card: card})
		if err != nil {
			t.Fatalf("admit %d: %v", i+1, err)
		}
		admits = append(admits, r)
		subjects = append(subjects, sub)
	}
	for i, r := range admits {
		if !s.Has(r.Hash) {
			t.Fatalf("founder admit %d (counter %d) was not kept", i+1, r.B.N)
		}
	}
	v := s.View()
	if got, want := len(v.Members), FounderAdmits+1; got != want {
		t.Fatalf("mesh has %d members, want %d", got, want)
	}
	for i, sub := range subjects {
		if !isMember(v, sub) {
			t.Fatalf("subject %d is not a member", i+1)
		}
	}
	joined, err := FromJoin(nil, s.MeshID, s.Records())
	if err != nil {
		t.Fatal(err)
	}
	if got, want := len(joined.View().Members), FounderAdmits+1; got != want {
		t.Fatalf("joiner sees %d members, want %d", got, want)
	}
}

// A 257th founder admit is cleanly capped at FounderAdmits (256) by counter order without displacing
// earlier founder admits, while non-founder lineage isolation (ShareAdmits, ShareOrdinary) remains enforced.
func TestFounderAdmit257thIsCappedWhileNonFounderLineageIsolationHolds(t *testing.T) {
	founder := detIDN(1)
	s, err := FoundV(EpochShared, nil, founder, "founder", 1)
	if err != nil {
		t.Fatal(err)
	}
	admits := make([]*Record, 0, FounderAdmits)
	var m1, m2 *ident.Identity
	var a1, a2 *Record
	var l1, l2 int
	for i := 0; i < FounderAdmits; i++ {
		sub := detIDN(uint32(1000 + i))
		nonce := detNonce(uint32(1000 + i))
		card, err := MakeCard(sub, s.MeshID, founder.NodeID(), nonce, fmt.Sprintf("m-%03d", i))
		if err != nil {
			t.Fatal(err)
		}
		r, err := s.Append(founder, TypeAdmit, int64(10+i), Fields{Card: card})
		if err != nil {
			t.Fatalf("founder admit %d: %v", i+1, err)
		}
		admits = append(admits, r)
		l := nonceLineage(nonce)
		if m1 == nil {
			m1, a1, l1 = sub, r, l
		} else if m2 == nil && l != l1 {
			m2, a2, l2 = sub, r, l
		}
	}
	if m1 == nil || m2 == nil {
		t.Fatal("setup: could not pick two founder-admitted members in distinct lineages")
	}

	// Sign a 257th founder admit (counter = FounderAdmits + 2, after found=1 and 256 admits=2..257).
	extra := detIDN(9999)
	extraCard, err := MakeCard(extra, s.MeshID, founder.NodeID(), detNonce(9999), "extra")
	if err != nil {
		t.Fatal(err)
	}
	lastFounder := admits[len(admits)-1]
	extraAdmit, err := SignV(EpochShared, founder, s.MeshID, TypeAdmit, lastFounder.B.N+1, []string{lastFounder.Hash}, 5000, Fields{Card: extraCard})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.Merge([]*Record{extraAdmit}); err != nil {
		t.Fatal(err)
	}
	if s.Has(extraAdmit.Hash) {
		t.Fatal("257th founder admit was kept, want capped at FounderAdmits")
	}
	for i, r := range admits {
		if !s.Has(r.Hash) {
			t.Fatalf("earlier founder admit %d (counter %d) was displaced by 257th", i+1, r.B.N)
		}
	}
	if isMember(s.View(), extra) {
		t.Fatal("257th founder-admitted node became a member")
	}

	// Non-founder lineage isolation: m1 tries to flood both admits and ordinary records in lineage l1.
	// Note that m1 may share lineage l1 with other founder-admitted members, none of whom signed records yet.
	var prev1 string = a1.Hash
	var n1 uint64
	var nonFounderRecs []*Record
	for i := 0; i < ShareAdmits+8; i++ {
		n1++
		sub := detIDN(uint32(20000 + i))
		card, err := MakeCard(sub, s.MeshID, m1.NodeID(), detNonce(uint32(20000+i)), fmt.Sprintf("sub-%d", i))
		if err != nil {
			t.Fatal(err)
		}
		prevs := []string{prev1}
		if prev1 != a1.Hash {
			prevs = append(prevs, a1.Hash)
			slices.Sort(prevs)
		}
		r, err := SignV(EpochShared, m1, s.MeshID, TypeAdmit, n1, prevs, int64(6000+i), Fields{Card: card})
		if err != nil {
			t.Fatal(err)
		}
		prev1 = r.Hash
		nonFounderRecs = append(nonFounderRecs, r)
	}
	for i := 0; i < ShareOrdinary+30; i++ {
		n1++
		prevs := []string{prev1, a1.Hash}
		slices.Sort(prevs)
		r, err := SignV(EpochShared, m1, s.MeshID, TypeName, n1, prevs, int64(7000+i), Fields{Subject: pub(m1), Name: fmt.Sprintf("m1-%d", i)})
		if err != nil {
			t.Fatal(err)
		}
		prev1 = r.Hash
		nonFounderRecs = append(nonFounderRecs, r)
	}
	// m2 in distinct lineage l2 signs an admit and an ordinary name record; both must survive m1's flood.
	m2Sub := detIDN(30001)
	m2Card, err := MakeCard(m2Sub, s.MeshID, m2.NodeID(), detNonce(30001), "m2sub")
	if err != nil {
		t.Fatal(err)
	}
	m2Admit, err := SignV(EpochShared, m2, s.MeshID, TypeAdmit, 1, []string{a2.Hash}, 8000, Fields{Card: m2Card})
	if err != nil {
		t.Fatal(err)
	}
	m2Name, err := SignV(EpochShared, m2, s.MeshID, TypeName, 2, []string{m2Admit.Hash, a2.Hash}, 8001, Fields{Subject: pub(m2), Name: "m2-ok"})
	if err != nil {
		t.Fatal(err)
	}
	nonFounderRecs = append(nonFounderRecs, m2Admit, m2Name)
	if _, err := s.Merge(nonFounderRecs); err != nil {
		t.Fatal(err)
	}

	if got := keptOf(s, l1, TypeAdmit); got != ShareAdmits {
		t.Fatalf("lineage %d kept %d non-founder admits, want %d", l1, got, ShareAdmits)
	}
	if got := keptOf(s, l1, TypeName); got != ShareOrdinary {
		t.Fatalf("lineage %d kept %d ordinary records, want %d", l1, got, ShareOrdinary)
	}
	if !s.Has(m2Admit.Hash) || !s.Has(m2Name.Hash) {
		t.Fatalf("lineage %d records were displaced by lineage %d flood", l2, l1)
	}
	if !isMember(s.View(), m2Sub) {
		t.Fatal("m2's admitted member in another lineage did not become a member")
	}
}
