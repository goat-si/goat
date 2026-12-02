package mesh

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/rand/v2"
	"os"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const ownerVectorsPath = "../../protocol/vectors/owner.json"

// sharedBuilder builds deterministic Pen 2 (EpochShared, v=2) DAGs with explicit prev links.
type sharedBuilder struct {
	t      *testing.T
	meshID string
	recs   []*Record
	n      map[string]uint64
	nonce  int
	at     int64
}

func newSharedMesh(t *testing.T, founder *ident.Identity) (*sharedBuilder, *Record) {
	t.Helper()
	b := &sharedBuilder{t: t, n: map[string]uint64{}, at: 1700000000000}
	card, err := MakeCard(founder, foundMesh, foundMesh, b.nextNonce(), "founder")
	if err != nil {
		t.Fatal(err)
	}
	r, err := SignV(EpochShared, founder, foundMesh, TypeFound, 1, nil, b.at, Fields{Card: card})
	if err != nil {
		t.Fatal(err)
	}
	b.meshID = MeshIDOf(r)
	b.n[pub(founder)] = 1
	b.recs = append(b.recs, r)
	return b, r
}

func (b *sharedBuilder) nextNonce() string {
	b.nonce++
	nb := make([]byte, nonceBytes)
	nb[0], nb[1] = byte(b.nonce), byte(b.nonce>>8)
	return ident.B64.EncodeToString(nb)
}

func (b *sharedBuilder) cardWithNonce(subject, inviter *ident.Identity, nonce, name string) *Card {
	b.t.Helper()
	c, err := MakeCard(subject, b.meshID, inviter.NodeID(), nonce, name)
	if err != nil {
		b.t.Fatal(err)
	}
	return c
}

func (b *sharedBuilder) card(subject, inviter *ident.Identity, name string) *Card {
	return b.cardWithNonce(subject, inviter, b.nextNonce(), name)
}

func (b *sharedBuilder) signNAt(by *ident.Identity, n uint64, typ string, prev []*Record, at int64, f Fields) *Record {
	b.t.Helper()
	seen := make(map[string]bool, len(prev))
	hs := make([]string, 0, len(prev))
	for _, p := range prev {
		if p == nil || seen[p.Hash] {
			continue
		}
		seen[p.Hash] = true
		hs = append(hs, p.Hash)
	}
	slices.Sort(hs)
	r, err := SignV(EpochShared, by, b.meshID, typ, n, hs, at, f)
	if err != nil {
		b.t.Fatal(err)
	}
	b.recs = append(b.recs, r)
	return r
}

func (b *sharedBuilder) signAt(by *ident.Identity, typ string, prev []*Record, at int64, f Fields) *Record {
	b.n[pub(by)]++
	return b.signNAt(by, b.n[pub(by)], typ, prev, at, f)
}

func (b *sharedBuilder) sign(by *ident.Identity, typ string, prev []*Record, f Fields) *Record {
	b.at++
	return b.signAt(by, typ, prev, b.at, f)
}

func (b *sharedBuilder) admit(by, subject *ident.Identity, name string, prev ...*Record) *Record {
	return b.sign(by, TypeAdmit, prev, Fields{Card: b.card(subject, by, name)})
}

func (b *sharedBuilder) admitDistinctLineage(by, subject *ident.Identity, name string, used map[int]bool, prev ...*Record) (*Record, int) {
	b.t.Helper()
	for range 10000 {
		nonce := b.nextNonce()
		lin := nonceLineage(nonce)
		if !used[lin] {
			used[lin] = true
			return b.sign(by, TypeAdmit, prev, Fields{Card: b.cardWithNonce(subject, by, nonce, name)}), lin
		}
	}
	b.t.Fatalf("could not find unused lineage for %s", name)
	return nil, 0
}

func (b *sharedBuilder) owner(by *ident.Identity, prev []*Record, ownerName string, lamport uint64, updatedAt int64) *Record {
	b.at++
	return b.signAt(by, TypeOwner, prev, updatedAt, Fields{
		OwnerName: ownerName,
		Lamport:   lamport,
		UpdatedAt: updatedAt,
	})
}

func signRawOwnerBody(id *ident.Identity, body []byte) *Record {
	return &Record{Body: body, Sig: ed25519.Sign(id.SignPriv, digest(recordPrefix(), body))}
}

func ownerRecordsOf(recs []*Record) []*Record {
	var out []*Record
	for _, r := range recs {
		if r.B.Type == TypeOwner {
			out = append(out, r)
		}
	}
	return out
}

func newSharedStoreFor(meshID string) *Store {
	s := NewStore(nil, meshID)
	s.SetLineageShares()
	return s
}

func syncStores(t *testing.T, a, b *Store) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	srv, cli := pipe()
	errc := make(chan error, 1)
	go func() { errc <- SyncRespond(ctx, srv, a, nil, nil) }()
	if err := SyncInitiate(ctx, cli, b, nil, nil); err != nil {
		t.Fatalf("SyncInitiate: %v", err)
	}
	if err := <-errc; err != nil {
		t.Fatalf("SyncRespond: %v", err)
	}
}

func TestOwnerNameValidationSignAndVerify(t *testing.T) {
	f := detID(1)
	b, found := newSharedMesh(t, f)

	validCases := []struct {
		label string
		name  string
	}{
		{"single ASCII rune", "A"},
		{"64 ASCII runes", strings.Repeat("a", MaxOwnerNameRunes)},
		{"64 Korean runes", strings.Repeat("준", MaxOwnerNameRunes)},
		{"64 accented runes", strings.Repeat("é", MaxOwnerNameRunes)},
		{"64 CJK runes", strings.Repeat("太", MaxOwnerNameRunes)},
		{"internal space", "Alice Smith"},
		{"punctuation", "Jun's Lab (HQ)"},
	}
	for i, tc := range validCases {
		t.Run("valid/"+tc.label, func(t *testing.T) {
			if !ValidOwnerName(tc.name) {
				t.Fatalf("ValidOwnerName(%q) = false, want true", tc.name)
			}
			r, err := SignV(EpochShared, f, b.meshID, TypeOwner, uint64(2+i), []string{found.Hash}, 1000, Fields{
				OwnerName: tc.name,
				Lamport:   1,
				UpdatedAt: 1000,
			})
			if err != nil {
				t.Fatalf("SignV(%q) failed: %v", tc.name, err)
			}
			if err := r.Verify(); err != nil {
				t.Fatalf("Verify(%q) failed: %v", tc.name, err)
			}
			if r.B.OwnerName == nil || *r.B.OwnerName != tc.name {
				t.Fatalf("decoded ownerName = %v, want %q", r.B.OwnerName, tc.name)
			}
		})
	}

	invalidCases := []struct {
		label  string
		name   string
		rawUTF bool
	}{
		{"empty", "", false},
		{"ASCII spaces only", "   ", false},
		{"Unicode whitespace only", "\u00a0\u2003\u3000", false},
		{"65 ASCII runes", strings.Repeat("a", MaxOwnerNameRunes+1), false},
		{"65 Korean runes", strings.Repeat("준", MaxOwnerNameRunes+1), false},
		{"65 accented runes", strings.Repeat("é", MaxOwnerNameRunes+1), false},
		{"65 CJK runes", strings.Repeat("太", MaxOwnerNameRunes+1), false},
		{"NUL C0", "a\x00b", false},
		{"TAB C0", "a\tb", false},
		{"LF C0", "a\nb", false},
		{"CR C0", "a\rb", false},
		{"ESC C0", "a\x1bb", false},
		{"US C0", "a\x1fb", false},
		{"DEL", "a\x7fb", false},
		{"C1 U+0080", "a\u0080b", false},
		{"C1 U+0085", "a\u0085b", false},
		{"C1 U+009B", "a\u009bb", false},
		{"C1 U+009F", "a\u009fb", false},
		{"Cf RLO U+202E", "a\u202eb", false},
		{"Cf ZWSP U+200B", "a\u200bb", false},
		{"Cf BOM U+FEFF", "\ufeffAlice", false},
		{"Zl line separator U+2028", "a\u2028b", false},
		{"Zp paragraph separator U+2029", "a\u2029b", false},
		{"invalid UTF-8", string([]byte{0xff, 0xfe}), true},
	}
	for _, tc := range invalidCases {
		t.Run("invalid/"+tc.label, func(t *testing.T) {
			if ValidOwnerName(tc.name) {
				t.Fatalf("ValidOwnerName(%q) = true, want false", tc.name)
			}
			if _, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, 1000, Fields{
				OwnerName: tc.name,
				Lamport:   1,
				UpdatedAt: 1000,
			}); err == nil {
				t.Fatalf("SignV accepted invalid owner name %q", tc.name)
			}
			var body []byte
			if tc.rawUTF {
				// Embed raw invalid UTF-8 bytes directly so json.Marshal does not sanitize them.
				prefix := fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"`, b.meshID, pub(f), found.Hash)
				suffix := `","lamport":1,"updatedAt":1000}`
				body = append(append([]byte(prefix), []byte(tc.name)...), []byte(suffix)...)
			} else {
				encoded, err := json.Marshal(tc.name)
				if err != nil {
					t.Fatal(err)
				}
				body = []byte(fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":%s,"lamport":1,"updatedAt":1000}`,
					b.meshID, pub(f), found.Hash, encoded))
			}
			if err := signRawOwnerBody(f, body).Verify(); err == nil {
				t.Fatalf("Verify accepted hand-signed invalid owner name (%s)", tc.label)
			}
		})
	}
}

