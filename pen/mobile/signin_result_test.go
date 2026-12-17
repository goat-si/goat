package mobile

import (
	"crypto/ed25519"
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
)

// The bindings' sign-in result over the shared check (phoneoracle.VerifySignIn): MembersJSON is the JSON array the app
// decodes, each offered member named (its node id when unnamed) and given this build's relays, members without a
// node id or key left out, and null when the token offers no mesh.
func TestSignInResultCarriesOfferedMembersAsJSON(t *testing.T) {
	service := logintest.New()
	service.Start()
	t.Cleanup(service.Close)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	pub := service.Signer().Public().(ed25519.PublicKey)
	tok := &login.Token{
		Assertion: service.Issue("sub-1", "p@example.com", phone.id.SignPub, phone.id.NoisePub, time.Now()),
		Account:   login.Account{AccountID: "acct_1", Sub: "sub-1", Email: "p@example.com", Provider: login.ProviderGoogle},
		LoginKey:  login.Key{Kid: login.Kid(pub), Pub: ident.B64.EncodeToString(pub)},
		Mesh: &login.OfferedMesh{MeshID: "mesh-1", Members: []login.OfferedMember{
			{NodeID: "node-a", NoisePub: "key-a", Name: " Studio "},
			{NodeID: "node-b", NoisePub: "key-b"},
			{NodeID: "", NoisePub: "key-c"},
			{NodeID: "node-d"},
		}},
	}
	client := login.New(service.URL)
	res, err := mobileSignInResult(phone, client, tok)
	if err != nil {
		t.Fatal(err)
	}
	var members []struct {
		NodeID   string   `json:"nodeId"`
		Name     string   `json:"name"`
		NoisePub string   `json:"noisePub"`
		Relays   []string `json:"relays"`
	}
	if err := json.Unmarshal([]byte(res.MembersJSON), &members); err != nil {
		t.Fatalf("MembersJSON %q: %v", res.MembersJSON, err)
	}
	relays := strings.Join(fallbackRelays(), ",")
	if len(members) != 2 || members[0].Name != "Studio" || members[1].Name != "node-b" ||
		members[0].NoisePub != "key-a" || strings.Join(members[0].Relays, ",") != relays || len(members[0].Relays) == 0 {
		t.Fatalf("members %+v", members)
	}
	if res.AccountID != "acct_1" || res.MeshID != "mesh-1" || res.Provider != login.ProviderGoogle || res.AssertionJSON == "" {
		t.Fatalf("result %+v", res)
	}

	tok.Mesh = nil
	if res, err := mobileSignInResult(phone, client, tok); err != nil || res.MembersJSON != "null" {
		t.Fatalf("no mesh: %v %q, want null", err, res.MembersJSON)
	}
	other, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := mobileSignInResult(other, client, tok); err == nil {
		t.Fatal("an assertion bound to another phone was accepted")
	}
}
