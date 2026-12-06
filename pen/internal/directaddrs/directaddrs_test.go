package directaddrs

import (
	"fmt"
	"strings"
	"testing"
)

func TestAnAnswerRoundTripsAndBadOnesAreRefusedWhole(t *testing.T) {
	in := []string{"100.64.1.2:47021", "192.168.1.20:47021", "[fd7a:115c:a1e0::1]:47021"}
	b, err := Encode(in)
	if err != nil {
		t.Fatal(err)
	}
	if got, want := string(b), `{"v":1,"addrs":["100.64.1.2:47021","192.168.1.20:47021","[fd7a:115c:a1e0::1]:47021"]}`+"\n"; got != want {
		t.Fatalf("Encode = %q, want %q", got, want)
	}
	out, err := Decode(b)
	if err != nil || strings.Join(out, ",") != strings.Join(in, ",") {
		t.Fatalf("Decode = %v, %v", out, err)
	}
	if b, err := Encode(nil); err != nil || string(b) != `{"v":1,"addrs":[]}`+"\n" {
		t.Fatalf("Encode(nil) = %q, %v", b, err)
	}
	// A newer node may add members: ignored.
	if out, err := Decode([]byte(`{"v":1,"addrs":["10.0.0.2:47021"],"later":true}` + "\n")); err != nil || len(out) != 1 {
		t.Fatalf("unknown member: %v, %v", out, err)
	}
	many := make([]string, MaxAddrs+1)
	for i := range many {
		many[i] = fmt.Sprintf("10.0.0.%d:47021", i+1)
	}
	if _, err := Encode(many); err == nil {
		t.Fatal("Encode took more than MaxAddrs")
	}
	for _, bad := range []string{
		`{"v":1,"addrs":["10.0.0.2:47021"]}`,                         // no LF
		`{"v":2,"addrs":["10.0.0.2:47021"]}` + "\n",                  // version
		`{"v":1,"addrs":["10.0.0.2:47021","10.0.0.2:47021"]}` + "\n", // duplicate
		`{"v":1,"addrs":["10.0.0.2"]}` + "\n",                        // no port
		`{"v":1,"addrs":["10.0.0.2:0"]}` + "\n",                      // port 0
		`{"v":1,"addrs":["[fe80::1%en0]:47021"]}` + "\n",             // zone
		`{"v":1,"addrs":["[::ffff:10.0.0.2]:47021"]}` + "\n",         // IPv4-mapped
		`{"v":1,"addrs":["010.0.0.2:47021"]}` + "\n",                 // not canonical
		`{"v":1,"addrs":["host.local:47021"]}` + "\n",                // a name
		`{"v":1}` + "\n",               // no list
		`{"v":1,"addrs":null}` + "\n",  // a null list
		"{\"v\":1,\"addrs\":[]}\n{}\n", // two lines
		`{"v":1,"addrs":["` + strings.Repeat("1", MaxRecord) + `"]}` + "\n",
	} {
		if out, err := Decode([]byte(bad)); err == nil {
			t.Errorf("Decode(%q) = %v, want a refusal", bad, out)
		}
	}
	if _, err := Encode([]string{"10.0.0.2"}); err == nil {
		t.Fatal("Encode took an address without a port")
	}
}

func TestRelayAnswersStayCompatibleAndBounded(t *testing.T) {
	addrs := []string{"10.0.0.2:47021"}
	relays := []string{"https://a.example", "https://b.example"}
	b, err := EncodeWithRelays(addrs, relays)
	if err != nil {
		t.Fatal(err)
	}
	_, got, err := DecodeWithRelays(b)
	if err != nil || strings.Join(got, ",") != strings.Join(relays, ",") {
		t.Fatalf("relays = %v, %v", got, err)
	}
	old, _ := Encode(addrs)
	_, got, err = DecodeWithRelays(old)
	if err != nil || len(got) != 0 {
		t.Fatalf("old answer = %v, %v", got, err)
	}
	for i := 0; i < 100; i++ {
		relays = append(relays, fmt.Sprintf("https://relay-%03d.example", i))
	}
	b, err = EncodeWithRelays(addrs, relays)
	if err != nil || len(b) > MaxRecord {
		t.Fatalf("record length %d: %v", len(b), err)
	}
	if _, err := Decode(b); err != nil {
		t.Fatalf("old decoder: %v", err)
	}
}