func TestOwnerStrictJSONAndBodyDecoding(t *testing.T) {
	f := detID(1)
	b, found := newSharedMesh(t, f)
	head := fmt.Sprintf(`"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000`, b.meshID, pub(f), found.Hash)

	badOwnerBodies := []struct {
		label string
		body  string
	}{
		{"missing ownerName", `{` + head + `,"lamport":1,"updatedAt":1000}`},
		{"missing lamport", `{` + head + `,"ownerName":"Alice","updatedAt":1000}`},
		{"missing updatedAt", `{` + head + `,"ownerName":"Alice","lamport":1}`},
		{"null ownerName", `{` + head + `,"ownerName":null,"lamport":1,"updatedAt":1000}`},
		{"null lamport", `{` + head + `,"ownerName":"Alice","lamport":null,"updatedAt":1000}`},
		{"null updatedAt", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":null}`},
		{"lamport zero", `{` + head + `,"ownerName":"Alice","lamport":0,"updatedAt":1000}`},
		{"lamport negative", `{` + head + `,"ownerName":"Alice","lamport":-1,"updatedAt":1000}`},
		{"updatedAt negative", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":-1}`},
		{"case-variant OwnerName only", `{` + head + `,"OwnerName":"Alice","lamport":1,"updatedAt":1000}`},
		{"case-variant OwnerName duplicate", `{` + head + `,"ownerName":"Alice","OwnerName":"Alice","lamport":1,"updatedAt":1000}`},
		{"case-variant LAMPORT only", `{` + head + `,"ownerName":"Alice","LAMPORT":1,"updatedAt":1000}`},
		{"case-variant LAMPORT duplicate", `{` + head + `,"ownerName":"Alice","lamport":1,"LAMPORT":1,"updatedAt":1000}`},
		{"case-variant UpdatedAt only", `{` + head + `,"ownerName":"Alice","lamport":1,"UpdatedAt":1000}`},
		{"case-variant UpdatedAt duplicate", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":1000,"UpdatedAt":1000}`},
		{"mixed with name", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":1000,"name":"n"}`},
		{"mixed with subject", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":1000,"subject":` + fmt.Sprintf("%q", pub(f)) + `}`},
		{"mixed with on", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":1000,"on":true}`},
		{"mixed with addrs", `{` + head + `,"ownerName":"Alice","lamport":1,"updatedAt":1000,"addrs":[]}`},
	}
	for _, tc := range badOwnerBodies {
		t.Run("owner/"+tc.label, func(t *testing.T) {
			if err := signRawOwnerBody(f, []byte(tc.body)).Verify(); err == nil {
				t.Fatalf("Verify accepted malformed owner body (%s): %s", tc.label, tc.body)
			}
		})
	}

	// SignV rejects lamport=0 and updatedAt=-1 directly.
	if _, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, 1000, Fields{
		OwnerName: "Alice", Lamport: 0, UpdatedAt: 1000,
	}); err == nil {
		t.Fatal("SignV accepted lamport=0")
	}
	if _, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, 1000, Fields{
		OwnerName: "Alice", Lamport: 1, UpdatedAt: -1,
	}); err == nil {
		t.Fatal("SignV accepted updatedAt=-1")
	}

	// updatedAt: 0 is accepted when explicitly signed with at=0, UpdatedAt=0.
	zeroRec, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, 0, Fields{
		OwnerName: "Epoch Zero",
		Lamport:   1,
		UpdatedAt: 0,
	})
	if err != nil {
		t.Fatalf("SignV with at=0, UpdatedAt=0 failed: %v", err)
	}
	if err := zeroRec.Verify(); err != nil {
		t.Fatalf("Verify with at=0, UpdatedAt=0 failed: %v", err)
	}
	if zeroRec.B.At != 0 || zeroRec.B.UpdatedAt == nil || *zeroRec.B.UpdatedAt != 0 {
		t.Fatalf("got at=%d updatedAt=%v, want 0 and 0", zeroRec.B.At, zeroRec.B.UpdatedAt)
	}

	// Explicit "ownerName":null, "lamport":null, "updatedAt":null on another record type (name & addrs) -> rejected.
	nameRec, err := SignV(EpochShared, f, b.meshID, TypeName, 2, []string{found.Hash}, 1000, Fields{Subject: pub(f), Name: "founder"})
	if err != nil {
		t.Fatal(err)
	}
	addrsRec, err := SignV(EpochShared, f, b.meshID, TypeAddrs, 2, []string{found.Hash}, 1000, Fields{Addrs: []string{"100.64.1.2:47021"}})
	if err != nil {
		t.Fatal(err)
	}
	for _, base := range []struct {
		typ string
		rec *Record
	}{{"name", nameRec}, {"addrs", addrsRec}} {
		for _, field := range []string{"ownerName", "lamport", "updatedAt"} {
			t.Run("mixed_null/"+base.typ+"/"+field, func(t *testing.T) {
				body := append(bytes.TrimSuffix(base.rec.Body, []byte("}")), []byte(fmt.Sprintf(`,"%s":null}`, field))...)
				if err := signRawOwnerBody(f, body).Verify(); err == nil {
					t.Fatalf("Verify accepted %s:null on a %s record", field, base.typ)
				}
			})
		}
	}
}

func TestOwnerProtocolVersionGateAndMembership(t *testing.T) {
	f, outsider, revoked := detID(1), detID(2), detID(3)

	// 1. Sign (v1) and SignV(1, ...) for TypeOwner fail with ErrOwnerRequiresV2.
	v1b, v1found := newMesh(t, f)
	if _, err := Sign(f, v1b.meshID, TypeOwner, 2, []string{v1found.Hash}, 100, Fields{
		OwnerName: "V1 Owner", Lamport: 1, UpdatedAt: 100,
	}); !errors.Is(err, ErrOwnerRequiresV2) {
		t.Fatalf("Sign(v1, TypeOwner) err = %v, want ErrOwnerRequiresV2", err)
	}
	if _, err := SignV(1, f, v1b.meshID, TypeOwner, 2, []string{v1found.Hash}, 100, Fields{
		OwnerName: "V1 Owner", Lamport: 1, UpdatedAt: 100,
	}); !errors.Is(err, ErrOwnerRequiresV2) {
		t.Fatalf("SignV(1, TypeOwner) err = %v, want ErrOwnerRequiresV2", err)
	}

	// 2. Hand-signed raw v:1 TypeOwner record fails Verify() with ErrOwnerRequiresV2.
	rawV1 := []byte(fmt.Sprintf(`{"v":1,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":100,"ownerName":"V1 Owner","lamport":1,"updatedAt":100}`,
		v1b.meshID, pub(f), v1found.Hash))
	if err := signRawOwnerBody(f, rawV1).Verify(); !errors.Is(err, ErrOwnerRequiresV2) {
		t.Fatalf("hand-signed v1 owner Verify() err = %v, want ErrOwnerRequiresV2", err)
	}

	// 3. Store.Append and Store.SetOwner on a v1 mesh fail with ErrOwnerRequiresV2.
	sV1, err := Found(nil, f, "founder", 1)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := sV1.Append(f, TypeOwner, 2, Fields{OwnerName: "V1 Owner", Lamport: 1, UpdatedAt: 2}); !errors.Is(err, ErrOwnerRequiresV2) {
		t.Fatalf("v1 Store.Append(TypeOwner) err = %v, want ErrOwnerRequiresV2", err)
	}
	if _, err := sV1.SetOwner(f, "V1 Owner", 2); !errors.Is(err, ErrOwnerRequiresV2) {
		t.Fatalf("v1 Store.SetOwner err = %v, want ErrOwnerRequiresV2", err)
	}

	// 4. Store.SetOwner on a v2 (EpochShared) mesh succeeds, and SyncRespond still refuses a v1.1 peer with 4509.
	sV2, err := FoundV(EpochShared, nil, f, "founder", 100)
	if err != nil {
		t.Fatal(err)
	}
	rec, err := sV2.SetOwner(f, "Pen 2 Mesh", 200)
	if err != nil {
		t.Fatalf("v2 Store.SetOwner failed: %v", err)
	}
	if rec.B.V != EpochShared {
		t.Fatalf("owner record v=%d, want %d", rec.B.V, EpochShared)
	}
	if got := sV2.View().Owner; got == nil || got.OwnerName != "Pen 2 Mesh" || got.Lamport != 1 || got.UpdatedAt != 200 || got.SignerNodeID != f.NodeID() {
		t.Fatalf("unexpected v2 Owner view: %+v", got)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	srv, cli := pipe()
	oldPeer := &Lines{L: cli}
	if err := oldPeer.Write(Msg{T: "hello", Pen: Version, Have: []string{sV2.Records()[0].Hash}}); err != nil {
		t.Fatal(err)
	}
	if err := SyncRespond(ctx, srv, sV2, nil, nil); relay.CodeOf(err) != wire.CodeEpoch {
		t.Fatalf("SyncRespond to 1.1 peer returned %v, want close code %d", err, wire.CodeEpoch)
	}
	srv, cli = pipe()
	emptyOld := &Lines{L: cli}
	if err := emptyOld.Write(Msg{T: "hello", Pen: Version}); err != nil {
		t.Fatal(err)
	}
	if err := emptyOld.Write(Msg{T: "done"}); err != nil {
		t.Fatal(err)
	}
	if err := SyncRespond(ctx, srv, sV2, nil, nil); relay.CodeOf(err) != wire.CodeEpoch {
		t.Fatalf("SyncRespond to empty 1.1 peer returned %v, want close code %d", err, wire.CodeEpoch)
	}

	// 5. FoundWithOwner creates a v2 (Shared) store with found + owner (lamport: 1), persisted cleanly and verified after Load.
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := FoundWithOwner(st, f, "founder", "   ", 500); err == nil {
		t.Fatal("FoundWithOwner accepted whitespace-only owner name")
	}
	owned, err := FoundWithOwner(st, f, "founder", "Jun's Lab", 500)
	if err != nil {
		t.Fatalf("FoundWithOwner failed: %v", err)
	}
	if !owned.Shared() || owned.Len() != 2 {
		t.Fatalf("FoundWithOwner: shared=%v len=%d, want true and 2", owned.Shared(), owned.Len())
	}
	for _, r := range owned.Records() {
		if err := r.Verify(); err != nil {
			t.Fatalf("FoundWithOwner record failed Verify: %v", err)
		}
		if r.B.V != EpochShared {
			t.Fatalf("FoundWithOwner record v=%d, want %d", r.B.V, EpochShared)
		}
	}
	wantOwner := owned.View().Owner
	if wantOwner == nil || wantOwner.OwnerName != "Jun's Lab" || wantOwner.Lamport != 1 || wantOwner.UpdatedAt != 500 || wantOwner.SignerNodeID != f.NodeID() {
		t.Fatalf("FoundWithOwner view.Owner = %+v", wantOwner)
	}
	reloaded, err := Load(st)
	if err != nil {
		t.Fatalf("Load after FoundWithOwner failed: %v", err)
	}
	if !reloaded.Shared() || reloaded.Len() != 2 {
		t.Fatalf("reloaded FoundWithOwner: shared=%v len=%d, want true and 2", reloaded.Shared(), reloaded.Len())
	}
	if !reflect.DeepEqual(reloaded.View().Owner, wantOwner) {
		t.Fatalf("reloaded Owner = %+v, want %+v", reloaded.View().Owner, wantOwner)
	}

	// 6. Non-member and revoked member calling SetOwner fail with ErrNotMember.
	if _, err := owned.SetOwner(outsider, "Outsider", 600); !errors.Is(err, ErrNotMember) {
		t.Fatalf("outsider SetOwner err = %v, want ErrNotMember", err)
	}
	card, err := MakeCard(revoked, owned.MeshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{9}, nonceBytes)), "rev")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := owned.Append(f, TypeAdmit, 601, Fields{Card: card}); err != nil {
		t.Fatal(err)
	}
	if _, err := owned.Append(f, TypeRevoke, 602, Fields{Subjects: []string{pub(revoked)}}); err != nil {
		t.Fatal(err)
	}
	if _, err := owned.SetOwner(revoked, "Revoked", 603); !errors.Is(err, ErrNotMember) {
		t.Fatalf("revoked member SetOwner err = %v, want ErrNotMember", err)
	}
}

func TestOwnerSignatureVerificationChannelAndCompactionIntegrity(t *testing.T) {
	f, peerID := detID(1), detID(2)
	b, found := newSharedMesh(t, f)

	r, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, 1000, Fields{
		OwnerName: "Signed Owner",
		Lamport:   1,
		UpdatedAt: 1000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := r.Verify(); err != nil {
		t.Fatalf("valid owner record failed Verify: %v", err)
	}

	// Tampering with ownerName, lamport, updatedAt, by, or flipping a bit in Sig fails Verify().
	tamperCases := []struct {
		label string
		rec   *Record
	}{
		{"tamper ownerName", &Record{Body: bytes.Replace(r.Body, []byte(`"Signed Owner"`), []byte(`"Tamper Owner"`), 1), Sig: slices.Clone(r.Sig)}},
		{"tamper lamport", &Record{Body: bytes.Replace(r.Body, []byte(`"lamport":1`), []byte(`"lamport":2`), 1), Sig: slices.Clone(r.Sig)}},
		{"tamper updatedAt", &Record{Body: bytes.Replace(r.Body, []byte(`"updatedAt":1000`), []byte(`"updatedAt":1001`), 1), Sig: slices.Clone(r.Sig)}},
		{"tamper by", &Record{Body: bytes.Replace(r.Body, []byte(pub(f)), []byte(pub(peerID)), 1), Sig: slices.Clone(r.Sig)}},
		{"flip sig bit", func() *Record {
			sig := slices.Clone(r.Sig)
			sig[len(sig)/2] ^= 0x01
			return &Record{Body: slices.Clone(r.Body), Sig: sig}
		}()},
	}
	for _, tc := range tamperCases {
		t.Run(tc.label, func(t *testing.T) {
			if err := tc.rec.Verify(); err == nil {
				t.Fatalf("Verify accepted %s", tc.label)
			}
		})
	}

	// Wrong channel protocol tag fails Verify() in both directions.
	oldChannel := state.Channel
	t.Cleanup(func() { state.Channel = oldChannel })
	for _, pair := range [][2]string{{"", "dev"}, {"dev", ""}} {
		state.Channel = pair[0]
		_, chFound := newSharedMesh(t, f)
		chOwner, err := SignV(EpochShared, f, MeshIDOf(chFound), TypeOwner, 2, []string{chFound.Hash}, 1000, Fields{
			OwnerName: "Channel Owner",
			Lamport:   1,
			UpdatedAt: 1000,
		})
		if err != nil {
			t.Fatal(err)
		}
		if err := chOwner.Verify(); err != nil {
			t.Fatalf("channel %q: own owner record failed Verify: %v", pair[0], err)
		}
		state.Channel = pair[1]
		if err := chOwner.Verify(); err == nil {
			t.Fatalf("channel %q accepted owner record signed on channel %q", pair[1], pair[0])
		}
	}
	state.Channel = oldChannel

	// Winning owner record kept after singleton compaction retains exact raw Body & Sig bytes,
	// survives Save() + Load(), and verifies on a synced peer.
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s, err := FoundWithOwner(st, f, "founder", "Owner 1", 1000)
	if err != nil {
		t.Fatal(err)
	}
	var last *Record
	for i := 2; i <= 6; i++ {
		last, err = s.SetOwner(f, fmt.Sprintf("Owner %d", i), int64(1000+i))
		if err != nil {
			t.Fatal(err)
		}
	}
	wantBody := slices.Clone(last.Body)
	wantSig := slices.Clone(last.Sig)

	checkKept := func(label string, recs []*Record) {
		t.Helper()
		owners := ownerRecordsOf(recs)
		if len(owners) != 1 {
			t.Fatalf("%s: kept %d owner records, want 1", label, len(owners))
		}
		if err := owners[0].Verify(); err != nil {
			t.Fatalf("%s: Verify failed: %v", label, err)
		}
		if !bytes.Equal(owners[0].Body, wantBody) {
			t.Fatalf("%s: kept Body bytes differ from original", label)
		}
		if !bytes.Equal(owners[0].Sig, wantSig) {
			t.Fatalf("%s: kept Sig bytes differ from original", label)
		}
	}

	checkKept("in-memory after compaction", s.Records())

	reloaded, err := Load(st)
	if err != nil {
		t.Fatal(err)
	}
	checkKept("reloaded from disk", reloaded.Records())

	peer := NewStore(nil, s.MeshID)
	syncStores(t, s, peer)
	checkKept("synced peer", peer.Records())
	if !reflect.DeepEqual(peer.View().Owner, s.View().Owner) {
		t.Fatalf("peer Owner = %+v, want %+v", peer.View().Owner, s.View().Owner)
	}
}

func TestOwnerConflictTieBreakingAndRevocation(t *testing.T) {
	// Choose three deterministic identities sorted strictly by NodeID().
	candidates := []*ident.Identity{detID(2), detID(3), detID(4)}
	slices.SortFunc(candidates, func(a, b *ident.Identity) int {
		return strings.Compare(a.NodeID(), b.NodeID())
	})
	smallID, midID, largeID := candidates[0], candidates[1], candidates[2]
	if !(smallID.NodeID() < midID.NodeID() && midID.NodeID() < largeID.NodeID()) {
		t.Fatalf("setup: expected strictly ordered NodeIDs, got %s, %s, %s", smallID.NodeID(), midID.NodeID(), largeID.NodeID())
	}

	t.Run("higher_lamport_wins", func(t *testing.T) {
		f := detID(1)
		b, found := newSharedMesh(t, f)
		aSmall := b.admit(f, smallID, "small", found)
		aLarge := b.admit(f, largeID, "large", aSmall)
		oLarge := b.owner(largeID, []*Record{aLarge}, "Large Lower Lamport", 2, 5000)
		oSmall := b.owner(smallID, []*Record{aSmall}, "Small Higher Lamport", 3, 1000)

		for _, order := range [][]*Record{
			{found, aSmall, aLarge, oLarge, oSmall},
			{found, aSmall, aLarge, oSmall, oLarge},
		} {
			s := newSharedStoreFor(b.meshID)
			mergeEach(t, s, order)
			got := s.View().Owner
			if got == nil || got.RecordHash != oSmall.Hash || got.Lamport != 3 || got.OwnerName != "Small Higher Lamport" {
				t.Fatalf("higher lamport did not win: got %+v, want hash %s", got, oSmall.Hash)
			}
			if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != oSmall.Hash {
				t.Fatalf("compaction kept %d owners, want only %s", len(owners), oSmall.Hash)
			}
		}
	})

	t.Run("equal_lamport_higher_updated_at_wins", func(t *testing.T) {
		f := detID(1)
		b, found := newSharedMesh(t, f)
		aSmall := b.admit(f, smallID, "small", found)
		aLarge := b.admit(f, largeID, "large", aSmall)
		oLarge := b.owner(largeID, []*Record{aLarge}, "Large Older", 5, 1000)
		oSmall := b.owner(smallID, []*Record{aSmall}, "Small Newer", 5, 2000)

		for _, order := range [][]*Record{
			{found, aSmall, aLarge, oLarge, oSmall},
			{found, aSmall, aLarge, oSmall, oLarge},
		} {
			s := newSharedStoreFor(b.meshID)
			mergeEach(t, s, order)
			got := s.View().Owner
			if got == nil || got.RecordHash != oSmall.Hash || got.UpdatedAt != 2000 || got.OwnerName != "Small Newer" {
				t.Fatalf("higher updatedAt did not win: got %+v, want hash %s", got, oSmall.Hash)
			}
			if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != oSmall.Hash {
				t.Fatalf("compaction kept %d owners, want only %s", len(owners), oSmall.Hash)
			}
		}
	})

	t.Run("equal_lamport_and_updated_at_higher_signer_node_id_wins", func(t *testing.T) {
		f := detID(1)
		b, found := newSharedMesh(t, f)
		aSmall := b.admit(f, smallID, "small", found)
		aMid := b.admit(f, midID, "mid", aSmall)
		aLarge := b.admit(f, largeID, "large", aMid)
		oSmall := b.owner(smallID, []*Record{aSmall}, "Small Node", 7, 3000)
		oMid := b.owner(midID, []*Record{aMid}, "Mid Node", 7, 3000)
		oLarge := b.owner(largeID, []*Record{aLarge}, "Large Node", 7, 3000)

		competing := []*Record{oSmall, oMid, oLarge}
		perms := [][3]int{{0, 1, 2}, {0, 2, 1}, {1, 0, 2}, {1, 2, 0}, {2, 0, 1}, {2, 1, 0}}
		var wantHashes []string
		var wantOwner *Owner
		for idx, p := range perms {
			s := newSharedStoreFor(b.meshID)
			order := []*Record{found, aSmall, aMid, aLarge, competing[p[0]], competing[p[1]], competing[p[2]]}
			mergeEach(t, s, order)
			got := s.View().Owner
			if got == nil || got.RecordHash != oLarge.Hash || got.SignerNodeID != largeID.NodeID() || got.OwnerName != "Large Node" {
				t.Fatalf("perm %v: got %+v, want largeID %s (%s)", p, got, largeID.NodeID(), oLarge.Hash)
			}
			if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != oLarge.Hash {
				t.Fatalf("perm %v: kept %d owners, want only %s", p, len(owners), oLarge.Hash)
			}
			if idx == 0 {
				wantHashes = hashesOf(s)
				wantOwner = got
			} else if !slices.Equal(hashesOf(s), wantHashes) {
				t.Fatalf("perm %v: kept hashes differ", p)
			}
		}

		// Two peers that each saw different competing updates first converge identically on sync.
		peerA := newSharedStoreFor(b.meshID)
		mergeEach(t, peerA, []*Record{found, aSmall, aMid, aLarge, oSmall, oMid})
		peerB := newSharedStoreFor(b.meshID)
		mergeEach(t, peerB, []*Record{found, aSmall, aMid, aLarge, oLarge})
		syncStores(t, peerA, peerB)
		if !reflect.DeepEqual(peerA.View().Owner, wantOwner) || !reflect.DeepEqual(peerB.View().Owner, wantOwner) {
			t.Fatalf("synced peers disagree on Owner: A=%+v B=%+v want=%+v", peerA.View().Owner, peerB.View().Owner, wantOwner)
		}
		if !slices.Equal(hashesOf(peerA), hashesOf(peerB)) || !slices.Equal(hashesOf(peerA), wantHashes) {
			t.Fatalf("synced peers disagree on kept hashes: A=%v B=%v want=%v", hashesOf(peerA), hashesOf(peerB), wantHashes)
		}
	})

	t.Run("non_compromised_revoke_keeps_earlier_owner_and_blocks_later_owner", func(t *testing.T) {
		f, a := detID(1), detID(10)
		b, found := newSharedMesh(t, f)
		admitA := b.admit(f, a, "alice", found)
		earlyOwner := b.owner(a, []*Record{admitA}, "Before Revoke", 2, 1000)
		revokeA := b.sign(f, TypeRevoke, []*Record{found, admitA, earlyOwner}, Fields{Subjects: []string{pub(a)}, Compromised: false})
		lateOwner := b.owner(a, []*Record{admitA, earlyOwner, revokeA}, "After Revoke", 99, 9000)

		s := newSharedStoreFor(b.meshID)
		mergeEach(t, s, []*Record{found, admitA, earlyOwner, revokeA, lateOwner})
		got := s.View().Owner
		if got == nil || got.RecordHash != earlyOwner.Hash || got.OwnerName != "Before Revoke" || got.Lamport != 2 {
			t.Fatalf("got Owner %+v, want earlier owner %s", got, earlyOwner.Hash)
		}
		if s.View().Effective[lateOwner.Hash] {
			t.Fatal("revoked member's subsequent owner record took effect")
		}
		if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != earlyOwner.Hash {
			t.Fatalf("kept owners = %d, want only earlyOwner", len(owners))
		}
	})

	t.Run("compromised_revoke_drops_owner_even_with_higher_lamport", func(t *testing.T) {
		f, a, c, honest := detID(1), detID(11), detID(12), detID(13)
		b, found := newSharedMesh(t, f)
		admitA := b.admit(f, a, "alice", found)
		admitHonest := b.admit(f, honest, "honest", found, admitA)
		admitC := b.admit(a, c, "carol", admitA, admitHonest)
		honestOwner := b.owner(honest, []*Record{admitHonest}, "Honest Owner", 2, 1000)
		compOwner := b.owner(a, []*Record{admitA, admitC, honestOwner}, "Compromised Owner", 50, 5000)
		transitiveOwner := b.owner(c, []*Record{admitC, compOwner}, "Transitively Compromised", 99, 9000)
		revokeComp := b.sign(f, TypeRevoke, []*Record{found, admitHonest, admitA, admitC, compOwner, transitiveOwner}, Fields{Subjects: []string{pub(a)}, Compromised: true})

		s := newSharedStoreFor(b.meshID)
		if _, err := s.Merge([]*Record{found, admitA, admitHonest, admitC, honestOwner, compOwner, transitiveOwner, revokeComp}); err != nil {
			t.Fatal(err)
		}
		got := s.View().Owner
		if got == nil || got.RecordHash != honestOwner.Hash || got.OwnerName != "Honest Owner" || got.Lamport != 2 {
			t.Fatalf("got Owner %+v, want honestOwner %s", got, honestOwner.Hash)
		}
		if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != honestOwner.Hash {
			t.Fatalf("compaction kept %d owners, want only honestOwner", len(owners))
		}
	})

	t.Run("fork_same_signer_and_counter_obeys_canonical_order", func(t *testing.T) {
		f := detID(1)
		b, found := newSharedMesh(t, f)
		// Find a pair of forked (f, n=2) owner records where low (lamport=5) has strictly smaller raw SHA-256 than high (lamport=100).
		var low, high *Record
		for ts := int64(1000); ts < 2000; ts++ {
			rLow, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, ts, Fields{
				OwnerName: "Canonical Low",
				Lamport:   5,
				UpdatedAt: ts,
			})
			if err != nil {
				t.Fatal(err)
			}
			rHigh, err := SignV(EpochShared, f, b.meshID, TypeOwner, 2, []string{found.Hash}, ts+10000, Fields{
				OwnerName: "Fork High",
				Lamport:   100,
				UpdatedAt: ts + 10000,
			})
			if err != nil {
				t.Fatal(err)
			}
			if bytes.Compare(rLow.Sum[:], rHigh.Sum[:]) < 0 {
				low, high = rLow, rHigh
				break
			}
		}
		if low == nil || high == nil {
			t.Fatal("setup: could not construct fork pair with raw hash(low) < raw hash(high)")
		}

		for _, order := range [][]*Record{{found, low, high}, {found, high, low}} {
			v := compute(b.meshID, order, nil, true)
			if !v.Effective[low.Hash] || v.Effective[high.Hash] {
				t.Fatalf("effective mismatch: low=%v high=%v", v.Effective[low.Hash], v.Effective[high.Hash])
			}
			if v.Owner == nil || v.Owner.RecordHash != low.Hash || v.Owner.Lamport != 5 || v.Owner.OwnerName != "Canonical Low" {
				t.Fatalf("fork view.Owner = %+v, want low (%s)", v.Owner, low.Hash)
			}
			s := newSharedStoreFor(b.meshID)
			if _, err := s.Merge(order); err != nil {
				t.Fatal(err)
			}
			if got := s.View().Owner; got == nil || got.RecordHash != low.Hash || got.Lamport != 5 {
				t.Fatalf("store fork Owner = %+v, want low (%s)", got, low.Hash)
			}
			if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != low.Hash {
				t.Fatalf("compaction kept %d owners, want only canonical low", len(owners))
			}
		}
	})
}

func TestOwnerSingletonCompaction200SequentialUpdates(t *testing.T) {
	f := detID(1)
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s, err := FoundV(EpochShared, st, f, "founder", 1000)
	if err != nil {
		t.Fatal(err)
	}
	var last *Record
	for i := 1; i <= 200; i++ {
		last, err = s.SetOwner(f, fmt.Sprintf("Owner #%03d", i), int64(1000+i))
		if err != nil {
			t.Fatalf("SetOwner #%d failed: %v", i, err)
		}
	}

	// 1. In-memory store holds exactly 1 TypeOwner record.
	inMemOwners := ownerRecordsOf(s.Records())
	if len(inMemOwners) != 1 {
		t.Fatalf("in-memory store holds %d owner records, want 1", len(inMemOwners))
	}
	if err := inMemOwners[0].Verify(); err != nil {
		t.Fatalf("kept owner record failed Verify: %v", err)
	}
	if inMemOwners[0].Hash != last.Hash {
		t.Fatalf("kept owner hash = %s, want %s", inMemOwners[0].Hash, last.Hash)
	}
	got := s.View().Owner
	if got == nil || got.Lamport != 200 || got.OwnerName != "Owner #200" || got.UpdatedAt != 1200 || got.RecordHash != last.Hash {
		t.Fatalf("in-memory View().Owner = %+v, want Lamport=200 OwnerName='Owner #200'", got)
	}

	// 2. mesh.json on disk holds exactly 1 TypeOwner record.
	var disk storeFile
	ok, err := st.ReadJSON("mesh.json", &disk)
	if err != nil || !ok {
		t.Fatalf("ReadJSON(mesh.json): ok=%v err=%v", ok, err)
	}
	diskOwners := 0
	for _, r := range disk.Records {
		if err := r.Verify(); err != nil {
			t.Fatalf("mesh.json record failed Verify: %v", err)
		}
		if r.B.Type == TypeOwner {
			diskOwners++
			if r.Hash != last.Hash {
				t.Fatalf("mesh.json owner hash = %s, want %s", r.Hash, last.Hash)
			}
		}
	}
	if diskOwners != 1 {
		t.Fatalf("mesh.json holds %d owner records, want 1", diskOwners)
	}

	// 3. Reloading via Load(st) keeps exactly 1 TypeOwner record and identical View().Owner.
	reloaded, err := Load(st)
	if err != nil {
		t.Fatalf("Load(st) failed: %v", err)
	}
	reloadedOwners := ownerRecordsOf(reloaded.Records())
	if len(reloadedOwners) != 1 {
		t.Fatalf("reloaded store holds %d owner records, want 1", len(reloadedOwners))
	}
	if err := reloadedOwners[0].Verify(); err != nil {
		t.Fatalf("reloaded owner record failed Verify: %v", err)
	}
	if !reflect.DeepEqual(reloaded.View().Owner, got) {
		t.Fatalf("reloaded View().Owner = %+v, want %+v", reloaded.View().Owner, got)
	}
}

func TestOwnerMultiLineageCompactionAndPeerConvergence(t *testing.T) {
	f, a, bID, c := detID(1), detID(2), detID(3), detID(4)
	bl, found := newSharedMesh(t, f)
	used := map[int]bool{0: true}
	admitA, linA := bl.admitDistinctLineage(f, a, "alice", used, found)
	admitB, linB := bl.admitDistinctLineage(f, bID, "bob", used, admitA)
	admitC, linC := bl.admitDistinctLineage(f, c, "carol", used, admitB)
	if linA == linB || linA == linC || linB == linC {
		t.Fatalf("setup: expected distinct lineages, got %d %d %d", linA, linB, linC)
	}

	// Concurrent and sequential owner updates across founder (lineage 0) and lineages linA, linB, linC.
	// Per ADR-0026, each record names both its signer's admission record and its signer's own previous record.
	oF1 := bl.owner(f, []*Record{found, admitC}, "Founder v1", 1, 1000)
	oA1 := bl.owner(a, []*Record{admitA, oF1}, "Alice v2", 2, 1100)
	oB1 := bl.owner(bID, []*Record{admitB, oF1}, "Bob v2", 2, 1200)
	oC1 := bl.owner(c, []*Record{admitC, oA1, oB1}, "Carol v3", 3, 1300)
	oF2 := bl.owner(f, []*Record{found, oF1, oC1}, "Founder v4", 4, 1400)
	oA2 := bl.owner(a, []*Record{admitA, oA1, oF2}, "Alice v5", 5, 1500)
	oB2 := bl.owner(bID, []*Record{admitB, oB1, oF2}, "Bob v5", 5, 1600)
	oC2 := bl.owner(c, []*Record{admitC, oC1, oA2, oB2}, "Carol Final v6", 6, 1700)

	all := slices.Clone(bl.recs)
	peers := make([]*Store, 4)
	for i := range peers {
		rng := rand.New(rand.NewPCG(uint64(i+1), 42))
		shuffled := slices.Clone(all)
		rng.Shuffle(len(shuffled), func(x, y int) { shuffled[x], shuffled[y] = shuffled[y], shuffled[x] })
		peers[i] = newSharedStoreFor(bl.meshID)
		mergeEach(t, peers[i], shuffled)
	}
	// Sync every pair of peers via SyncInitiate / SyncRespond.
	for round := range 2 {
		_ = round
		for i := range peers {
			for j := i + 1; j < len(peers); j++ {
				syncStores(t, peers[i], peers[j])
			}
		}
	}

	wantHashes := hashesOf(peers[0])
	wantOwner := peers[0].View().Owner
	if wantOwner == nil || wantOwner.RecordHash != oC2.Hash || wantOwner.Lamport != 6 || wantOwner.OwnerName != "Carol Final v6" {
		t.Fatalf("unexpected winning owner: %+v, want %s", wantOwner, oC2.Hash)
	}
	for i, p := range peers {
		owners := ownerRecordsOf(p.Records())
		if len(owners) != 1 || owners[0].Hash != oC2.Hash {
			t.Fatalf("peer %d kept %d owner records, want 1 (%s)", i, len(owners), oC2.Hash)
		}
		if err := owners[0].Verify(); err != nil {
			t.Fatalf("peer %d kept owner failed Verify: %v", i, err)
		}
		if !slices.Equal(hashesOf(p), wantHashes) {
			t.Fatalf("peer %d kept hashes differ from peer 0", i)
		}
		if !reflect.DeepEqual(p.View().Owner, wantOwner) {
			t.Fatalf("peer %d Owner = %+v, want %+v", i, p.View().Owner, wantOwner)
		}
	}
}

func TestOwnerLineageSaturationProtectsWinningOwner(t *testing.T) {
	f, a, bID := detID(1), detID(2), detID(3)
	bl, found := newSharedMesh(t, f)
	used := map[int]bool{0: true}
	admitA, linA := bl.admitDistinctLineage(f, a, "alice", used, found)
	admitB, linB := bl.admitDistinctLineage(f, bID, "bob", used, admitA)

	// Fill alice's lineage with ShareOrdinary + 40 ordinary records (mix of name & addrs),
	// with the winning owner record placed mid-chain so its predecessor can be evicted to bare.
	const totalOrdinary = ShareOrdinary + 40
	prevA := admitA
	for i := range 50 {
		if i%2 == 0 {
			prevA = bl.sign(a, TypeName, []*Record{prevA, admitA}, Fields{Subject: pub(a), Name: fmt.Sprintf("a%d", i)})
		} else {
			prevA = bl.sign(a, TypeAddrs, []*Record{prevA, admitA}, Fields{Addrs: []string{fmt.Sprintf("100.64.1.%d:47021", 1+(i%200))}})
		}
	}
	winOwner := bl.owner(a, []*Record{prevA, admitA}, "Protected Owner", 42, 50000)
	prevA = winOwner
	for i := 50; i < totalOrdinary; i++ {
		if i%2 == 0 {
			prevA = bl.sign(a, TypeName, []*Record{prevA, admitA}, Fields{Subject: pub(a), Name: fmt.Sprintf("a%d", i)})
		} else {
			prevA = bl.sign(a, TypeAddrs, []*Record{prevA, admitA}, Fields{Addrs: []string{fmt.Sprintf("100.64.2.%d:47021", 1+(i%200))}})
		}
	}

	// Fill bob's lineage with ShareOrdinary + 40 ordinary records.
	prevB := admitB
	for i := range totalOrdinary {
		if i%2 == 0 {
			prevB = bl.sign(bID, TypeName, []*Record{prevB, admitB}, Fields{Subject: pub(bID), Name: fmt.Sprintf("b%d", i)})
		} else {
			prevB = bl.sign(bID, TypeAddrs, []*Record{prevB, admitB}, Fields{Addrs: []string{fmt.Sprintf("100.64.3.%d:47021", 1+(i%200))}})
		}
	}

	rev := slices.Clone(bl.recs)
	slices.Reverse(rev)

	for _, tc := range []struct {
		label string
		recs  []*Record
	}{{"forward", bl.recs}, {"reverse", rev}} {
		t.Run(tc.label, func(t *testing.T) {
			s := newSharedStoreFor(bl.meshID)
			if _, err := s.Merge(tc.recs); err != nil {
				t.Fatal(err)
			}
			if !s.Has(winOwner.Hash) {
				t.Fatal("winning owner record was evicted under lineage saturation")
			}
			owners := ownerRecordsOf(s.Records())
			if len(owners) != 1 || owners[0].Hash != winOwner.Hash {
				t.Fatalf("kept %d owner records, want 1 (%s)", len(owners), winOwner.Hash)
			}
			if err := owners[0].Verify(); err != nil {
				t.Fatalf("kept winning owner failed Verify: %v", err)
			}
			got := s.View().Owner
			if got == nil || got.RecordHash != winOwner.Hash || got.Lamport != 42 || got.OwnerName != "Protected Owner" {
				t.Fatalf("View().Owner = %+v, want winOwner (%s)", got, winOwner.Hash)
			}

			aOwners := keptOf(s, linA, TypeOwner)
			aOrdinary := keptOf(s, linA, TypeName) + keptOf(s, linA, TypeAddrs)
			if aOwners != 1 {
				t.Fatalf("winner lineage keeps %d owner records, want 1", aOwners)
			}
			if aOrdinary != ShareOrdinary-1 {
				t.Fatalf("winner lineage keeps %d ordinary records, want %d", aOrdinary, ShareOrdinary-1)
			}
			if aOwners+aOrdinary != ShareOrdinary {
				t.Fatalf("winner lineage total ordinary+owner = %d, want <= %d", aOwners+aOrdinary, ShareOrdinary)
			}

			bOrdinary := keptOf(s, linB, TypeName) + keptOf(s, linB, TypeAddrs)
			if bOrdinary != ShareOrdinary {
				t.Fatalf("other lineage keeps %d ordinary records, want %d", bOrdinary, ShareOrdinary)
			}
			if s.Len() > MaxRecords {
				t.Fatalf("total stored records %d exceeds MaxRecords (%d)", s.Len(), MaxRecords)
			}
		})
	}
}

func TestOwnerAdversarialMaxLamportDoesNotEvictHonestOwner(t *testing.T) {
	t.Run("plain_revoked_member_max_uint64", func(t *testing.T) {
		f, attacker := detID(1), detID(2)
		s, err := FoundWithOwner(nil, f, "founder", "Honest Owner", 1000)
		if err != nil {
			t.Fatal(err)
		}
		honestHash := s.View().Owner.RecordHash
		card, err := MakeCard(attacker, s.MeshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{5}, nonceBytes)), "attacker")
		if err != nil {
			t.Fatal(err)
		}
		admitAtt, err := s.Append(f, TypeAdmit, 1001, Fields{Card: card})
		if err != nil {
			t.Fatal(err)
		}
		revAtt, err := s.Append(f, TypeRevoke, 1002, Fields{Subjects: []string{pub(attacker)}, Compromised: false})
		if err != nil {
			t.Fatal(err)
		}
		attackOwner, err := SignV(EpochShared, attacker, s.MeshID, TypeOwner, 1, []string{admitAtt.Hash, revAtt.Hash}, 9999, Fields{
			OwnerName: "Attacker Takeover",
			Lamport:   math.MaxUint64,
			UpdatedAt: 9999,
		})
		if err != nil {
			t.Fatal(err)
		}
		if _, err := s.Merge([]*Record{attackOwner}); err != nil {
			t.Fatal(err)
		}
		if !s.Has(honestHash) || s.Has(attackOwner.Hash) {
			t.Fatalf("revoked attacker evicted honest owner: honestKept=%v attackKept=%v", s.Has(honestHash), s.Has(attackOwner.Hash))
		}
		if got := s.View().Owner; got == nil || got.OwnerName != "Honest Owner" || got.Lamport != 1 {
			t.Fatalf("View().Owner = %+v, want Honest Owner (lamport 1)", got)
		}
		next, err := s.SetOwner(f, "Honest Owner v2", 2000)
		if err != nil {
			t.Fatalf("honest SetOwner after revoked attack failed: %v", err)
		}
		if got := s.View().Owner; got == nil || got.RecordHash != next.Hash || got.Lamport != 2 || got.OwnerName != "Honest Owner v2" {
			t.Fatalf("View().Owner after honest update = %+v", got)
		}
	})

	t.Run("compromised_member_max_uint64", func(t *testing.T) {
		f, attacker := detID(1), detID(3)
		s, err := FoundWithOwner(nil, f, "founder", "Honest Owner", 1000)
		if err != nil {
			t.Fatal(err)
		}
		honestHash := s.View().Owner.RecordHash
		card, err := MakeCard(attacker, s.MeshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{6}, nonceBytes)), "attacker")
		if err != nil {
			t.Fatal(err)
		}
		admitAtt, err := s.Append(f, TypeAdmit, 1001, Fields{Card: card})
		if err != nil {
			t.Fatal(err)
		}
		// Attacker signed its MaxUint64 owner record before being revoked as compromised.
		attackOwner, err := SignV(EpochShared, attacker, s.MeshID, TypeOwner, 1, []string{admitAtt.Hash}, 1002, Fields{
			OwnerName: "Compromised Takeover",
			Lamport:   math.MaxUint64,
			UpdatedAt: 1002,
		})
		if err != nil {
			t.Fatal(err)
		}
		if _, err := s.Append(f, TypeRevoke, 1003, Fields{Subjects: []string{pub(attacker)}, Compromised: true}); err != nil {
			t.Fatal(err)
		}
		if _, err := s.Merge([]*Record{attackOwner}); err != nil {
			t.Fatal(err)
		}
		if !s.Has(honestHash) || s.Has(attackOwner.Hash) {
			t.Fatalf("compromised attacker evicted honest owner: honestKept=%v attackKept=%v", s.Has(honestHash), s.Has(attackOwner.Hash))
		}
		if got := s.View().Owner; got == nil || got.OwnerName != "Honest Owner" || got.Lamport != 1 {
			t.Fatalf("View().Owner = %+v, want Honest Owner (lamport 1)", got)
		}
		next, err := s.SetOwner(f, "Honest Owner v2", 2000)
		if err != nil {
			t.Fatalf("honest SetOwner after compromised attack failed: %v", err)
		}
		if got := s.View().Owner; got == nil || got.RecordHash != next.Hash || got.Lamport != 2 || got.OwnerName != "Honest Owner v2" {
			t.Fatalf("View().Owner after honest update = %+v", got)
		}
	})
}

