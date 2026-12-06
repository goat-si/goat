package cli

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/url"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"sync/atomic"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// peer is what dialing a member needs, read from the state directory (no daemon required).
type peer struct {
	id     *ident.Identity
	relays []string
	view   *mesh.View
}

func loadPeer(st *state.Store) (*peer, error) {
	id, err := st.LoadIdentity()
	if errors.Is(err, os.ErrNotExist) {
		return nil, daemon.ErrNoIdentity
	}
	if err != nil {
		return nil, err
	}
	cfg, err := st.LoadConfig()
	if err != nil {
		return nil, err
	}
	v, err := localView(st)
	if err != nil {
		return nil, err
	}
	relays := cfg.RelayList()
	if env := envRelays(); len(env) > 0 {
		relays = env
	}
	return &peer{id: id, relays: relays, view: v}, nil
}

func parsePort(s string) (int, error) {
	p, err := strconv.Atoi(s)
	if err != nil || p < 1 || p > 65535 {
		return 0, fmt.Errorf("bad port %q", s)
	}
	return p, nil
}

func openErr(err error, m mesh.Member, port int, confirmed bool) error {
	switch relay.CodeOf(err) {
	case wire.CodeOffline:
		if confirmed {
			return fmt.Errorf("%s refused port %d", m.Name, port)
		}
		return fmt.Errorf("%s is offline", m.Name)
	case wire.CodeNotAdmitted:
		return fmt.Errorf("%s did not admit this node (is it still a member?)", m.Name)
	case wire.CodeCrypto:
		return fmt.Errorf("handshake with %s failed (4400)", m.Name)
	case wire.CodeTimeout:
		return fmt.Errorf("%s timed out", m.Name)
	}
	return err
}

// openServiceErr explains a failed service stream to m.
func openServiceErr(err error, m mesh.Member, service string, confirmed bool) error {
	switch relay.CodeOf(err) {
	case wire.CodeNotAdmitted:
		if !confirmed {
			return fmt.Errorf("%s has Pen older than 1.2, or does not count this machine as a member (4401)", m.Name)
		}
	case wire.CodeOffline:
		if confirmed {
			return fmt.Errorf("%s has no program serving %s, or could not deliver to it (4404)", m.Name, service)
		}
	case wire.CodeCaps:
		if confirmed {
			return fmt.Errorf("%s is busy delivering other streams to %s (4429)", m.Name, service)
		}
		return fmt.Errorf("%s is busy (relay or direct session limit reached) (4429)", m.Name)
	}
	return openErr(err, m, 0, confirmed)
}

// RunPipe connects stdin/stdout to a TCP port on a member (for ssh ProxyCommand), or, in the exact form
// (--node and --noise), to a port or a registered service on exactly that node (contract "Services").
func RunPipe(args []string, stdout, stderr io.Writer) int {
	die := func(err error) int {
		fmt.Fprintln(stderr, "goat2-pen pipe:", err)
		return 255
	}
	fs := newFlags("pipe", stderr)
	home := fs.String("home", "", "state directory instead of GOAT2_PEN_HOME or GOAT2_DEV_PEN_HOME (ssh on Windows runs ProxyCommand without a shell)")
	node := fs.String("node", "", "exact node id, with --noise: no name or prefix lookup")
	noise := fs.String("noise", "", "the Noise key the --node member must have in this machine's view")
	// Flags come before the node only: ssh puts the host name into what follows, and a name that
	// arrives as several arguments (Win32-OpenSSH quotes nothing) must not be read as flags.
	if err := fs.Parse(args); err != nil {
		return 255
	}
	pos := fs.Args()
	exact := *node != "" || *noise != ""
	if exact && (*node == "" || *noise == "" || len(pos) != 1) {
		return die(errors.New("usage: goat2-pen pipe --node <nodeId> --noise <noisePub> (<port> | @<service>)"))
	}
	if !exact && len(pos) != 2 {
		return die(errors.New("usage: goat2-pen pipe <node> <port>"))
	}
	target := pos[len(pos)-1]
	var port int
	var err error
	service := ""
	if exact && strings.HasPrefix(target, "@") {
		service = target[1:]
		if !daemon.ValidServiceName(service) {
			return die(fmt.Errorf("bad service name %q", service))
		}
	} else if port, err = parsePort(target); err != nil {
		return die(err)
	}
	var st *state.Store
	if *home != "" {
		st, err = state.OpenDir(*home)
	} else {
		st, err = openState()
	}
	if err != nil {
		return die(err)
	}
	p, err := loadPeer(st)
	if err != nil {
		return die(err)
	}
	var m mesh.Member
	if exact {
		m, err = ResolveExact(p.view.SortedMembers(), *node, *noise)
	} else {
		m, err = Resolve(p.view.SortedMembers(), pos[0])
	}
	if err != nil {
		return die(err)
	}
	fail := func(err error, confirmed bool) error {
		if service != "" {
			return openServiceErr(err, m, service, confirmed)
		}
		return openErr(err, m, port, confirmed)
	}
	ctx, cancel := signal.NotifyContext(context.Background(), sessionStopSignals()...)
	defer cancel()
	if tok := daemon.LoadEntitlementToken(st); tok != "" {
		ctx = relay.WithEntitlement(ctx, tok)
	}
	self := p.id.NodeID()
	revoked, stopWatch, err := watchRevoked(st, p, m)
	if err != nil {
		return die(err)
	}
	defer stopWatch()
	// The exact form writes nothing to stderr before its ready line, so it never traces.
	var tr *openTrace
	if !exact {
		tr = newOpenTrace(stderr, "")
	}
	var sec *session.Secure
	var used, winner string
	if service != "" {
		sec, used, winner, err = daemon.OpenServicePath(tr.context(ctx), p.relays, p.id, m, service)
	} else {
		sec, used, err = daemon.OpenTCPVia(tr.context(ctx), p.relays, p.id, m, port)
	}
	if err != nil {
		return die(fail(err, false))
	}
	if service != "" {
		// The ready line: the responder holds m's Noise key; then (v1.9) the path line, in the same write, so a reader that
		// has the ready line finds the path line already there. Both before stdin is read.
		if _, err := fmt.Fprintf(stderr, "pen-ready v1 %s %s\n%s", m.NodeID, m.NoisePub, pathLine(used, winner)); err != nil {
			sec.Close(wire.CodeNormal)
			return 255
		}
	}
	var wasRevoked atomic.Bool
	selfRevoked := false
	spliced := make(chan struct{})
	defer close(spliced)
	go func() {
		select {
		case who := <-revoked:
			selfRevoked = who == self
			wasRevoked.Store(true)
			sec.Close(wire.CodeNotAdmitted)
		case <-spliced:
		}
	}()
	closeOut := func() error {
		if c, ok := stdout.(io.Closer); ok {
			return c.Close()
		}
		return nil
	}
	counted := startTraffic(st, m.NodeID, used)
	defer counted.finish()
	if err := stream.Splice(ctx, counted.link(tr.link(sec)), Stdin, stdout, closeOut); err != nil {
		if wasRevoked.Load() {
			return die(revokedNodeErr(m, selfRevoked))
		}
		return die(onPath(used, err, fail(err, true)))
	}
	return 0
}

