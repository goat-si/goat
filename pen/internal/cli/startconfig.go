package cli

import (
	"fmt"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// startConfig applies a start's --relay list (when given) and --name to config.json in one
// change under the state lock, so a relay change the daemon or another command made since is
// kept. Zero relays is valid for direct / Tailscale-only mode; any configured relay URL is
// still validated by daemon.ValidRelays. With defaultRelays (goat2-pen up --default-relays, which
// GOAT's host passes when it starts the node) a config with no relay gets this build's channel
// list (relays.List, the relays a phone may dial), unless a person removed every relay on purpose
// (Config.RelaysOff): a fresh install, and one an earlier host started with no relay, would
// otherwise never open an uplink. afterConfigRead runs once the flags are read and before the
// change (tests).
func startConfig(st *state.Store, relayURLs []string, name string, defaultRelays bool) (state.Config, error) {
	var list []string
	for _, u := range relayURLs {
		list = append(list, strings.TrimRight(u, "/"))
	}
	if len(list) > 0 {
		if err := daemon.ValidRelays(list); err != nil {
			return state.Config{}, err
		}
	}
	if afterConfigRead != nil {
		afterConfigRead()
	}
	var out state.Config
	var bad error
	err := st.UpdateConfig(func(c *state.Config) {
		if duringConfigUpdate != nil {
			duringConfigUpdate()
		}
		next := *c
		if len(list) > 0 {
			next.SetRelays(list)
		} else if defaultRelays && len(next.RelayList()) == 0 && !next.RelaysOff {
			next.SetRelays(relays.List())
		}
		if name != "" {
			next.Name = name
		}
		if next.Name == "" {
			next.Name = defaultName()
		}
		if !ident.ValidName(next.Name) {
			bad = fmt.Errorf("invalid name %q (1-32 of a-z 0-9 - _ ., starting with a letter or digit)", next.Name)
		} else {
			*c = next
		}
		out = *c
	})
	if err != nil {
		return state.Config{}, err
	}
	return out, bad
}

var afterConfigRead func()
var duringConfigUpdate func()