func TestOwnerOutOfOrderPoolPromotesWhenAdmitArrives(t *testing.T) {
	f, a := detID(1), detID(2)
	b, found := newSharedMesh(t, f)
	owner1 := b.owner(f, []*Record{found}, "Initial Owner", 1, 1000)
	admitA := b.admit(f, a, "alice", found, owner1)
	ownerA := b.owner(a, []*Record{admitA, owner1}, "Alice Promoted", 2, 2000)

	s := newSharedStoreFor(b.meshID)
	if _, err := s.Merge([]*Record{found, owner1}); err != nil {
		t.Fatal(err)
	}

	// Owner record from alice arrives before admitA -> waits in pool, does not replace owner1.
	if added, err := s.Merge([]*Record{ownerA}); err != nil || len(added) != 0 {
		t.Fatalf("out-of-order owner before admit: added=%d err=%v, want 0, nil", len(added), err)
	}
	if s.Has(ownerA.Hash) {
		t.Fatal("out-of-order owner stored before its signer was admitted")
	}
	if len(s.pool) != 1 {
		t.Fatalf("pool size = %d, want 1", len(s.pool))
	}
	if got := s.View().Owner; got == nil || got.RecordHash != owner1.Hash || got.OwnerName != "Initial Owner" {
		t.Fatalf("View().Owner while pooled = %+v, want Initial Owner", got)
	}

	// Once admitA arrives, ownerA promotes from the pool and becomes the winning singleton.
	if _, err := s.Merge([]*Record{admitA}); err != nil {
		t.Fatal(err)
	}
	if len(s.pool) != 0 {
		t.Fatalf("pool size after admit = %d, want 0", len(s.pool))
	}
	if !s.Has(ownerA.Hash) || s.Has(owner1.Hash) {
		t.Fatalf("after promotion: has(ownerA)=%v has(owner1)=%v, want true, false", s.Has(ownerA.Hash), s.Has(owner1.Hash))
	}
	if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != ownerA.Hash {
		t.Fatalf("kept owners = %d, want only ownerA", len(owners))
	}
	if got := s.View().Owner; got == nil || got.RecordHash != ownerA.Hash || got.OwnerName != "Alice Promoted" || got.Lamport != 2 {
		t.Fatalf("View().Owner after promotion = %+v, want Alice Promoted (lamport 2)", got)
	}
}

