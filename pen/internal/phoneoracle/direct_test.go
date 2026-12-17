package phoneoracle

import (
	"fmt"
	"strings"
	"testing"
)

func TestDirectCandidatesAreCanonicalPrivateUnicastEndpoints(t *testing.T) {
	for raw, want := range map[string]string{
		"192.168.1.5:8080":             "ws://192.168.1.5:8080",
		"WSS://10.0.0.1:443":           "wss://10.0.0.1:443",
		"[fd7a:115c:a1e0::1]:41641":    "ws://[fd7a:115c:a1e0::1]:41641",
		"100.64.1.2:1":                 "ws://100.64.1.2:1",
		"[::ffff:10.0.0.1]:80":         "ws://10.0.0.1:80",
		"8.8.8.8:80":                   "",
		"127.0.0.1:80":                 "",
		"[fe80::1]:80":                 "",
		"[fd00::1%en0]:80":             "",
		"10.0.0.1:0":                   "",
		"http://10.0.0.1:80":           "",
		"ws://10.0.0.1:80/path":        "",
		"ws://user@10.0.0.1:80":        "",
		"studio.tail1234.ts.net:47021": "",
	} {
		got, err := DirectCandidate(raw, false)
		if got != want || (err == nil) != (want != "") {
			t.Errorf("%q -> %q (%v), want %q", raw, got, err, want)
		}
	}
	if got, err := DirectCandidate("127.0.0.1:80", true); err != nil || got != "ws://127.0.0.1:80" {
		t.Fatalf("loopback for tests: %q %v", got, err)
	}
}

func TestCanonicalLinesDropRepeatsAndKeepTheCap(t *testing.T) {
	var lines []string
	for i := range 2 * MaxDirectCandidates {
		lines = append(lines, fmt.Sprintf("10.0.0.%d:80", i+1), fmt.Sprintf("ws://10.0.0.%d:80", i+1), "8.8.8.8:1", " ")
	}
	got := CanonicalDirectLines(strings.Join(lines, "\n"), false)
	if len(got) != MaxDirectCandidates || got[0] != "ws://10.0.0.1:80" || got[1] != "ws://10.0.0.2:80" {
		t.Fatalf("kept %v", got)
	}
	if bare, ok := SharedDirect("ws://10.0.0.1:80"); !ok || bare != "10.0.0.1:80" {
		t.Fatalf("ws candidate shared as %q %v", bare, ok)
	}
	if _, ok := SharedDirect("wss://10.0.0.1:443"); ok {
		t.Fatal("a wss candidate was handed to Rust")
	}
}
