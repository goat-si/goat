package mobile

import (
	"encoding/json"
	"errors"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// SharedDirectAddrs is the token-fenced cache protocol used when another
// transport owns the file. DirectAddrCache implements the same protocol.
type SharedDirectAddrs interface {
	DialToken(nodeID string) string
	SharedHints(token, nodeID, noisePub string) string
	ObserveShared(token, nodeID, noisePub, phone, winner, raced string, refused bool) string
	CompleteShared(reservation, token, nodeID, noisePub, phone string, answered bool, direct, relays string)
}

var _ SharedDirectAddrs = (*DirectAddrCache)(nil)

// NodeFromSharedHints preserves LAN precedence and DialRelays' node-first ordering.
func NodeFromSharedHints(s SharedDirectAddrs, nodeID, noisePub, lanHints, savedRelays string) (*Node, error) {
	token := s.DialToken(nodeID)
	var hints sharedHints
	if err := json.Unmarshal([]byte(s.SharedHints(token, nodeID, noisePub)), &hints); err != nil {
		// A malformed cache snapshot must never cost the dial its saved routes.
		return NodeFromHints(nodeID, noisePub, lanHints, savedRelays)
	}
	var urls []string
	seen := map[string]bool{}
	for _, u := range append(hints.Relays, parseLines(savedRelays)...) {
		if k := wire.RelayKey(u); !seen[k] {
			seen[k] = true
			urls = append(urls, u)
		}
	}
	return NodeFromHints(nodeID, noisePub, lanHints+"\n"+strings.Join(hints.Direct, "\n"), strings.Join(urls, "\n"))
}

// ObserveSharedDial reports a dial made under token and completes any
// reservation asynchronously, even when the authenticated ask fails.
func ObserveSharedDial(s SharedDirectAddrs, token string, id *Identity, node *Node, path string, err error) {
	if node == nil || s == nil {
		return
	}
	winner := ""
	if err == nil && path != "" {
		winner = SharedWinnerRelay
		if path == relay.DirectLabel {
			winner = SharedWinnerDirect
		}
	}
	refused := RelayCloseCode(err) == CloseCodeNotAdmitted && !errors.Is(err, ErrNotRegistered)
	phone := ""
	if id != nil {
		phone = id.NoisePub()
	}
	key := node.NoisePub()
	direct, _ := node.paths()
	res := s.ObserveShared(token, node.nodeID, key, phone, winner, strings.Join(direct, "\n"), refused)
	if res == "" {
		return
	}
	if id == nil {
		s.CompleteShared(res, token, node.nodeID, key, phone, false, "", "")
		return
	}
	go func() {
		addrs, relays, err := fetchDirectAnswer(id, node, directFetchTimeoutMs)
		s.CompleteShared(res, token, node.nodeID, key, phone, err == nil, strings.Join(addrs, "\n"), strings.Join(relays, "\n"))
	}()
}