type ownerVectorCase struct {
	Name        string    `json:"name"`
	Description string    `json:"description"`
	Arrival     []*Record `json:"arrival"`
	Winner      *Owner    `json:"winner"`
	KeptHashes  []string  `json:"keptHashes"`
}

type ownerValidationVector struct {
	Name        string  `json:"name"`
	Description string  `json:"description"`
	Body        string  `json:"body"`
	Record      *Record `json:"record"`
	Accept      bool    `json:"accept"`
	Owner       *Owner  `json:"owner,omitempty"`
}

type ownerVectorFile struct {
	Description     string                  `json:"description"`
	ProtocolVersion int                     `json:"protocolVersion"`
	Identities      []idVector              `json:"identities"`
	MeshID          string                  `json:"meshId"`
	FoundBody       string                  `json:"foundBody"`
	Found           *Record                 `json:"found"`
	FoundHash       string                  `json:"foundHash"`
	OwnerRecordBody string                  `json:"ownerRecordBody"`
	OwnerRecord     *Record                 `json:"ownerRecord"`
	OwnerRecordHash string                  `json:"ownerRecordHash"`
	Admits          []*Record               `json:"admits"`
	Cases           []ownerVectorCase       `json:"cases"`
	ValidationCases []ownerValidationVector `json:"validationCases"`
}

