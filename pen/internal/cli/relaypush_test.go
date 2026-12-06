package cli

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/rsa"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

func envMap(m map[string]string) func(string) string { return func(k string) string { return m[k] } }

// ephemeralPushKeys writes an in-memory-generated APNs .p8 and FCM service account file.
func ephemeralPushKeys(t *testing.T) (p8, fcm string) {
	t.Helper()
	dir := t.TempDir()
	ec, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	der, err := x509.MarshalPKCS8PrivateKey(ec)
	if err != nil {
		t.Fatal(err)
	}
	p8 = filepath.Join(dir, "AuthKey.p8")
	if err := os.WriteFile(p8, pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der}), 0o600); err != nil {
		t.Fatal(err)
	}
	rk, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	rder, err := x509.MarshalPKCS8PrivateKey(rk)
	if err != nil {
		t.Fatal(err)
	}
	sa, _ := json.Marshal(map[string]string{"type": "service_account", "project_id": "goat-test", "private_key_id": "kid1",
		"private_key":  string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: rder})),
		"client_email": "relay@goat-test.iam.gserviceaccount.com", "token_uri": "https://oauth2.googleapis.com/token"})
	fcm = filepath.Join(dir, "sa.json")
	if err := os.WriteFile(fcm, sa, 0o600); err != nil {
		t.Fatal(err)
	}
	return p8, fcm
}

func TestPushFromEnv(t *testing.T) {
	p8, fcm := ephemeralPushKeys(t)
	// Nothing set: push is off and the relay serves no push routes.
	if ps, err := pushFromEnv(envMap(nil), nil); ps != nil || err != nil {
		t.Fatalf("unset: %v %v", ps, err)
	}
	for name, env := range map[string]map[string]string{
		"partial apns":     {envAPNsKeyPath: p8, envAPNsKeyID: "ABC123DEFG"},
		"missing p8":       {envAPNsKeyPath: filepath.Join(t.TempDir(), "nope.p8"), envAPNsKeyID: "ABC123DEFG", envAPNsTeamID: "TEAM123456", envAPNsTopic: "si.goat.goat2.mobile"},
		"p8 not a key":     {envAPNsKeyPath: fcm, envAPNsKeyID: "ABC123DEFG", envAPNsTeamID: "TEAM123456", envAPNsTopic: "si.goat.goat2.mobile"},
		"project no creds": {envFCMProjectID: "goat-test"},
		"bad creds":        {envFCMCredsPath: p8},
		"no store":         {envFCMCredsPath: fcm},
	} {
		ps, err := pushFromEnv(envMap(env), nil)
		if err == nil {
			ps.Close()
			t.Errorf("%s: accepted", name)
			continue
		}
		if strings.Contains(err.Error(), "BEGIN") || strings.Contains(err.Error(), "TEAM123456") {
			t.Errorf("%s: error echoes a value", name)
		}
	}
	var log bytes.Buffer
	ps, err := pushFromEnv(envMap(map[string]string{envAPNsKeyPath: p8, envAPNsKeyID: "ABC123DEFG", envAPNsTeamID: "TEAM123456",
		envAPNsTopic: "si.goat.goat2.mobile", envFCMCredsPath: fcm, envPushStorePath: filepath.Join(t.TempDir(), "p.json")}), &log)
	if err != nil || ps == nil {
		t.Fatalf("full config: %v", err)
	}
	defer ps.Close()
	if !ps.Enabled(relayserver.PushPlatformIOS) || !ps.Enabled(relayserver.PushPlatformAndroid) {
		t.Fatal("providers not enabled")
	}
	if got := log.String(); !strings.Contains(got, "push on (apns=true fcm=true persistent=true)") || strings.Contains(got, "TEAM123456") {
		t.Fatalf("startup log %q", got)
	}
	// Store only: registrations persist, delivery off.
	store := filepath.Join(t.TempDir(), "push.json")
	ps2, err := pushFromEnv(envMap(map[string]string{envPushStorePath: store}), nil)
	if err != nil || ps2 == nil || ps2.Enabled(relayserver.PushPlatformIOS) {
		t.Fatalf("store only: %v", err)
	}
	ps2.Close()
	if _, err := os.Stat(store); err != nil {
		t.Fatalf("store not written: %v", err)
	}
}