// pathLine is the line after the ready line (contract "Exact dial and the ready line"): `pen-path v1 direct <class>`
// with the winning address's class (daemon.DirectClass), or `pen-path v1 relay <url>` with the relay's scheme, host,
// port and path only (relayLabel). A relay without such a label is left out, so the line stays one line of words.
func pathLine(used, winner string) string {
	if used == relay.DirectLabel {
		return "pen-path v1 direct " + daemon.DirectClass(winner) + "\n"
	}
	if label := relayLabel(used); label != "" {
		return "pen-path v1 relay " + label + "\n"
	}
	return "pen-path v1 relay\n"
}

// relayLabel is a relay URL as a path line may carry it: never userinfo, a query or a fragment (a relay list may hold
// a token there, and the host shows the label). "" when the URL does not parse or has no host, or when the label is
// longer than 512 bytes or holds a space or a control character.
func relayLabel(raw string) string {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme == "" || u.Host == "" {
		return ""
	}
	label := (&url.URL{Scheme: u.Scheme, Host: u.Host, Path: u.Path}).String()
	if len(label) > 512 || strings.ContainsFunc(label, func(r rune) bool { return r <= ' ' || r == 0x7f }) {
		return ""
	}
	return label
}

// revokedNodeErr names who left: the member at the other end, or this node itself.
func revokedNodeErr(m mesh.Member, self bool) error {
	return errors.New(revokedWho(m, self) + "; session closed")
}

func revokedWho(m mesh.Member, self bool) string {
	if self {
		return "this node left the mesh or was revoked"
	}
	return fmt.Sprintf("%s (%s) was revoked from the mesh", m.Name, short(m.NodeID))
}

// watchRevoked watches m and this node. With no daemon to watch (goat2-pen down, or never started) it
// still serves, unwatched, unless this node has left since p was loaded: a goat2-pen leave in between
// deletes the identity and stops the daemon.
func watchRevoked(st *state.Store, p *peer, m mesh.Member) (<-chan string, func(), error) {
	self := p.id.NodeID()
	revoked, stop, err := daemon.WatchRevoked(st, m.NodeID, self)
	if err != nil {
		return nil, stop, err
	}
	if revoked != nil {
		// A revoke already in the daemon's view comes with the watch's first line: start nothing.
		select {
		case who := <-revoked:
			stop()
			return nil, func() {}, errors.New(revokedWho(m, who == self) + "; nothing was opened")
		default:
			return revoked, stop, nil
		}
	}
	id, err := st.LoadIdentity()
	if errors.Is(err, os.ErrNotExist) || err == nil && id.NodeID() != self {
		return nil, stop, errors.New("this node left the mesh while this started; nothing was opened")
	}
	return nil, stop, err
}

// onPath marks an error read from a direct path's close code (raw is the error, shown what is printed): close codes travel outside Noise and a direct socket is
// plain ws, so the member did not necessarily say it (contract "Direct listener").
func onPath(used string, raw, shown error) error {
	if used == relay.DirectLabel && relay.CodeOf(raw) != 0 {
		return fmt.Errorf("%v (a close code on the direct path, which does not authenticate them)", shown)
	}
	return shown
}