func buildOwnerVectors(t *testing.T) ownerVectorFile {
	t.Helper()
	f, fv := vectorID("founder", 0x10)
	a, av := vectorID("alice", 0x20)
	b, bv := vectorID("bob", 0x30)
	c, cv := vectorID("carol", 0x40)

	// Verify deterministic NodeID ordering: bob < founder < carol < alice.
	if !(b.NodeID() < f.NodeID() && f.NodeID() < c.NodeID() && c.NodeID() < a.NodeID()) {
		t.Fatalf("unexpected vector NodeID order: bob=%s founder=%s carol=%s alice=%s", b.NodeID(), f.NodeID(), c.NodeID(), a.NodeID())
	}

	foundCard, err := MakeCard(f, foundMesh, foundMesh, ident.B64.EncodeToString(bytes.Repeat([]byte{1}, nonceBytes)), "founder")
	if err != nil {
		t.Fatal(err)
	}
	found, err := SignV(EpochShared, f, foundMesh, TypeFound, 1, nil, 1700000000000, Fields{Card: foundCard})
	if err != nil {
		t.Fatal(err)
	}
	meshID := MeshIDOf(found)

	makeAdmit := func(subject *ident.Identity, name string, nonceByte byte, n uint64, prev []*Record, at int64) *Record {
		card, err := MakeCard(subject, meshID, f.NodeID(), ident.B64.EncodeToString(bytes.Repeat([]byte{nonceByte}, nonceBytes)), name)
		if err != nil {
			t.Fatal(err)
		}
		hs := make([]string, 0, len(prev))
		for _, p := range prev {
			hs = append(hs, p.Hash)
		}
		slices.Sort(hs)
		r, err := SignV(EpochShared, f, meshID, TypeAdmit, n, hs, at, Fields{Card: card})
		if err != nil {
			t.Fatal(err)
		}
		return r
	}

	// Base founder owner record (lamport 1) plus three admitted members (alice, bob, carol).
	baseOwner, err := SignV(EpochShared, f, meshID, TypeOwner, 2, []string{found.Hash}, 1700000001000, Fields{
		OwnerName: "Founder Mesh",
		Lamport:   1,
		UpdatedAt: 1700000001000,
	})
	if err != nil {
		t.Fatal(err)
	}
	admitA := makeAdmit(a, "alice", 2, 3, []*Record{found, baseOwner}, 1700000002000)
	admitB := makeAdmit(b, "bob", 3, 4, []*Record{found, admitA}, 1700000003000)
	admitC := makeAdmit(c, "carol", 4, 5, []*Record{found, admitB}, 1700000004000)
	admits := []*Record{admitA, admitB, admitC}

	signOwner := func(signer *ident.Identity, admit *Record, ownerName string, lamport uint64, updatedAt int64) *Record {
		r, err := SignV(EpochShared, signer, meshID, TypeOwner, 1, []string{admit.Hash}, updatedAt, Fields{
			OwnerName: ownerName,
			Lamport:   lamport,
			UpdatedAt: updatedAt,
		})
		if err != nil {
			t.Fatal(err)
		}
		return r
	}

	makeCase := func(name, desc string, competing ...*Record) ownerVectorCase {
		arrival := append([]*Record{found, baseOwner}, admits...)
		arrival = append(arrival, competing...)
		// Reverse arrival order so vectors also exercise out-of-order merge and singleton compaction.
		slices.Reverse(arrival)
		s := newSharedStoreFor(meshID)
		if _, err := s.Merge(arrival); err != nil {
			t.Fatal(err)
		}
		return ownerVectorCase{
			Name:        name,
			Description: desc,
			Arrival:     arrival,
			Winner:      s.View().Owner,
			KeptHashes:  hashesOf(s),
		}
	}

	// Case 1: Higher lamport wins even with smaller updatedAt and smaller signerNodeId (bob < alice).
	c1Alice := signOwner(a, admitA, "Alice Lower Lamport", 2, 1700000020000)
	c1Bob := signOwner(b, admitB, "Bob Higher Lamport", 3, 1700000010000)

	// Case 2: Equal lamport, higher updatedAt wins even with smaller signerNodeId (bob < alice).
	c2Alice := signOwner(a, admitA, "Alice Older", 5, 1700000010000)
	c2Bob := signOwner(b, admitB, "Bob Newer", 5, 1700000020000)

	// Case 3: Equal lamport & updatedAt, lexicographically greater signerNodeId wins (alice > carol > bob).
	c3Bob := signOwner(b, admitB, "Bob Tie", 7, 1700000030000)
	c3Carol := signOwner(c, admitC, "Carol Tie", 7, 1700000030000)
	c3Alice := signOwner(a, admitA, "Alice Tie Winner", 7, 1700000030000)

	makeAcceptValidation := func(name, desc, ownerName, accountID, avatar string) ownerValidationVector {
		rec, err := SignV(EpochShared, f, meshID, TypeOwner, 2, []string{found.Hash}, 1700000005000, Fields{
			OwnerName: ownerName,
			AccountID: accountID,
			Avatar:    avatar,
			Lamport:   1,
			UpdatedAt: 1700000005000,
		})
		if err != nil {
			t.Fatalf("validation vector %s: %v", name, err)
		}
		s := newSharedStoreFor(meshID)
		if _, err := s.Merge([]*Record{found, rec}); err != nil {
			t.Fatalf("validation vector %s merge: %v", name, err)
		}
		return ownerValidationVector{
			Name:        name,
			Description: desc,
			Body:        string(rec.Body),
			Record:      rec,
			Accept:      true,
			Owner:       s.View().Owner,
		}
	}
	makeRejectValidation := func(name, desc, rawFields string) ownerValidationVector {
		raw := fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1700000005000,%s,"lamport":1,"updatedAt":1700000005000}`,
			meshID, pub(f), found.Hash, rawFields)
		rec := signRawOwnerBody(f, []byte(raw))
		return ownerValidationVector{
			Name:        name,
			Description: desc,
			Body:        raw,
			Record:      rec,
			Accept:      false,
		}
	}

	validationCases := []ownerValidationVector{
		makeAcceptValidation(
			"accept_https_avatar_and_account_id",
			"Accepts optional accountId and safe https:// avatar URL.",
			"Alice Kim",
			"acct_01HZX9A2BC",
			"https://avatars.example.com/u/alice.png",
		),
		makeAcceptValidation(
			"accept_zwj_emoji_avatar_and_google_account_id",
			"Accepts ZWJ emoji avatar sequence and namespaced accountId.",
			"Alice Kim",
			"google:109876543210987654321",
			"🧑‍💻",
		),
		makeAcceptValidation(
			"accept_emoji_avatar_without_account_id",
			"Accepts single emoji avatar with accountId omitted.",
			"Alice Kim",
			"",
			"🦊",
		),
		makeRejectValidation(
			"reject_javascript_avatar",
			"Rejects javascript: URI scheme in avatar.",
			`"ownerName":"Alice Kim","avatar":"javascript:alert(1)"`,
		),
		makeRejectValidation(
			"reject_data_uri_avatar",
			"Rejects data: URI scheme in avatar.",
			`"ownerName":"Alice Kim","avatar":"data:image/svg+xml,<svg onload=alert(1)>"`,
		),
		makeRejectValidation(
			"reject_http_avatar",
			"Rejects plain http:// URL in avatar.",
			`"ownerName":"Alice Kim","avatar":"http://avatars.example.com/u/alice.png"`,
		),
		makeRejectValidation(
			"reject_file_uri_avatar",
			"Rejects file:// URI scheme in avatar.",
			`"ownerName":"Alice Kim","avatar":"file:///etc/passwd"`,
		),
		makeRejectValidation(
			"reject_vbscript_avatar",
			"Rejects vbscript: URI scheme in avatar.",
			`"ownerName":"Alice Kim","avatar":"vbscript:msgbox(1)"`,
		),
		makeRejectValidation(
			"reject_protocol_relative_avatar",
			"Rejects protocol-relative path in avatar.",
			`"ownerName":"Alice Kim","avatar":"//evil.example/a.png"`,
		),
		makeRejectValidation(
			"reject_empty_avatar",
			"Rejects explicit empty string avatar.",
			`"ownerName":"Alice Kim","avatar":""`,
		),
		makeRejectValidation(
			"reject_null_avatar",
			"Rejects explicit null avatar.",
			`"ownerName":"Alice Kim","avatar":null`,
		),
		makeRejectValidation(
			"reject_account_id_with_space",
			"Rejects accountId containing whitespace.",
			`"ownerName":"Alice Kim","accountId":"acct bad"`,
		),
		makeRejectValidation(
			"reject_account_id_with_control",
			"Rejects accountId containing control characters.",
			`"ownerName":"Alice Kim","accountId":"acct\n123"`,
		),
		makeRejectValidation(
			"reject_empty_account_id",
			"Rejects explicit empty string accountId.",
			`"ownerName":"Alice Kim","accountId":""`,
		),
		makeRejectValidation(
			"reject_null_account_id",
			"Rejects explicit null accountId.",
			`"ownerName":"Alice Kim","accountId":null`,
		),
	}

	return ownerVectorFile{
		Description: "Pen 2 (EpochShared, v=2) signed owner record vectors. Generated by Go: go test ./internal/mesh -run TestOwnerVectors -update. " +
			"Verifies v=2 owner record framing, signature digest, (lamport, updatedAt, signerNodeId) tie-breaking, singleton compaction under ADR-0026 shares, and accountId/avatar validation.",
		ProtocolVersion: EpochShared,
		Identities:      []idVector{fv, av, bv, cv},
		MeshID:          meshID,
		FoundBody:       string(found.Body),
		Found:           found,
		FoundHash:       found.Hash,
		OwnerRecordBody: string(baseOwner.Body),
		OwnerRecord:     baseOwner,
		OwnerRecordHash: baseOwner.Hash,
		Admits:          admits,
		Cases: []ownerVectorCase{
			makeCase(
				"higher_lamport",
				"Higher lamport (bob: 3) beats lower lamport (alice: 2) even with smaller updatedAt and smaller signerNodeId.",
				c1Alice, c1Bob,
			),
			makeCase(
				"equal_lamport_higher_updated_at",
				"Equal lamport (5): higher updatedAt (bob: 1700000020000) beats lower updatedAt (alice: 1700000010000) even with smaller signerNodeId.",
				c2Alice, c2Bob,
			),
			makeCase(
				"equal_lamport_and_updated_at_higher_signer_node_id",
				"Equal lamport (7) and equal updatedAt (1700000030000): lexicographically greater signerNodeId (alice > carol > bob) wins.",
				c3Bob, c3Carol, c3Alice,
			),
		},
		ValidationCases: validationCases,
	}
}

func TestOwnerVectors(t *testing.T) {
	got := buildOwnerVectors(t)
	if *update {
		b, err := json.MarshalIndent(got, "", "  ")
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(ownerVectorsPath, append(b, '\n'), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	raw, err := os.ReadFile(ownerVectorsPath)
	if err != nil {
		t.Fatal(err)
	}
	var want ownerVectorFile
	if err := json.Unmarshal(raw, &want); err != nil {
		t.Fatal(err)
	}
	if want.ProtocolVersion != EpochShared {
		t.Fatalf("protocolVersion = %d, want %d", want.ProtocolVersion, EpochShared)
	}
	for _, iv := range want.Identities {
		sSeed, err := hex.DecodeString(iv.SignSeed)
		if err != nil {
			t.Fatalf("identity %s signSeed: %v", iv.Label, err)
		}
		nSeed, err := hex.DecodeString(iv.NoisePriv)
		if err != nil {
			t.Fatalf("identity %s noisePriv: %v", iv.Label, err)
		}
		id, err := ident.FromSeeds(sSeed, nSeed)
		if err != nil {
			t.Fatalf("identity %s FromSeeds: %v", iv.Label, err)
		}
		if pub(id) != iv.SignPub || ident.B64.EncodeToString(id.NoisePub) != iv.NoisePub || id.NodeID() != iv.NodeID {
			t.Fatalf("identity %s mismatch", iv.Label)
		}
	}
	if err := want.Found.Verify(); err != nil || want.Found.B.V != EpochShared ||
		string(want.Found.Body) != want.FoundBody || want.Found.Hash != want.FoundHash || MeshIDOf(want.Found) != want.MeshID {
		t.Fatalf("found vector invalid: %v", err)
	}
	if err := want.OwnerRecord.Verify(); err != nil || want.OwnerRecord.B.V != EpochShared ||
		string(want.OwnerRecord.Body) != want.OwnerRecordBody || want.OwnerRecord.Hash != want.OwnerRecordHash {
		t.Fatalf("ownerRecord vector invalid: %v", err)
	}
	for i, adm := range want.Admits {
		if err := adm.Verify(); err != nil || adm.B.V != EpochShared {
			t.Fatalf("admit[%d] vector invalid: %v", i, err)
		}
	}
	if len(want.Cases) != 3 {
		t.Fatalf("got %d vector cases, want 3", len(want.Cases))
	}
	for _, tc := range want.Cases {
		for i, r := range tc.Arrival {
			if err := r.Verify(); err != nil || r.B.V != EpochShared {
				t.Fatalf("case %s arrival[%d] invalid: %v", tc.Name, i, err)
			}
		}
		rev := slices.Clone(tc.Arrival)
		slices.Reverse(rev)
		for _, order := range [][]*Record{tc.Arrival, rev} {
			s := newSharedStoreFor(want.MeshID)
			if _, err := s.Merge(order); err != nil {
				t.Fatalf("case %s merge failed: %v", tc.Name, err)
			}
			if !reflect.DeepEqual(s.View().Owner, tc.Winner) {
				t.Fatalf("case %s winner = %+v, want %+v", tc.Name, s.View().Owner, tc.Winner)
			}
			if !slices.Equal(hashesOf(s), tc.KeptHashes) {
				t.Fatalf("case %s keptHashes = %v, want %v", tc.Name, hashesOf(s), tc.KeptHashes)
			}
			if owners := ownerRecordsOf(s.Records()); len(owners) != 1 || owners[0].Hash != tc.Winner.RecordHash {
				t.Fatalf("case %s kept %d owners, want 1 (%s)", tc.Name, len(owners), tc.Winner.RecordHash)
			}
		}
	}

	if len(want.ValidationCases) == 0 {
		t.Fatal("owner.json has no validationCases")
	}
	for _, vc := range want.ValidationCases {
		if vc.Record == nil || string(vc.Record.Body) != vc.Body {
			t.Fatalf("validation case %s body mismatch", vc.Name)
		}
		err := vc.Record.Verify()
		if vc.Accept {
			if err != nil {
				t.Fatalf("validation case %s Verify() = %v, want nil", vc.Name, err)
			}
			s := newSharedStoreFor(want.MeshID)
			if _, err := s.Merge([]*Record{want.Found, vc.Record}); err != nil {
				t.Fatalf("validation case %s Merge() = %v", vc.Name, err)
			}
			if !reflect.DeepEqual(s.View().Owner, vc.Owner) {
				t.Fatalf("validation case %s owner = %+v, want %+v", vc.Name, s.View().Owner, vc.Owner)
			}
		} else if err == nil {
			t.Fatalf("validation case %s Verify() = nil, want rejection", vc.Name)
		}
	}

	// Compare semantic fields with freshly generated vectors.
	got.Found, want.Found = nil, nil
	got.OwnerRecord, want.OwnerRecord = nil, nil
	got.Admits, want.Admits = nil, nil
	for i := range got.Cases {
		got.Cases[i].Arrival = nil
	}
	for i := range want.Cases {
		want.Cases[i].Arrival = nil
	}
	for i := range got.ValidationCases {
		got.ValidationCases[i].Record = nil
	}
	for i := range want.ValidationCases {
		want.ValidationCases[i].Record = nil
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatal("owner.json does not match the implementation")
	}
}

func TestOwnerAccountIDAndAvatarValidationAndRoundTrip(t *testing.T) {
	f, peer := detID(1), detID(2)

	validAccountIDs := []string{
		f.NodeID(),
		"acct_01HZX9A2BC",
		"google:109876543210987654321",
		"alice+pen@example.com",
		"550e8400-e29b-41d4-a716-446655440000",
		strings.Repeat("a", MaxOwnerAccountIDLen),
	}
	for _, id := range validAccountIDs {
		if !ValidOwnerAccountID(id) {
			t.Fatalf("ValidOwnerAccountID(%q) = false, want true", id)
		}
	}
	invalidAccountIDs := []string{
		"",
		"   ",
		"acct with space",
		"acct\t123",
		"acct\n123",
		"acct\x00123",
		"acct\x1b[31m",
		"acct\x7f123",
		"acct\u0085123",
		"acct\u202e123",
		"acct\u2028123",
		"acct\u2029123",
		string([]byte{0xff, 0xfe}),
		strings.Repeat("a", MaxOwnerAccountIDLen+1),
	}
	for _, id := range invalidAccountIDs {
		if ValidOwnerAccountID(id) {
			t.Fatalf("ValidOwnerAccountID(%q) = true, want false", id)
		}
	}

	validAvatars := []string{
		"https://example.com/avatar.png",
		"https://avatars.example.com/u/alice.png?v=1",
		"https://example.com/" + strings.Repeat("a", MaxOwnerAvatarLen-len("https://example.com/")),
		"🦊",
		"🧑‍💻",
		"❤️",
		"fox",
		strings.Repeat("a", MaxOwnerAvatarTokenRunes),
	}
	for _, av := range validAvatars {
		if !ValidOwnerAvatar(av) {
			t.Fatalf("ValidOwnerAvatar(%q) = false, want true", av)
		}
	}
	invalidAvatars := []string{
		"",
		"   ",
		"\u00a0\u2003",
		"\u200d",
		"\ufe0f",
		"\u200d\ufe0f",
		"javascript:alert(1)",
		"JAVASCRIPT:alert(1)",
		"data:image/svg+xml,<svg onload=alert(1)>",
		"data:text/html,<script>alert(1)</script>",
		"http://example.com/a.png",
		"file:///etc/passwd",
		"vbscript:msgbox(1)",
		"avatar:fox",
		"//evil.example/a.png",
		"../etc/passwd",
		"https:///nohost",
		"https://:443/nohost",
		"https://user:pass@example.com/a.png",
		"https://example.com/a b.png",
		"https://example.com/a\nb.png",
		"https://example.com/a\x00b.png",
		"https://example.com/a\x7fb.png",
		"https://example.com/a\u202eb.png",
		"https://example.com/a\u2028b.png",
		"https://example.com/a\u2029b.png",
		"fox\u202e",
		string([]byte{0xff, 0xfe}),
		strings.Repeat("a", MaxOwnerAvatarTokenRunes+1),
		"https://example.com/" + strings.Repeat("a", MaxOwnerAvatarLen-len("https://example.com/")+1),
	}
	for _, av := range invalidAvatars {
		if ValidOwnerAvatar(av) {
			t.Fatalf("ValidOwnerAvatar(%q) = true, want false", av)
		}
	}

	// FoundWithOwnerProfile persists, reloads, syncs, and compacts optional AccountID and Avatar.
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s, err := FoundWithOwnerProfile(st, f, "founder", OwnerProfile{
		OwnerName: "Alice Kim",
		AccountID: "acct_alice_001",
		Avatar:    "https://avatars.example.com/alice.png",
	}, 1000)
	if err != nil {
		t.Fatalf("FoundWithOwnerProfile: %v", err)
	}
	if got := s.View().Owner; got == nil || got.OwnerName != "Alice Kim" || got.AccountID != "acct_alice_001" || got.Avatar != "https://avatars.example.com/alice.png" || got.Lamport != 1 {
		t.Fatalf("View().Owner after FoundWithOwnerProfile = %+v", got)
	}

	reloaded, err := Load(st)
	if err != nil {
		t.Fatalf("Load: %v", err)
	}
	if got := reloaded.View().Owner; got == nil || got.AccountID != "acct_alice_001" || got.Avatar != "https://avatars.example.com/alice.png" {
		t.Fatalf("View().Owner after reload = %+v", got)
	}

	// Update via SetOwnerProfile (clears avatar, updates accountId) and verify sync + singleton compaction.
	if _, err := reloaded.SetOwnerProfile(f, OwnerProfile{
		OwnerName: "Alice K.",
		AccountID: "google:10987654321",
	}, 2000); err != nil {
		t.Fatalf("SetOwnerProfile: %v", err)
	}
	if got := reloaded.View().Owner; got == nil || got.OwnerName != "Alice K." || got.AccountID != "google:10987654321" || got.Avatar != "" || got.Lamport != 2 {
		t.Fatalf("View().Owner after SetOwnerProfile = %+v", got)
	}
	if owners := ownerRecordsOf(reloaded.Records()); len(owners) != 1 {
		t.Fatalf("expected singleton compaction to keep 1 owner record, got %d", len(owners))
	}

	// Sync to an admitted peer and verify the peer sees the exact same Owner metadata.
	nonce := ident.B64.EncodeToString(bytes.Repeat([]byte{9}, nonceBytes))
	card, err := MakeCard(peer, reloaded.MeshID, f.NodeID(), nonce, "peer")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := reloaded.Append(f, TypeAdmit, 2001, Fields{Card: card}); err != nil {
		t.Fatal(err)
	}
	peerStore := newSharedStoreFor(reloaded.MeshID)
	syncStores(t, reloaded, peerStore)
	if !reflect.DeepEqual(peerStore.View().Owner, reloaded.View().Owner) {
		t.Fatalf("synced peer Owner = %+v, want %+v", peerStore.View().Owner, reloaded.View().Owner)
	}

	// Reject invalid accountId/avatar in SignV, FoundWithOwnerProfile, SetOwnerProfile, and raw Verify.
	if _, err := FoundWithOwnerProfile(nil, f, "founder", OwnerProfile{OwnerName: "Alice", AccountID: "bad id"}, 1000); err == nil {
		t.Fatal("FoundWithOwnerProfile accepted AccountID with space")
	}
	if _, err := FoundWithOwnerProfile(nil, f, "founder", OwnerProfile{OwnerName: "Alice", Avatar: "bad\navatar"}, 1000); err == nil {
		t.Fatal("FoundWithOwnerProfile accepted Avatar with newline")
	}
	if _, err := reloaded.SetOwnerProfile(f, OwnerProfile{OwnerName: "Alice", AccountID: "bad\x00id"}, 3000); err == nil {
		t.Fatal("SetOwnerProfile accepted AccountID with NUL")
	}
	if _, err := reloaded.SetOwnerProfile(f, OwnerProfile{OwnerName: "Alice", Avatar: "   "}, 3000); err == nil {
		t.Fatal("SetOwnerProfile accepted whitespace-only Avatar")
	}

	b, found := newSharedMesh(t, f)
	for label, raw := range map[string]string{
		"null accountId":  fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","accountId":null,"lamport":1,"updatedAt":1000}`, b.meshID, pub(f), found.Hash),
		"empty accountId": fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","accountId":"","lamport":1,"updatedAt":1000}`, b.meshID, pub(f), found.Hash),
		"null avatar":     fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","avatar":null,"lamport":1,"updatedAt":1000}`, b.meshID, pub(f), found.Hash),
		"empty avatar":    fmt.Sprintf(`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","avatar":"","lamport":1,"updatedAt":1000}`, b.meshID, pub(f), found.Hash),
		"mixed on name":   fmt.Sprintf(`{"v":2,"mesh":%q,"type":"name","by":%q,"n":2,"prev":[%q],"at":1000,"subject":%q,"name":"bob","accountId":"acct_1"}`, b.meshID, pub(f), found.Hash, pub(f)),
	} {
		rec := signRawOwnerBody(f, []byte(raw))
		if err := rec.Verify(); err == nil {
			t.Fatalf("%s: Verify() succeeded, want error", label)
		}
	}

	// Legacy FoundWithOwner omits accountId and avatar from signed JSON body.
	plain, err := FoundWithOwner(nil, f, "founder", "Plain Owner", 1000)
	if err != nil {
		t.Fatal(err)
	}
	owners := ownerRecordsOf(plain.Records())
	if len(owners) != 1 {
		t.Fatalf("expected 1 owner record, got %d", len(owners))
	}
	if bytes.Contains(owners[0].Body, []byte("accountId")) || bytes.Contains(owners[0].Body, []byte("avatar")) {
		t.Fatalf("FoundWithOwner unexpectedly serialized empty optional fields: %s", owners[0].Body)
	}
}

