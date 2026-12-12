package cli

import "testing"

// #5611: an EC2 Mac's FQDN was cut at 32 bytes mid-word ("ip-172-16-255-2.us-west-2.comput").
func TestNodeNameFromHostKeepsWholeDNSLabels(t *testing.T) {
	for _, tc := range []struct{ host, want string }{
		{"ip-172-16-255-2.us-west-2.compute.internal", "ip-172-16-255-2.us-west-2"},
		{"Juns-MacBook-Pro.local", "juns-macbook-pro"},
		{"studio", "studio"},
		{"host.example.com", "host.example.com"},
		// A label ending exactly at byte 32 is kept whole.
		{"abcdefghijklmnopqrstuvwxyz-12345.corp", "abcdefghijklmnopqrstuvwxyz-12345"},
		// One label longer than 32 bytes is cut and loses the separators the cut leaves at its end.
		{"a-very-long-single-label-hostname-that-goes-on", "a-very-long-single-label-hostnam"},
		{"abcdefghijklmnopqrstuvwxyz-1234-5678", "abcdefghijklmnopqrstuvwxyz-1234"},
		{"Jun's Mac", "jun-s-mac"},
		{"", "node"},
		{"...", "node"},
	} {
		if got := nodeNameFromHost(tc.host); got != tc.want {
			t.Errorf("nodeNameFromHost(%q) = %q, want %q", tc.host, got, tc.want)
		}
	}
}
