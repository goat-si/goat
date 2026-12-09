package cli

import (
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// No direct listener by default (owner decision 2026-12-07, docs/design/pen-lan-off.md); "lan" / "on" runs it on the
// channel's port for private-network peers only, another address listens there for any peer, and "off" / "none" (or
// "false" / "0") keeps it off.
func TestDaemonOptionsRunsNoDirectListenerByDefault(t *testing.T) {
	st := tmpStore(t)
	if _, _, err := st.EnsureIdentity(); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		env         string
		listen      string
		privateOnly bool
	}{
		{"", "", false},
		{"  ", "", false},
		{"lan", ":47021", true},
		{"ON", ":47021", true},
		{"off", "", false},
		{"OFF", "", false},
		{"none", "", false},
		{"false", "", false},
		{"0", "", false},
		{"192.168.1.5:47100", "192.168.1.5:47100", false},
		{":47021", ":47021", false},
	} {
		t.Setenv(state.Env("DIRECT"), tc.env)
		opt := daemonOptions(st)
		if opt.DirectLAN != ":47021" {
			t.Errorf("GOAT2_PEN_DIRECT=%q: direct.set opens %q, want :47021", tc.env, opt.DirectLAN)
		}
		if opt.DirectListen != tc.listen || opt.DirectPrivatePeersOnly != tc.privateOnly {
			t.Errorf("GOAT2_PEN_DIRECT=%q: listen %q privateOnly %v, want %q %v", tc.env, opt.DirectListen, opt.DirectPrivatePeersOnly, tc.listen, tc.privateOnly)
		}
		if opt.DirectMode != "" {
			t.Errorf("GOAT2_PEN_DIRECT=%q: direct mode %q, want none", tc.env, opt.DirectMode)
		}
	}
	// tailnet: no wildcard listener; the daemon binds the Tailscale addresses at the channel's port.
	for _, v := range []string{"tailnet", " Tailnet "} {
		t.Setenv(state.Env("DIRECT"), v)
		if opt := daemonOptions(st); opt.DirectListen != "" || opt.DirectMode != "tailnet" || opt.DirectLAN != ":47021" {
			t.Errorf("GOAT2_PEN_DIRECT=%q: listen %q mode %q port from %q, want none, tailnet, :47021", v, opt.DirectListen, opt.DirectMode, opt.DirectLAN)
		}
	}

	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	state.Channel = "dev"
	t.Setenv(state.Env("DIRECT"), "")
	if opt := daemonOptions(st); opt.DirectListen != "" || opt.DirectLAN != ":47022" {
		t.Fatalf("Dev default: listen %q, direct.set opens %q; want none and :47022", opt.DirectListen, opt.DirectLAN)
	}
	t.Setenv(state.Env("DIRECT"), "lan")
	if opt := daemonOptions(st); opt.DirectListen != ":47022" || !opt.DirectPrivatePeersOnly {
		t.Fatalf("Dev lan: listen %q privateOnly %v, want :47022 true", opt.DirectListen, opt.DirectPrivatePeersOnly)
	}
}
