package mobile

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// A machine whose person has no GOAT account (PRD Part 10 done condition 3; owner decision 2026-11-29: Tailscale only,
// no relay): its node's config names no relay and the anonymous relay gate is on, as the GOAT host starts it
// (pen_supervisor.rs --zero-relay-anonymous). The pairing QR (v1.7 version 2) then carries only the direct addresses
// the service.invite answer names. A phone holding nothing else pairs over one of them, and once the machine lists it,
// dials it again; both sessions take the direct path and reach the goat2 program.
func TestAPhonePairsAndDialsAMachineWithNoRelayOverTheAddressItsInviteNames(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}

	root := ""
	if runtime.GOOS != "windows" {
		root = "/tmp" // the control socket path must stay under macOS's 104 bytes
	}
	dir, err := os.MkdirTemp(root, "pen")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	st, err := state.OpenDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if err := st.SaveConfig(state.Config{Name: "mac"}); err != nil { // no relay at all
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "mac", 1); err != nil {
		t.Fatal(err)
	}
	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", MDNSDisabled: true,
		ZeroRelayAnonymous: true, DirectListen: "127.0.0.1:0", DirectAddrs: []string{"127.0.0.1"},
		InterfaceAddrs: func() []daemon.IfaceAddr { return nil }, Ready: func() { close(ready) }, Logf: t.Logf})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	select {
	case <-ready:
	case <-ctx.Done():
		t.Fatal("the relay-less node never opened its control socket")
	}
	t.Cleanup(func() { d.Stop(); <-done })

	key := make([]byte, 32)
	rand.Read(key)
	port := echoProgram(t, key)
	ctl, err := net.Dial("unix", daemon.SocketPath(st))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ctl.Close() })
	r := bufio.NewReader(ctl)
	op := func(line, want string) map[string]any {
		t.Helper()
		ctl.SetDeadline(time.Now().Add(10 * time.Second))
		if _, err := ctl.Write([]byte(line + "\n")); err != nil {
			t.Fatal(err)
		}
		for {
			b, err := r.ReadBytes('\n')
			if err != nil {
				t.Fatal(err)
			}
			var m map[string]any
			if json.Unmarshal(b, &m) != nil {
				t.Fatalf("%s answered %s", line, b)
			}
			if kind, _ := m["t"].(string); kind != want && strings.HasPrefix(kind, "invite-") {
				continue // an invite event (invite-burned once the phone paired), not the answer
			}
			if m["t"] != want {
				t.Fatalf("%s answered %s", line, b)
			}
			return m
		}
	}
	op(fmt.Sprintf(`{"op":"service.register","name":"goat2","port":%d,"key":"%s"}`, port, ident.B64.EncodeToString(key)), "registered")

	// The host arms the invite and builds the QR from the answer's addresses (phones.rs create_invite).
	secret := make([]byte, 32)
	rand.Read(secret)
	psk, err := session.ServicePSK(secret, d.NodeID(), id.NoisePub, "goat2")
	if err != nil {
		t.Fatal(err)
	}
	answer := op(fmt.Sprintf(`{"op":"service.invite","id":"%s","psk":"%s","expiresAt":%d}`,
		session.ServiceInviteID(secret), ident.B64.EncodeToString(psk), time.Now().Add(2*time.Minute).UnixMilli()), "invite")
	raw, _ := answer["direct"].([]any)
	var direct []string
	for _, a := range raw {
		s, _ := a.(string)
		direct = append(direct, s)
	}
	if want := d.DirectAddr(); len(direct) != 1 || direct[0] != want {
		t.Fatalf("the invite answer named %v, want only the direct listener %s", answer["direct"], want)
	}

	// The phone scanned a QR with no relay: only the addresses.
	node, err := NodeFromHints(d.NodeID(), ident.B64.EncodeToString(id.NoisePub), strings.Join(direct, "\n"), "")
	if err != nil {
		t.Fatalf("a node from a relay-less QR: %v", err)
	}
	pairing, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatalf("pair with a relay-less machine: %v", err)
	}
	if pairing.Path() != relay.DirectLabel {
		t.Fatalf("pair Path() = %q, want direct", pairing.Path())
	}
	roundTrip(t, pairing, "pair")
	pairing.Close()

	// The person accepted the code at the machine: the host lists the phone.
	op(fmt.Sprintf(`{"op":"service.clients","gen":1,"clients":[{"id":"%s","noisePub":"%s"}]}`, strings.Repeat("a", 26), phone.NoisePub()), "clients")
	s, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatalf("dial a relay-less machine after pairing: %v", err)
	}
	if s.Path() != relay.DirectLabel {
		t.Fatalf("dial Path() = %q, want direct", s.Path())
	}
	roundTrip(t, s, "session")
	s.Close()
}
