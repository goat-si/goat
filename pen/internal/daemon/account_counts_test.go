package daemon

import (
	"encoding/base64"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

func TestEarlyAccessCountsPreserveUnknownAndZero(t *testing.T) {
	token := func(payload string) string {
		return "header." + base64.RawURLEncoding.EncodeToString([]byte(payload)) + ".sig"
	}
	unknown := decodeEntitlementEarlyAccess(token(`{"tier":"free","relayAllowed":true}`))
	if unknown.HostsUsed != nil {
		t.Fatalf("unknown hosts = %v", unknown.HostsUsed)
	}
	data, err := json.Marshal(unknown)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(data), "hostsUsed") {
		t.Fatalf("unknown count serialized: %s", data)
	}
	zero := decodeEntitlementEarlyAccess(token(`{"tier":"free","relayAllowed":true,"hostsUsed":0}`))
	if zero.HostsUsed == nil || *zero.HostsUsed != 0 {
		t.Fatalf("explicit zero lost: %+v", zero)
	}
}

func TestAccountStatusUsesAccountScopedRefreshCounts(t *testing.T) {
	st := shortDir(t)
	id := identity(t, st, "", "hub")
	if _, err := mesh.Found(st, id, "hub", 1); err != nil {
		t.Fatal(err)
	}
	d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none"})
	if err != nil {
		t.Fatal(err)
	}
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	d.SetLocalAccountState(&LocalAccountState{AccountID: "acct1", EntitlementRaw: []byte(token)})
	if got := d.AccountStatus().EarlyAccess.HostsUsed; got != nil {
		t.Fatalf("unknown count = %v", got)
	}
	two := 2
	d.cacheEntitlementCounts("acct1", &two, nil)
	got := d.AccountStatus().EarlyAccess.HostsUsed
	if got == nil || *got != 2 {
		t.Fatalf("hosts = %v, want 2", got)
	}
	d.SetLocalAccountState(&LocalAccountState{AccountID: "acct2", EntitlementRaw: []byte(token)})
	if got := d.AccountStatus().EarlyAccess.HostsUsed; got != nil {
		t.Fatalf("old account's count leaked: %v", *got)
	}
}
