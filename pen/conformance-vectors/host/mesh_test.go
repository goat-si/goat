package host

import (
	"bytes"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"math/rand/v2"
	"os"
	"slices"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// meshViewFile is mesh-view.json: a seeded corpus of record sets, each with what Go's mesh package makes of it. Lane
// P1-B's crates/goat2-pen-proto/tests/mesh_view_vectors.rs replays every case and compares bytes.
const meshViewFile = "mesh-view.json"

// meshCaseCount is the number of seeded cases (the blueprint asks for at least 500).
const meshCaseCount = 520

// meshNoEmailCases more follow them, whose account admits are for accounts without an email (mesh.NoEmail).
const meshNoEmailCases = 12

type meshVectorFile struct {
	Description string     `json:"description"`
	Cases       []meshCase `json:"cases"`
}

// meshCase is one record set. Records are wire lines as Go would read them (Record.UnmarshalJSON); batches list the
// arrival order for Store.Merge. View strings are json.Marshal output, compared byte for byte; compute is "store" when
// it equals store.view, which keeps the file small.
type meshCase struct {
	Name    string          `json:"name"`
	Channel string          `json:"channel"`
	MeshID  string          `json:"meshId"`
	Records []string        `json:"records"`
	Verify  []meshVerifyOut `json:"verify"`
	Compute string          `json:"compute"`
	Batches [][]int         `json:"batches"`
	Store   meshStoreOut    `json:"store"`
}

type meshVerifyOut struct {
	Decoded bool `json:"decoded"`
	OK      bool `json:"ok"`
	Opaque  bool `json:"opaque,omitempty"`
}

type meshStoreOut struct {
	Added   [][]string `json:"added"`
	Full    []bool     `json:"full"`
	Shares  bool       `json:"shares"`
	Version int        `json:"version"`
	Records []string   `json:"records"`
	Bare    []string   `json:"bare"`
	View    string     `json:"view"`
}

// meshViewJSON is the comparable form of a view: everything Go exports, in a fixed order.
func meshViewJSON(v *mesh.View) string {
	eff := []string{}
	for _, h := range v.Order {
		if v.Effective[h] {
			eff = append(eff, h)
		}
	}
	out := struct {
		MeshID       string        `json:"meshId"`
		Members      []mesh.Member `json:"members"`
		Revoked      []mesh.Member `json:"revoked"`
		Order        []string      `json:"order"`
		Effective    []string      `json:"effective"`
		Account      *mesh.Account `json:"account"`
		Locked       bool          `json:"locked"`
		ExplicitLock bool          `json:"explicitLock"`
		Owner        *mesh.Owner   `json:"owner"`
	}{v.MeshID, v.SortedMembers(), v.SortedRevoked(), append([]string{}, v.Order...), eff, v.Account, v.Locked, v.ExplicitLock, v.Owner}
	b, err := json.Marshal(out)
	if err != nil {
		panic(err)
	}
	return string(b)
}

// meshGen builds one record set from a seeded generator.
type meshGen struct {
	rng     *rand.Rand
	version int
	meshID  string
	ids     []*ident.Identity
	members []*ident.Identity
	recs    []*mesh.Record
	extra   []string
	counter map[string]uint64
	at      int64
	// email is the email of its account admits.
	email string
}

func meshID32(r *rand.Rand) []byte {
	b := make([]byte, 32)
	for i := range b {
		b[i] = byte(r.UintN(256))
	}
	return b
}

func (g *meshGen) newIdentity() *ident.Identity {
	id, err := ident.FromSeeds(meshID32(g.rng), meshID32(g.rng))
	if err != nil {
		panic(err)
	}
	g.ids = append(g.ids, id)
	return id
}

func (g *meshGen) nonce() string {
	return ident.B64.EncodeToString(meshID32(g.rng)[:16])
}

func pubOf(id *ident.Identity) string { return ident.B64.EncodeToString(id.SignPub) }

var meshNames = []string{"alpha", "beta", "gamma", "delta", "eps-1", "z.node", "a_b", "0lead", "m", "longer-name-0123456789"}

func (g *meshGen) pick(list []*ident.Identity) *ident.Identity { return list[g.rng.IntN(len(list))] }

func (g *meshGen) heads() []string {
	ref := map[string]bool{}
	for _, r := range g.recs {
		for _, p := range r.B.Prev {
			ref[p] = true
		}
	}
	var out []string
	for _, r := range g.recs {
		if !ref[r.Hash] {
			out = append(out, r.Hash)
		}
	}
	slices.Sort(out)
	return slices.Compact(out)
}

// prev picks the parents of the next record: usually the heads, sometimes a random earlier record, rarely a hash no
// record has (the record then waits in the pool).
func (g *meshGen) prev(signer *ident.Identity) []string {
	switch k := g.rng.IntN(10); {
	case k < 6:
		h := g.heads()
		if len(h) > 8 {
			h = h[:8]
		}
		return h
	case k < 9 && len(g.recs) > 0:
		p := []string{g.recs[g.rng.IntN(len(g.recs))].Hash}
		for _, r := range slices.Backward(g.recs) {
			if r.B.By == pubOf(signer) && !slices.Contains(p, r.Hash) {
				p = append(p, r.Hash)
				break
			}
		}
		slices.Sort(p)
		return p
	default:
		return []string{ident.B64.EncodeToString(meshID32(g.rng))}
	}
}

func (g *meshGen) nextN(signer *ident.Identity) uint64 {
	k := pubOf(signer)
	switch g.rng.IntN(12) {
	case 0:
		if g.counter[k] > 0 {
			return g.counter[k] // a fork
		}
	case 1:
		g.counter[k] += 2 // a gap
		return g.counter[k]
	}
	g.counter[k]++
	return g.counter[k]
}

func (g *meshGen) sign(signer *ident.Identity, typ string, f mesh.Fields) *mesh.Record {
	g.at += int64(g.rng.IntN(5000))
	r, err := mesh.SignV(g.version, signer, g.meshID, typ, g.nextN(signer), g.prev(signer), g.at, f)
	if err != nil {
		return nil
	}
	return r
}

func meshRawSign(id *ident.Identity, body []byte) *mesh.Record {
	sum := sha256.Sum256(body)
	msg := append([]byte(state.Proto()+"-mesh/1"), sum[:]...)
	return &mesh.Record{Body: body, Sig: ed25519.Sign(id.SignPriv, msg)}
}

func meshRawCard(id *ident.Identity, body []byte) *mesh.Card {
	sum := sha256.Sum256(body)
	msg := append([]byte(state.Proto()+"-mesh/1 card"), sum[:]...)
	return &mesh.Card{Body: body, Sig: ed25519.Sign(id.SignPriv, msg)}
}

var meshLoginURLs = []string{
	"https://login.example", "https://login.example/", "http://127.0.0.1:8080", "http://localhost/", "http://LOCALHOST",
	"http://[::1]:9", "http://10.0.0.1", "https://login.example/path", "https://login.example?x=1", "https://login.example/#",
	"https://login.example/#frag", "https://u@login.example", "ftp://login.example", "https://", "https://a b",
	"https://localhost:1:2", "https://[::1]:x", "https://h/%zz", "HTTPS://Login.Example:443", "http://127.1.2.3",
	"http://[::ffff:127.0.0.1]/", "https://[1.2.3.4]/", "http://localhoſt", "https:opaque", "//login.example",
}

var meshAvatars = []string{
	"https://img.example/a.png", "\U0001F410", "\u200d\ufe0f", "a:b", "javascript:alert(1)", "https://u@h/x",
	"https://", "ab\u00a0c", "\U0001F468\u200d\U0001F469", "x\u200b", "https://h/ space", "tok_en",
}

var meshAddrs = []string{
	"100.64.1.2:47021", "[fd7a:115c:a1e0::1]:47021", "[FD7A::1]:1", "1.2.3.4:0", "[::ffff:1.2.3.4]:80", "1.2.3.4:080",
	"[fe80::1%en0]:80", "[::]:65535", "0.0.0.0:1", "[2001:db8:0:0:1:0:0:1]:5", "[2001:db8::1:0:0:1]:5", "1.2.3.4:65536",
}

var meshOwnerNames = []string{"Jun", "  ", "a\u200bb", "\u00e9l\u00e8ve", strings.Repeat("x", 64), strings.Repeat("y", 65), "line\u2028sep", "tab\there"}

// step signs one more record of a random kind.
func (g *meshGen) step() {
	signer := g.pick(g.members)
	var r *mesh.Record
	switch k := g.rng.IntN(100); {
	case k < 28:
		var sub *ident.Identity
		if g.rng.IntN(6) == 0 {
			sub = g.pick(g.ids)
		} else {
			sub = g.newIdentity()
		}
		nonce := g.nonce()
		card, err := mesh.MakeCard(sub, g.meshID, signer.NodeID(), nonce, meshNames[g.rng.IntN(len(meshNames))])
		if err != nil {
			return
		}
		f := mesh.Fields{Card: card}
		if g.rng.IntN(5) == 0 {
			f.Via, f.Email, f.Assertion = mesh.ViaGoogle, g.email, ident.B64.EncodeToString(meshID32(g.rng))
		}
		r = g.sign(signer, mesh.TypeAdmit, f)
		if r != nil {
			g.members = append(g.members, sub)
		}
	case k < 40:
		var subs []string
		for range 1 + g.rng.IntN(3) {
			s := pubOf(g.pick(g.ids))
			if !slices.Contains(subs, s) {
				subs = append(subs, s)
			}
		}
		r = g.sign(signer, mesh.TypeRevoke, mesh.Fields{Subjects: subs, Compromised: g.rng.IntN(3) == 0})
	case k < 50:
		r = g.sign(signer, mesh.TypeName, mesh.Fields{Subject: pubOf(g.pick(g.ids)), Name: meshNames[g.rng.IntN(len(meshNames))]})
	case k < 57:
		var keys []string
		for i := range g.rng.IntN(3) {
			keys = append(keys, fmt.Sprintf("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI%d host%d", g.rng.IntN(1000), i))
		}
		f := mesh.Fields{Keys: keys}
		if g.rng.IntN(2) == 0 {
			f.User = "jun"
		}
		r = g.sign(signer, mesh.TypeHostKeys, f)
	case k < 64:
		var addrs []string
		for range g.rng.IntN(3) {
			addrs = append(addrs, fmt.Sprintf("100.64.%d.%d:%d", g.rng.IntN(256), g.rng.IntN(256), 1+g.rng.IntN(65535)))
		}
		r = g.sign(signer, mesh.TypeAddrs, mesh.Fields{Addrs: slices.Compact(addrs)})
	case k < 74:
		var bind *mesh.Account
		if g.rng.IntN(3) > 0 {
			pub := meshID32(g.rng)
			bind = &mesh.Account{LoginURL: "https://login.example", LoginKey: mesh.LoginKey{Kid: login.Kid(pub), Pub: ident.B64.EncodeToString(pub)},
				Sub: fmt.Sprintf("sub-%d", g.rng.IntN(5))}
			if g.rng.IntN(2) == 0 {
				bind.AccountID, bind.Provider = "acct-1", login.ProviderGoogle
			}
		}
		r = g.sign(signer, mesh.TypeAccount, mesh.Fields{Bind: bind})
	case k < 86:
		r = g.sign(signer, mesh.TypeLock, mesh.Fields{On: g.rng.IntN(2) == 0})
	case k < 94 && g.version == mesh.EpochShared:
		f := mesh.Fields{OwnerName: "Owner " + meshNames[g.rng.IntN(len(meshNames))], Lamport: uint64(1 + g.rng.IntN(4)), UpdatedAt: int64(g.rng.IntN(3))}
		if g.rng.IntN(3) == 0 {
			f.AccountID, f.Avatar = "acct-1", "\U0001F410"
		}
		r = g.sign(signer, mesh.TypeOwner, f)
	default:
		g.extra = append(g.extra, g.crafted(signer))
		return
	}
	if r != nil {
		g.recs = append(g.recs, r)
	}
}

func wireOf(r *mesh.Record) string {
	b, err := json.Marshal(r)
	if err != nil {
		panic(err)
	}
	return string(b)
}

// head is the common start of a hand-made body.
func (g *meshGen) head(signer *ident.Identity, typ string) string {
	g.at++
	prev, _ := json.Marshal(g.prev(signer))
	return fmt.Sprintf(`{"v":%d,"mesh":"%s","type":"%s","by":"%s","n":%d,"prev":%s,"at":%d`, g.version, g.meshID, typ, pubOf(signer), g.nextN(signer), prev, g.at)
}

// crafted is a hand-made, raw-signed record: Go decides whether it verifies and what it does.
func (g *meshGen) crafted(signer *ident.Identity) string {
	h := func(typ string) string { return g.head(signer, typ) }
	pick := func(list []string) string { return list[g.rng.IntN(len(list))] }
	q := func(s string) string { b, _ := json.Marshal(s); return string(b) }
	var body string
	switch g.rng.IntN(36) {
	case 0:
		body = h("future") + `,"x":1}`
	case 1:
		body = h("name") + `,"subject":"` + pubOf(signer) + `","name":"alpha","extra":true}`
	case 2:
		body = strings.Replace(h("name"), `"type"`, `"Type"`, 1) + `,"subject":"` + pubOf(signer) + `","name":"alpha"}`
	case 3:
		body = h("name") + `,"subject":"` + pubOf(signer) + `","name":"alpha","name":"beta"}`
	case 4:
		body = strings.Replace(h("lock"), `"v":`, `"v":1.0,"w":`, 1) + `,"on":true}`
	case 5:
		body = h("lock") + `,"on":"yes"}`
	case 6:
		body = h("name") + `,"subject":"` + pubOf(signer) + `","name":"al\u00e9"}`
	case 7:
		body = h("name") + `,"subject":"` + pubOf(signer) + "\",\"name\":\"\\u0061lpha\"}"
	case 8:
		body = h("name") + `,"\u017fubject":"` + pubOf(signer) + `","name":"alpha"}`
	case 9:
		// The signer key spelled with different trailing bits: the same key bytes, another member string.
		k := pubOf(signer)
		alt := k[:42] + string(rune(k[42]^1))
		body = strings.Replace(h("lock"), k, alt, 1) + `,"on":false}`
	case 10:
		body = h("lock") + "  ,\n\"on\" : false }"
	case 11:
		body = h("account") + `,"sub":null,"loginUrl":"https://login.example"}`
	case 12:
		pub := meshID32(g.rng)
		body = h("account") + `,"loginUrl":` + q(pick(meshLoginURLs)) + `,"loginKey":{"kid":"` + login.Kid(pub) + `","pub":"` +
			ident.B64.EncodeToString(pub) + `"},"sub":"s"}`
	case 13:
		if g.version != mesh.EpochShared {
			body = h("owner") + `,"ownerName":"x","lamport":1,"updatedAt":1}`
		} else {
			body = h("owner") + `,"ownerName":` + q(pick(meshOwnerNames)) + `,"lamport":2,"updatedAt":5}`
		}
	case 14:
		body = h("owner") + `,"ownerName":"ok","avatar":` + q(pick(meshAvatars)) + `,"lamport":3,"updatedAt":1}`
	case 15:
		body = h("owner") + ",\"ownerName\":\"\\ud800x\",\"lamport\":1,\"updatedAt\":0}"
	case 16:
		body = h("addrs") + `,"addrs":[` + q(pick(meshAddrs)) + `]}`
	case 17:
		body = h("hostkeys") + `,"keys":["ssh-ed25519\u3000AAAA","ecdsa-x\u00a0y"]}`
	case 18:
		body = h("hostkeys") + `,"user":"Root"}`
	case 19:
		body = strings.Replace(h("lock"), `"prev":`, `"prev":null,"x":`, 1) + `,"on":true}`
	case 20:
		body = h("admit") + `,"card":"str"}`
	case 21:
		// A card with an unknown member: Go ignores it inside the card.
		sub := g.newIdentity()
		cb := fmt.Sprintf(`{"v":1,"mesh":"%s","inviter":"%s","nonce":"%s","nodeId":"%s","signPub":"%s","noisePub":"%s","name":"carded","x":[1]}`,
			g.meshID, signer.NodeID(), g.nonce(), sub.NodeID(), pubOf(sub), ident.B64.EncodeToString(sub.NoisePub))
		card, _ := json.Marshal(meshRawCard(sub, []byte(cb)))
		body = h("admit") + `,"card":` + string(card) + "}"
		g.members = append(g.members, sub)
	case 22:
		sub := g.newIdentity()
		cb := fmt.Sprintf(`{"v":1,"mesh":"%s","inviter":"%s","nonce":"%s","NodeId":"%s","signPub":"%s","noisePub":"%s","name":"carded"}`,
			g.meshID, signer.NodeID(), g.nonce(), sub.NodeID(), pubOf(sub), ident.B64.EncodeToString(sub.NoisePub))
		card, _ := json.Marshal(meshRawCard(sub, []byte(cb)))
		body = h("admit") + `,"card":` + string(card) + "}"
	case 23:
		body = h("lock") + `,"on":true}}`
	case 24:
		body = h("lock") + `,"on":true,"n":-0}`
	case 25:
		body = strings.Replace(h("lock"), `"n":`, `"n":18446744073709551616,"m":`, 1) + `,"on":true}`
	case 26:
		body = h("name") + `,"subject":"` + pubOf(signer) + "\",\"name\":\"a\xffb\"}"
	case 27:
		body = h("admit") + `,"card":null,"via":"google"}`
	case 28:
		body = h("revoke") + `,"subjects":[],"compromised":false}`
	case 29:
		body = h("revoke") + `,"subjects":["` + pubOf(signer) + `"],"compromised":null}`
	case 30:
		body = h("lock") + `,"on":true,"addrs":null}`
	case 31:
		body = h("lock") + `,"ON":true}`
	case 32:
		w := fmt.Sprintf(`{"body":"%s","sig":"%s","x":1}`, ident.B64.EncodeToString([]byte(h("lock")+`,"on":true}`)), ident.B64.EncodeToString(make([]byte, 64)))
		return w
	case 33:
		// Padding is not base64url without padding: the key does not decode.
		k := pubOf(signer)
		body = strings.Replace(h("lock"), k, k+"=", 1) + `,"on":false}`
	case 34:
		// Go's decoder skips line breaks inside a key: the same key bytes, another member string.
		k := pubOf(signer)
		body = strings.Replace(h("lock"), k, k[:20]+"\\n"+k[20:], 1) + `,"on":false}`
	default:
		r := meshRawSign(signer, []byte(h("lock")+`,"on":true}`))
		return fmt.Sprintf(`{"Body":"%s","sig":"%s"}`, ident.B64.EncodeToString(r.Body), ident.B64.EncodeToString(r.Sig))
	}
	r := meshRawSign(signer, []byte(body))
	if g.rng.IntN(25) == 0 {
		r.Sig[0] ^= 1
	}
	return wireOf(r)
}

// buildMeshCase makes case i from its own seed.
func buildMeshCase(i int) meshCase {
	g := &meshGen{rng: rand.New(rand.NewPCG(0x9e3779b97f4a7c15, uint64(i))), counter: map[string]uint64{}, at: 1_700_000_000_000, email: "who@example.com"}
	if i >= meshCaseCount {
		g.email = mesh.NoEmail
	}
	channel := "release"
	if i%9 == 4 {
		channel = "dev"
	}
	old := state.Channel
	if channel == "dev" {
		state.Channel = "dev"
	}
	defer func() { state.Channel = old }()
	g.version = 1
	if i%2 == 1 {
		g.version = mesh.EpochShared
	}
	founder := g.newIdentity()
	card, err := mesh.MakeCard(founder, "-", "-", g.nonce(), "founder")
	if err != nil {
		panic(err)
	}
	found, err := mesh.SignV(g.version, founder, "-", mesh.TypeFound, 1, nil, g.at, mesh.Fields{Card: card})
	if err != nil {
		panic(err)
	}
	g.meshID = mesh.MeshIDOf(found)
	g.recs = []*mesh.Record{found}
	g.members = []*ident.Identity{founder}
	g.counter[pubOf(founder)] = 1
	steps := 1 + g.rng.IntN(8)
	if i%181 == 13 {
		steps = 160 // past one lineage's ordinary share (144) in a shared mesh
	}
	for range steps {
		g.step()
	}
	// withheld records arrive in their own batch after the others.
	var withheld []string
	switch {
	case i%25 == 7:
		// Pool eviction: a new member's 20 records wait for an admit that comes last (16 per signer are kept).
		founder := g.members[0]
		newm := g.newIdentity()
		card, err := mesh.MakeCard(newm, g.meshID, founder.NodeID(), g.nonce(), "pooled")
		if err != nil {
			panic(err)
		}
		g.at += 10
		admit, err := mesh.SignV(g.version, founder, g.meshID, mesh.TypeAdmit, g.nextN(founder), g.heads(), g.at, mesh.Fields{Card: card})
		if err == nil {
			for k := range 20 {
				r, err := mesh.SignV(g.version, newm, g.meshID, mesh.TypeName, uint64(k+1), []string{admit.Hash}, g.at+int64(k+1),
					mesh.Fields{Subject: pubOf(newm), Name: "pooled"})
				if err == nil {
					g.recs = append(g.recs, r)
				}
			}
			withheld = append(withheld, wireOf(admit))
		}
	case i%60 == 31:
		// More lock records than one lineage's lock share (16), then every record sent again freshly decoded.
		for range 17 {
			if r := g.sign(g.members[0], mesh.TypeLock, mesh.Fields{On: g.rng.IntN(2) == 0}); r != nil {
				g.recs = append(g.recs, r)
			}
		}
	}
	var wires []string
	for _, r := range g.recs {
		wires = append(wires, wireOf(r))
	}
	wires = append(wires, g.extra...)
	if g.rng.IntN(8) == 0 {
		// A record of another mesh: dropped as foreign.
		other := g.newIdentity()
		oc, _ := mesh.MakeCard(other, "-", "-", g.nonce(), "other")
		of, _ := mesh.SignV(g.version, other, "-", mesh.TypeFound, 1, nil, g.at, mesh.Fields{Card: oc})
		wires = append(wires, wireOf(of))
	}
	g.rng.Shuffle(len(wires), func(a, b int) { wires[a], wires[b] = wires[b], wires[a] })
	main := len(wires)
	wires = append(wires, withheld...)
	c := meshCase{Name: fmt.Sprintf("seed-%03d-v%d-%s", i, g.version, channel), Channel: channel, MeshID: g.meshID, Records: wires}
	var verified []*mesh.Record
	var decoded []int
	recs := make([]*mesh.Record, len(wires))
	for j, w := range wires {
		var r mesh.Record
		if err := json.Unmarshal([]byte(w), &r); err != nil {
			c.Verify = append(c.Verify, meshVerifyOut{})
			continue
		}
		decoded = append(decoded, j)
		recs[j] = &r
		probe := &mesh.Record{Body: r.Body, Sig: r.Sig}
		if err := probe.Verify(); err != nil {
			c.Verify = append(c.Verify, meshVerifyOut{Decoded: true})
			continue
		}
		verified = append(verified, probe)
		c.Verify = append(c.Verify, meshVerifyOut{Decoded: true, OK: true, Opaque: probe.Opaque})
	}
	c.Compute = meshViewJSON(mesh.Compute(g.meshID, verified))
	var first, last []int
	for _, j := range decoded {
		if j < main {
			first = append(first, j)
		} else {
			last = append(last, j)
		}
	}
	cut1, cut2 := 0, 0
	if len(first) > 2 {
		cut1 = g.rng.IntN(len(first))
		cut2 = cut1 + g.rng.IntN(len(first)-cut1+1)
	}
	for _, part := range [][]int{first[:cut1], first[cut1:cut2], first[cut2:], last} {
		if len(part) > 0 {
			c.Batches = append(c.Batches, append([]int{}, part...))
		}
	}
	// A replay: records sent again, freshly decoded (a peer resending its set), some twice in one batch.
	if len(decoded) > 0 {
		var replay []int
		if i%60 == 31 {
			replay = append(replay, decoded...)
		}
		for range 1 + g.rng.IntN(len(decoded)) {
			replay = append(replay, decoded[g.rng.IntN(len(decoded))])
		}
		c.Batches = append(c.Batches, replay)
	}
	s := mesh.NewStore(nil, g.meshID)
	for _, b := range c.Batches {
		var in []*mesh.Record
		for _, j := range b {
			in = append(in, &mesh.Record{Body: recs[j].Body, Sig: recs[j].Sig})
		}
		added, err := s.Merge(in)
		hs := []string{}
		for _, r := range added {
			hs = append(hs, r.Hash)
		}
		c.Store.Added = append(c.Store.Added, hs)
		c.Store.Full = append(c.Store.Full, err != nil)
	}
	c.Store.Shares = s.Shared()
	for _, r := range s.Records() {
		c.Store.Records = append(c.Store.Records, r.Hash)
		if r.B.Type == mesh.TypeFound {
			c.Store.Version = r.B.V
		}
	}
	if c.Store.Records == nil {
		c.Store.Records = []string{}
	}
	c.Store.Bare = s.Bare()
	c.Store.View = meshViewJSON(s.View())
	if c.Compute == c.Store.View {
		c.Compute = "store"
	}
	return c
}

func buildMeshVectors() meshVectorFile {
	f := meshVectorFile{Description: "Seeded mesh record sets (Pen host P1-B). Each case: wire records as Go reads them, " +
		"Go's Verify per record, Go's Compute over the verified ones in list order, and Go's Store.Merge over the batches. " +
		"Written by: cd pen && go test ./conformance-vectors/host -run TestMeshViewVectors -update-host-vectors"}
	for i := range meshCaseCount + meshNoEmailCases {
		f.Cases = append(f.Cases, buildMeshCase(i))
	}
	return f
}

// TestMeshViewVectors writes mesh-view.json with -update-host-vectors and otherwise checks that the file is exactly
// what Go's mesh package produces now.
func TestMeshViewVectors(t *testing.T) {
	b, err := json.MarshalIndent(buildMeshVectors(), "", " ")
	if err != nil {
		t.Fatal(err)
	}
	b = append(b, '\n')
	if *updateHostVectors {
		if err := os.WriteFile(meshViewFile, b, 0o644); err != nil {
			t.Fatal(err)
		}
	}
	disk, err := os.ReadFile(meshViewFile)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(disk, b) {
		t.Fatalf("%s is not what Go writes now; run with -update-host-vectors", meshViewFile)
	}
}

// TestMeshViewCoverage keeps the corpus honest: enough cases, both epochs and channels, and every outcome the Rust
// port must match (opaque, refused, forked, pooled, compromised, locked, bound, owned).
func TestMeshViewCoverage(t *testing.T) {
	f := buildMeshVectors()
	if len(f.Cases) < 500 {
		t.Fatalf("%d cases, want at least 500", len(f.Cases))
	}
	var opaque, refused, undecoded, shared, dev, bound, locked, owned, revoked, bare, noEmail int
	for _, c := range f.Cases {
		for _, v := range c.Verify {
			switch {
			case !v.Decoded:
				undecoded++
			case !v.OK:
				refused++
			case v.Opaque:
				opaque++
			}
		}
		if c.Store.Shares {
			shared++
		}
		if c.Channel == "dev" {
			dev++
		}
		if len(c.Store.Bare) > 0 {
			bare++
		}
		for _, s := range []string{c.Store.View, c.Compute} {
			if s == "store" {
				continue
			}
			bound += strings.Count(s, `"account":{`)
			locked += strings.Count(s, `"explicitLock":true`)
			owned += strings.Count(s, `"owner":{`)
			noEmail += strings.Count(s, `"via":"google"`) - strings.Count(s, `"email":"who@example.com"`)
			if strings.Contains(s, `"email":"-"`) {
				t.Errorf("%s: a view shows the placeholder of an account without an email", c.Name)
			}
			if !strings.Contains(s, `"revoked":[]`) {
				revoked++
			}
		}
	}
	for name, n := range map[string]int{"opaque": opaque, "refused": refused, "undecoded": undecoded, "shared": shared, "dev": dev,
		"bound": bound, "locked": locked, "owned": owned, "revoked": revoked, "bare": bare, "noEmail": noEmail} {
		if n == 0 {
			t.Errorf("no case covers %s", name)
		}
		t.Logf("%s: %d", name, n)
	}
}
