package daemon

import "testing"

// A pipe's path line names a direct win's address class (contract "Exact dial and the ready line").
func TestDirectClassNamesTailscaleLanAndOtherAddresses(t *testing.T) {
	for _, tc := range []struct{ url, want string }{
		{"ws://100.64.1.2:47021", "tailscale"},
		{"ws://100.127.255.254:47021", "tailscale"},
		{"ws://[fd7a:115c:a1e0::1]:47021", "tailscale"},
		{"ws://192.168.1.5:47021", "lan"},
		{"ws://10.0.0.7:47021", "lan"},
		{"ws://172.16.3.4:47021", "lan"},
		{"ws://[fd00::5]:47021", "lan"},
		{"ws://[fe80::1]:47021", "lan"},
		{"ws://127.0.0.1:47021", "lan"},
		{"ws://203.0.113.9:47021", "other"},
		{"ws://100.128.0.1:47021", "other"},
		{"ws://[2001:db8::1]:47021", "other"},
		{"ws://not-an-address", "other"},
		{"", "other"},
	} {
		if got := DirectClass(tc.url); got != tc.want {
			t.Errorf("DirectClass(%q) = %q, want %q", tc.url, got, tc.want)
		}
	}
}
