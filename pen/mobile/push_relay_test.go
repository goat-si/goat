package mobile

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

// The phone's canonical signing strings and the relay's must stay byte-identical.
func TestPushCanonicalMessagesMatchRelay(t *testing.T) {
	for _, c := range []struct{ dev, acct, plat, tok, env string }{
		{"dev-1", "acct_1", PushPlatformIOS, "abcdef0123", PushEnvProduction},
		{"d.2_x", "a:b-c", PushPlatformAndroid, "fcm:tok-en_1", PushEnvSandbox},
	} {
		for _, ts := range []int64{1, 1767225600123} {
			if !bytes.Equal(PushRegisterMessage(c.dev, c.acct, c.plat, c.tok, c.env, ts),
				relayserver.PushRegisterMessage(c.dev, c.acct, c.plat, c.tok, c.env, ts)) {
				t.Fatalf("register message differs for %+v", c)
			}
			if !bytes.Equal(PushUnregisterMessage(c.dev, c.acct, ts), relayserver.PushUnregisterMessage(c.dev, c.acct, ts)) {
				t.Fatalf("unregister message differs for %+v", c)
			}
		}
	}
}

type e2eProvider struct{ sent chan relayserver.PushMessage }

func (p *e2eProvider) Send(_ context.Context, _ relayserver.PushTarget, m relayserver.PushMessage) (relayserver.PushOutcome, error) {
	p.sent <- m
	return relayserver.PushDelivered, nil
}

// TestPushClientRelayEndToEnd drives the real mobile client against a real relay: register with
// and without an entitlement, ring the doorbell as the account's host, then unregister.
func TestPushClientRelayEndToEnd(t *testing.T) {
	entPub, entPriv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	prov := &e2eProvider{sent: make(chan relayserver.PushMessage, 16)}
	push, err := relayserver.NewPushService(relayserver.PushConfig{
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: prov},
	})
	if err != nil {
		t.Fatal(err)
	}
	rs := relayserver.New(relayserver.DefaultLimits())
	rs.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": entPub}}
	rs.RequireEntitlement = true
	rs.Push = push
	srv := httptest.NewServer(rs)
	defer func() {
		srv.Close()
		rs.Close()
		push.Close()
	}()

	const acct, dev, tok = "acct_e2e", "phone-1", "0011223344556677889900aabbccddeeff00112233445566778899aabbccddee"
	sign := func(nodeID string, scopes ...string) string {
		s, err := relayserver.SignEntitlement(entPriv, "k1", relayserver.Entitlement{AccountID: acct, Tier: "pro", RelayAllowed: true,
			NodeID: nodeID, Scopes: scopes, ExpiresAt: time.Now().Add(time.Hour).Unix()})
		if err != nil {
			t.Fatal(err)
		}
		return s
	}
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := RegisterPushDevice(phone, srv.URL, acct, dev, PushPlatformIOS, tok, "", 5000); err == nil ||
		!strings.Contains(err.Error(), "401") {
		t.Fatalf("register without entitlement: %v", err)
	}
	phoneEnt := sign(phone.id.NodeID(), "client", "control")
	res, err := RegisterPushDeviceWithEntitlement(phone, srv.URL, acct, dev, PushPlatformIOS, tok, PushEnvSandbox, phoneEnt, 5000)
	if err != nil || !res.Registered || res.StatusCode != 200 || res.RegisteredAtMs == 0 {
		t.Fatalf("register: %+v %v", res, err)
	}
	// Another phone of the same account cannot take this device id over.
	other, _ := NewIdentity()
	if _, err := RegisterPushDeviceWithEntitlement(other, srv.URL, acct, dev, PushPlatformIOS, tok, "", sign("", "client"), 5000); err == nil ||
		!strings.Contains(err.Error(), "403") {
		t.Fatalf("hijack: %v", err)
	}

	host, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	q := relayserver.PushNotifyRequest{AccountID: acct, EventID: "evt_7f3a", Kind: relayserver.PushKindNeedsYou, TsMs: time.Now().UnixMilli(),
		PubKey: ident.B64.EncodeToString(host.SignPub)}
	q.Signature = ident.B64.EncodeToString(ed25519.Sign(host.SignPriv,
		relayserver.PushNotifyMessage(q.AccountID, q.EventID, q.Kind, nil, nil, nil, q.TsMs)))
	body, _ := json.Marshal(q)
	req, _ := http.NewRequest(http.MethodPost, srv.URL+"/v1/push/notify", bytes.NewReader(body))
	req.Header.Set("Authorization", "Bearer "+sign(host.NodeID(), "uplink"))
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusAccepted {
		t.Fatalf("notify: %d", resp.StatusCode)
	}
	select {
	case m := <-prov.sent:
		if m.Title != "GOAT" || m.Body != "Needs your attention" || m.EventID != "evt_7f3a" {
			t.Fatalf("sent %+v", m)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("no push delivered")
	}

	if err := UnregisterPushDeviceWithEntitlement(other, srv.URL, acct, dev, sign("", "client"), 5000); err == nil ||
		!strings.Contains(err.Error(), "403") {
		t.Fatalf("foreign unregister: %v", err)
	}
	if err := UnregisterPushDeviceWithEntitlement(phone, srv.URL, acct, dev, phoneEnt, 5000); err != nil {
		t.Fatalf("unregister: %v", err)
	}
	// Already gone: 404 counts as success.
	if err := UnregisterPushDeviceWithEntitlement(phone, srv.URL, acct, dev, phoneEnt, 5000); err != nil {
		t.Fatalf("second unregister: %v", err)
	}
	if st := push.Stats(); st.Registered != 0 || st.Delivered != 1 {
		t.Fatalf("stats %+v", st)
	}
}
