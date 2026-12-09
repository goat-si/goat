package cli

import (
	"errors"
	"slices"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// W2: goat2-pen login or goat2-pen up applying its flags keeps a relay change the daemon made after the command
// read its inputs: the change is one read-modify-write under the state lock.
func TestAStartKeepsARelayChangeMadeWhileItRan(t *testing.T) {
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if err := st.SaveConfig(state.Config{Name: "a", Relays: []string{"https://one.example"}}); err != nil {
		t.Fatal(err)
	}
	afterConfigRead = func() {
		st.UpdateConfig(func(c *state.Config) { c.SetRelays([]string{"https://one.example", "https://two.example"}) })
	}
	defer func() { afterConfigRead = nil }()
	called := false
	duringConfigUpdate = func() {
		called = true
		unlock, err := state.TryLock(st.Path("state.lock"))
		if unlock != nil {
			unlock()
		}
		if !errors.Is(err, state.ErrLocked) {
			t.Errorf("config read-to-write step must hold the state lock; TryLock: %v", err)
		}
	}
	defer func() { duringConfigUpdate = nil }()
	if _, err := startConfig(st, nil, "b", false); err != nil {
		t.Fatal(err)
	}
	if !called {
		t.Fatal("config read-to-write hook did not run")
	}
	got, err := st.LoadConfig()
	if err != nil {
		t.Fatal(err)
	}
	if got.Name != "b" || !slices.Equal(got.RelayList(), []string{"https://one.example", "https://two.example"}) {
		t.Fatalf("config after the start: name %q relays %v, want b and both relays", got.Name, got.RelayList())
	}
}

func TestStartConfigAllowsZeroRelayAndRejectsInvalidRelays(t *testing.T) {
	st, err := state.OpenDir(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	cfg, err := startConfig(st, nil, "direct-node", false)
	if err != nil {
		t.Fatalf("startConfig with zero relays failed: %v", err)
	}
	if cfg.Name != "direct-node" || cfg.Relay != "" || len(cfg.RelayList()) != 0 {
		t.Fatalf("zero-relay config = %+v, want name direct-node and no relays", cfg)
	}
	loaded, err := st.LoadConfig()
	if err != nil {
		t.Fatal(err)
	}
	if loaded.Name != "direct-node" || loaded.Relay != "" || len(loaded.RelayList()) != 0 {
		t.Fatalf("loaded zero-relay config = %+v, want name direct-node and no relays", loaded)
	}

	if _, err := startConfig(st, []string{"http://relay.example"}, "direct-node", false); err == nil {
		t.Fatal("startConfig accepted insecure non-loopback relay")
	}
	if _, err := startConfig(st, []string{"ftp://relay.example"}, "direct-node", false); err == nil {
		t.Fatal("startConfig accepted ftp relay")
	}

	cfg, err = startConfig(st, []string{"https://relay.example/"}, "direct-node", false)
	if err != nil {
		t.Fatalf("startConfig with valid relay failed: %v", err)
	}
	if !slices.Equal(cfg.RelayList(), []string{"https://relay.example"}) {
		t.Fatalf("configured relays = %v, want [https://relay.example]", cfg.RelayList())
	}
}

// P0 2026-12-09 (fresh install NoPath): GOAT's host starts the node with goat2-pen up --default-relays. A fresh node,
// and one an earlier host started with no relay (Nightly .2 left config.json without any), gets this build's relays;
// a node whose person removed every relay on purpose, one with relays and a plain start keep what they have.
func TestAHostStartSeedsTheChannelRelaysUnlessThePersonRemovedThemAll(t *testing.T) {
	newStore := func(t *testing.T, c *state.Config) *state.Store {
		t.Helper()
		st, err := state.OpenDir(t.TempDir())
		if err != nil {
			t.Fatal(err)
		}
		if c != nil {
			if err := st.SaveConfig(*c); err != nil {
				t.Fatal(err)
			}
		}
		return st
	}
	channel := relays.List()
	for _, tt := range []struct {
		name     string
		existing *state.Config
		flags    []string
		defaults bool
		want     []string
	}{
		{"fresh install, host start", nil, nil, true, channel},
		{"Nightly .2 config with no relay, host start", &state.Config{Name: "mac"}, nil, true, channel},
		{"relays removed on purpose, host start", &state.Config{Name: "mac", RelaysOff: true}, nil, true, nil},
		{"own relay, host start", &state.Config{Name: "mac", Relays: []string{"https://own.example"}}, nil, true, []string{"https://own.example"}},
		{"--relay wins over the defaults", nil, []string{"https://own.example"}, true, []string{"https://own.example"}},
		{"fresh install, plain goat2-pen up", nil, nil, false, nil},
	} {
		t.Run(tt.name, func(t *testing.T) {
			st := newStore(t, tt.existing)
			cfg, err := startConfig(st, tt.flags, "mac", tt.defaults)
			if err != nil {
				t.Fatal(err)
			}
			saved, err := st.LoadConfig()
			if err != nil {
				t.Fatal(err)
			}
			if !slices.Equal(cfg.RelayList(), tt.want) || !slices.Equal(saved.RelayList(), tt.want) {
				t.Fatalf("relays %v (saved %v), want %v", cfg.RelayList(), saved.RelayList(), tt.want)
			}
			if tt.existing != nil && tt.existing.RelaysOff && !saved.RelaysOff {
				t.Fatal("the start dropped the person's choice of no relays")
			}
		})
	}
}