func TestAccountAndOwnerRecordAccountIDCoexistenceAndMixedRejection(t *testing.T) {
	f, loginID := detID(3), detID(4)
	loginKey := LoginKey{
		Kid: login.Kid(loginID.SignPub),
		Pub: ident.B64.EncodeToString(loginID.SignPub),
	}

	// Both account records (with AccountID + Provider) and owner records (with AccountID + Avatar)
	// must validate, merge, and round-trip in the same mesh without tripping "mixes record types".
	s, err := FoundWithOwnerProfile(nil, f, "founder", OwnerProfile{
		OwnerName: "Alice Kim",
		AccountID: "acct_owner_01",
		Avatar:    "https://avatars.example.com/alice.png",
	}, 1000)
	if err != nil {
		t.Fatalf("FoundWithOwnerProfile: %v", err)
	}
	if _, err := s.Append(f, TypeAccount, 2000, Fields{
		Bind: &Account{
			LoginURL:  "https://login.example.com",
			LoginKey:  loginKey,
			Sub:       "google-sub-123",
			AccountID: "acct_bound_01",
			Provider:  "google",
		},
	}); err != nil {
		t.Fatalf("Append account with AccountID: %v", err)
	}
	v := s.View()
	if v.Owner == nil || v.Owner.AccountID != "acct_owner_01" || v.Owner.Avatar != "https://avatars.example.com/alice.png" {
		t.Fatalf("View().Owner = %+v", v.Owner)
	}
	if v.Account == nil || v.Account.AccountID != "acct_bound_01" || v.Account.Provider != "google" || v.Account.Sub != "google-sub-123" {
		t.Fatalf("View().Account = %+v", v.Account)
	}

	// Reject mixed fields across account/owner/other types and explicit null accountId on account records.
	b, found := newSharedMesh(t, f)
	keyJSON := fmt.Sprintf(`{"kid":%q,"pub":%q}`, loginKey.Kid, loginKey.Pub)
	for label, raw := range map[string]string{
		"account with ownerName": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"loginUrl":"https://login.example.com","loginKey":%s,"sub":"sub1","accountId":"acct_1","ownerName":"Alice"}`,
			b.meshID, pub(f), found.Hash, keyJSON),
		"account with avatar": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"loginUrl":"https://login.example.com","loginKey":%s,"sub":"sub1","accountId":"acct_1","avatar":"https://avatars.example.com/a.png"}`,
			b.meshID, pub(f), found.Hash, keyJSON),
		"owner with provider": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","accountId":"acct_1","provider":"google","lamport":1,"updatedAt":1000}`,
			b.meshID, pub(f), found.Hash),
		"owner with sub": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","accountId":"acct_1","sub":"sub1","lamport":1,"updatedAt":1000}`,
			b.meshID, pub(f), found.Hash),
		"account with null accountId": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"loginUrl":"https://login.example.com","loginKey":%s,"sub":"sub1","accountId":null}`,
			b.meshID, pub(f), found.Hash, keyJSON),
		"unbind with null accountId": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"sub":null,"accountId":null}`,
			b.meshID, pub(f), found.Hash),
		"unbind with null provider": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"sub":null,"provider":null}`,
			b.meshID, pub(f), found.Hash),
		"unbind with null loginUrl": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"sub":null,"loginUrl":null}`,
			b.meshID, pub(f), found.Hash),
		"account with null provider": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"account","by":%q,"n":2,"prev":[%q],"at":1000,"loginUrl":"https://login.example.com","loginKey":%s,"sub":"sub1","provider":null}`,
			b.meshID, pub(f), found.Hash, keyJSON),
		"owner with null provider": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"owner","by":%q,"n":2,"prev":[%q],"at":1000,"ownerName":"Alice","provider":null,"lamport":1,"updatedAt":1000}`,
			b.meshID, pub(f), found.Hash),
		"lock with accountId": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"lock","by":%q,"n":2,"prev":[%q],"at":1000,"on":true,"accountId":"acct_1"}`,
			b.meshID, pub(f), found.Hash),
		"lock with null provider": fmt.Sprintf(
			`{"v":2,"mesh":%q,"type":"lock","by":%q,"n":2,"prev":[%q],"at":1000,"on":true,"provider":null}`,
			b.meshID, pub(f), found.Hash),
	} {
		rec := signRawOwnerBody(f, []byte(raw))
		if err := rec.Verify(); err == nil {
			t.Fatalf("%s: Verify() succeeded, want error", label)
		}
	}
}
