package daemon

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

type codeWatch struct {
	Requests []struct {
		ID, Name, Code string
		Confirmed      bool
	} `json:"requests"`
}

func TestCodeJoinEndToEnd(t *testing.T) {
	for _, order := range []string{"accept-first", "confirm-first", "decline", "cancel", "expire"} {
		t.Run(order, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			st := shortDir(t)
			id := identity(t, st, rs.URL, "member")
			if _, err := mesh.Found(st, id, "member", 1); err != nil {
				t.Fatal(err)
			}
			a := startWith(t, ctx, rs, st, func(o *Options) {
				o.DirectListen = "127.0.0.1:0"
				o.InterfaceAddrs = noInterfaces
				if order == "expire" {
					o.CodeJoinTTL = 2 * time.Second
				}
			})
			bst := shortDir(t)
			bid := identity(t, bst, rs.URL, "joiner")
			if _, err := mesh.Found(bst, bid, "joiner", 1); err != nil {
				t.Fatal(err)
			}
			b := start(t, ctx, rs, bst, nil)
			watch, err := Dial(a.st)
			if err != nil {
				t.Fatal(err)
			}
			defer watch.Close()
			watch.SetDeadline(time.Now().Add(15 * time.Second))
			if err = watch.Send(Request{Op: "join.code.watch"}); err != nil {
				t.Fatal(err)
			}
			var w codeWatch
			if err = watch.Next(&w); err != nil {
				t.Fatal(err)
			}
			join, err := Dial(b.st)
			if err != nil {
				t.Fatal(err)
			}
			defer join.Close()
			join.SetDeadline(time.Now().Add(15 * time.Second))
			if err = join.Send(Request{Op: "join.code", Address: a.d.DirectAddr(), Name: "joiner"}); err != nil {
				t.Fatal(err)
			}
			var code struct{ T, Code, Node string }
			if err = join.Next(&code); err != nil {
				t.Fatal(err)
			}
			if err = watch.Next(&w); err != nil {
				t.Fatal(err)
			}
			if len(w.Requests) != 1 || w.Requests[0].Name != "joiner" || w.Requests[0].Code != code.Code {
				t.Fatalf("watch %+v code %+v", w, code)
			}
			answer := func(accept bool) {
				var result struct{ State string }
				if err := Call(a.st, Request{Op: "join.code.answer", ID: w.Requests[0].ID, Accept: accept}, &result); err != nil {
					t.Fatal(err)
				}
			}
			switch order {
			case "accept-first":
				answer(true)
				if err = join.Send(Request{Op: "confirm"}); err != nil {
					t.Fatal(err)
				}
			case "confirm-first":
				if err = join.Send(Request{Op: "confirm"}); err != nil {
					t.Fatal(err)
				}
				if err = watch.Next(&w); err != nil {
					t.Fatal(err)
				}
				answer(true)
			case "decline":
				answer(false)
			case "cancel":
				if err = join.Send(Request{Op: "cancel"}); err != nil {
					t.Fatal(err)
				}
			}
			var ls LsReply
			err = join.Next(&ls)
			switch order {
			case "decline", "cancel", "expire":
				prefix := map[string]string{"decline": "declined", "cancel": "cancelled", "expire": "expired"}[order]
				if err == nil || !strings.HasPrefix(err.Error(), prefix) {
					t.Fatalf("want %s, got %v", prefix, err)
				}
				for len(w.Requests) != 0 {
					if err = watch.Next(&w); err != nil {
						t.Fatal(err)
					}
				}
			default:
				if err != nil {
					t.Fatal(err)
				}
				if len(ls.Members) != 2 || len(a.ls(t).Members) != 2 {
					t.Fatalf("membership: %+v %+v", ls.Members, a.ls(t).Members)
				}
			}
		})
	}
}

func TestCodeJoinAdmission(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")
	open := func(id *ident.Identity, direct bool) (*session.Secure, error) {
		var conn relay.Conn
		var err error
		if direct {
			conn, err = relay.DialDirect(ctx, directURL(a), a.d.NodeID())
		} else {
			conn, err = relay.Dial(ctx, rs.URL, a.d.NodeID())
		}
		if err != nil {
			return nil, err
		}
		return session.Initiate(ctx, conn, session.KindSession, a.d.NodeID(), a.id.NoisePub, id, nil, session.Payload{V: 1, Stream: "join-code", Name: "peer"})
	}
	other, _ := ident.Generate(nil)
	if _, err := open(other, false); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("relay: %v", err)
	}
	if _, err := open(a.id, true); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("member: %v", err)
	}
	var held []*session.Secure
	for i := 0; i < 4; i++ {
		id, _ := ident.Generate(nil)
		sec, err := open(id, true)
		if err != nil {
			t.Fatal(err)
		}
		held = append(held, sec)
		if err = (&mesh.Lines{L: sec}).Write(mesh.Msg{T: "hello", SignPub: ident.B64.EncodeToString(id.SignPub)}); err != nil {
			t.Fatal(err)
		}
	}
	defer func() {
		for _, s := range held {
			s.Close(wire.CodeNormal)
		}
	}()
	fifth, _ := ident.Generate(nil)
	if _, err := open(fifth, true); relay.CodeOf(err) != wire.CodeCaps {
		t.Fatalf("fifth: %v", err)
	}
	var answer struct{ State string }
	if err := Call(a.st, Request{Op: "join.code.answer", ID: "unknown", Accept: true}, &answer); err != nil || answer.State != "absent" {
		t.Fatalf("answer %+v, %v", answer, err)
	}
}

func TestCodeJoinWithoutRelays(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	solo := func(name string) *node {
		st := shortDir(t)
		id := identity(t, st, "", name)
		if _, err := mesh.Found(st, id, name, 1); err != nil {
			t.Fatal(err)
		}
		ready := make(chan struct{})
		d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", MDNSDisabled: true, DirectListen: "127.0.0.1:0", InterfaceAddrs: noInterfaces, Ready: func() { close(ready) }, Logf: t.Logf})
		if err != nil {
			t.Fatal(err)
		}
		n := &node{st: st, id: id, d: d, done: make(chan error, 1)}
		go func() { n.done <- d.Run(ctx) }()
		<-ready
		t.Cleanup(func() { d.Stop(); <-n.done })
		return n
	}
	a, b := solo("a"), solo("b")
	w, err := Dial(a.st)
	if err != nil {
		t.Fatal(err)
	}
	defer w.Close()
	w.SetDeadline(time.Now().Add(10 * time.Second))
	w.Send(Request{Op: "join.code.watch"})
	var pending codeWatch
	if err = w.Next(&pending); err != nil {
		t.Fatal(err)
	}
	j, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer j.Close()
	j.SetDeadline(time.Now().Add(10 * time.Second))
	j.Send(Request{Op: "join.code", Address: a.d.DirectAddr()})
	var code struct{ Code string }
	if err = j.Next(&code); err != nil {
		t.Fatal(err)
	}
	if err = w.Next(&pending); err != nil {
		t.Fatal(err)
	}
	if len(pending.Requests) != 1 || pending.Requests[0].Code != code.Code {
		t.Fatalf("code mismatch: %+v %+v", pending, code)
	}
	var ans struct{ State string }
	if err = Call(a.st, Request{Op: "join.code.answer", ID: pending.Requests[0].ID, Accept: true}, &ans); err != nil {
		t.Fatal(err)
	}
	j.Send(Request{Op: "confirm"})
	var out LsReply
	if err = j.Next(&out); err != nil {
		t.Fatal(err)
	}
	if len(out.Members) != 2 || len(a.ls(t).Members) != 2 {
		t.Fatal("membership did not converge")
	}
	var refused LsReply
	if err := Call(b.st, Request{Op: "join.code", Address: a.d.DirectAddr()}, &refused); err == nil || !strings.Contains(err.Error(), "already in a mesh") {
		t.Fatalf("multi-member join: %v", err)
	}
}

// Review R1 P1: while a node waits in an outgoing code join it admits nobody, so the one-member mesh it is about to
// replace cannot grow: an invite join to it is refused, as is a second code join from it; once the join ends (here,
// cancelled) its own invites work again.
func TestCodeJoinBlocksAdmissionsWhileWaiting(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "member")
	if _, err := mesh.Found(st, id, "member", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.InterfaceAddrs = noInterfaces
	})
	bst := shortDir(t)
	bid := identity(t, bst, rs.URL, "joiner")
	if _, err := mesh.Found(bst, bid, "joiner", 1); err != nil {
		t.Fatal(err)
	}
	b := start(t, ctx, rs, bst, nil)
	join, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer join.Close()
	join.SetDeadline(time.Now().Add(30 * time.Second))
	if err = join.Send(Request{Op: "join.code", Address: a.d.DirectAddr(), Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var code struct{ T, Code, Node string }
	if err = join.Next(&code); err != nil {
		t.Fatal(err)
	}
	// b waits for a's person: an invite b made must not let a third machine into b's mesh now.
	parsed := b.invite(t, time.Minute)
	cst := shortDir(t)
	cid := identity(t, cst, rs.URL, "third")
	jctx, jcancel := context.WithTimeout(ctx, 10*time.Second)
	defer jcancel()
	if _, err := Join(jctx, cst, cid, parsed, "third"); err == nil {
		t.Fatal("a machine joined a node that was waiting in an outgoing code join")
	}
	if n := len(b.ls(t).Members); n != 1 {
		t.Fatalf("b's mesh has %d members while it waits to join, want 1", n)
	}
	second, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer second.Close()
	second.SetDeadline(time.Now().Add(15 * time.Second))
	if err = second.Send(Request{Op: "join.code", Address: a.d.DirectAddr(), Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var none struct{ T string }
	if err = second.Next(&none); err == nil || !strings.Contains(err.Error(), "another code join") {
		t.Fatalf("a second code join: %v, want refused", err)
	}
	if err = join.Send(Request{Op: "cancel"}); err != nil {
		t.Fatal(err)
	}
	var ls LsReply
	if err = join.Next(&ls); err == nil || !strings.HasPrefix(err.Error(), "cancelled") {
		t.Fatalf("cancel: %v", err)
	}
	// The join ended: b admits again.
	parsed = b.invite(t, time.Minute)
	jctx2, jcancel2 := context.WithTimeout(ctx, 20*time.Second)
	defer jcancel2()
	deadline := time.Now().Add(10 * time.Second)
	for {
		if _, err = Join(jctx2, cst, cid, parsed, "third"); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("after the code join ended, the invite join still failed: %v", err)
		}
		time.Sleep(100 * time.Millisecond)
	}
}

// Review R2 P1: a code join already reserved at a node before that node starts its own outgoing code join cannot be
// admitted afterwards (it would be orphaned when the node adopts the other mesh): c waits at a, a starts joining b,
// a's person accepts c and c confirms: c is refused and a's mesh stays alone; then a's own join completes.
func TestCodeJoinRefusesAnEarlierRequestOnceTheNodeJoinsOut(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	solo := func(name string, direct bool) *node {
		st := shortDir(t)
		id := identity(t, st, rs.URL, name)
		if _, err := mesh.Found(st, id, name, 1); err != nil {
			t.Fatal(err)
		}
		if direct {
			return startWith(t, ctx, rs, st, func(o *Options) {
				o.DirectListen = "127.0.0.1:0"
				o.InterfaceAddrs = noInterfaces
			})
		}
		return start(t, ctx, rs, st, nil)
	}
	a, b, c := solo("a", true), solo("b", true), solo("c", false)
	waitRequest := func(n *node) codeWatch {
		t.Helper()
		var w codeWatch
		deadline := time.Now().Add(15 * time.Second)
		for len(w.Requests) == 0 {
			if err := Call(n.st, Request{Op: "join.code.watch"}, &w); err != nil {
				t.Fatal(err)
			}
			if time.Now().After(deadline) {
				t.Fatal("no request showed")
			}
		}
		return w
	}
	joinCode := func(from, to *node, name string) *Client {
		t.Helper()
		j, err := Dial(from.st)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { j.Close() })
		j.SetDeadline(time.Now().Add(30 * time.Second))
		if err = j.Send(Request{Op: "join.code", Address: to.d.DirectAddr(), Name: name}); err != nil {
			t.Fatal(err)
		}
		var code struct{ T, Code, Node string }
		if err = j.Next(&code); err != nil {
			t.Fatal(err)
		}
		return j
	}
	cj := joinCode(c, a, "c")
	atA := waitRequest(a)
	aj := joinCode(a, b, "a")
	// a is joining b now; c's request was reserved before. Accepting and confirming it must not admit c.
	var ans struct{ State string }
	if err := Call(a.st, Request{Op: "join.code.answer", ID: atA.Requests[0].ID, Accept: true}, &ans); err != nil {
		t.Fatal(err)
	}
	if err := cj.Send(Request{Op: "confirm"}); err != nil {
		t.Fatal(err)
	}
	var cls LsReply
	if err := cj.Next(&cls); err == nil {
		t.Fatalf("c joined a node that was joining another mesh: %+v", cls.Members)
	}
	if n := len(a.ls(t).Members); n != 1 {
		t.Fatalf("a's mesh has %d members while it joins b, want 1", n)
	}
	atB := waitRequest(b)
	if err := Call(b.st, Request{Op: "join.code.answer", ID: atB.Requests[0].ID, Accept: true}, &ans); err != nil {
		t.Fatal(err)
	}
	if err := aj.Send(Request{Op: "confirm"}); err != nil {
		t.Fatal(err)
	}
	var als LsReply
	if err := aj.Next(&als); err != nil {
		t.Fatal(err)
	}
	if len(als.Members) != 2 || len(b.ls(t).Members) != 2 {
		t.Fatalf("a's join to b: a sees %d, b sees %d members, want 2", len(als.Members), len(b.ls(t).Members))
	}
}

// Recheck P1 (login-bind, adopt): while a node waits in an outgoing code join it neither binds its mesh to an account
// (which would let account joins in) nor adopts a mesh a login joined; both are refused until the join ends.
func TestCodeJoinRefusesBindAndAdoptWhileWaiting(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "member")
	if _, err := mesh.Found(st, id, "member", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.InterfaceAddrs = noInterfaces
	})
	bst := shortDir(t)
	bid := identity(t, bst, rs.URL, "joiner")
	if _, err := mesh.Found(bst, bid, "joiner", 1); err != nil {
		t.Fatal(err)
	}
	b := start(t, ctx, rs, bst, nil)
	join, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer join.Close()
	join.SetDeadline(time.Now().Add(30 * time.Second))
	if err = join.Send(Request{Op: "join.code", Address: a.d.DirectAddr(), Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var code struct{ T, Code, Node string }
	if err = join.Next(&code); err != nil {
		t.Fatal(err)
	}
	pub := make([]byte, 32)
	pub[0] = 7
	acct := &mesh.Account{LoginURL: "https://login.example.invalid", LoginKey: mesh.LoginKey{Kid: login.Kid(pub), Pub: ident.B64.EncodeToString(pub)}, Sub: "sub-1"}
	var bound struct{}
	if err := Call(b.st, Request{Op: "login-bind", Account: acct}, &bound); err == nil || !strings.Contains(err.Error(), "joining another mesh") {
		t.Fatalf("login-bind while joining: %v, want refused", err)
	}
	if b.d.view().Account != nil {
		t.Fatal("b's mesh got an account binding while it was joining")
	}
	var adopted LsReply
	if err := Call(b.st, Request{Op: "adopt"}, &adopted); err == nil || !strings.Contains(err.Error(), "joining another mesh") {
		t.Fatalf("adopt while joining: %v, want refused", err)
	}
	if err = join.Send(Request{Op: "cancel"}); err != nil {
		t.Fatal(err)
	}
	var ls LsReply
	if err = join.Next(&ls); err == nil || !strings.HasPrefix(err.Error(), "cancelled") {
		t.Fatalf("cancel: %v", err)
	}
}

// Recheck P1 (deadlock): two solo nodes that join each other by invite at the same time both finish (one way or the
// other) instead of each waiting on the other's admission lock.
func TestMutualInviteJoinsDoNotDeadlock(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	solo := func(name string) *node {
		st := shortDir(t)
		id := identity(t, st, rs.URL, name)
		if _, err := mesh.Found(st, id, name, 1); err != nil {
			t.Fatal(err)
		}
		return start(t, ctx, rs, st, nil)
	}
	a, b := solo("a"), solo("b")
	ta, tb := a.invite(t, time.Minute), b.invite(t, time.Minute)
	done := make(chan error, 2)
	go func() { done <- Call(a.st, Request{Op: "join", Token: tb.String()}, &LsReply{}) }()
	go func() { done <- Call(b.st, Request{Op: "join", Token: ta.String()}, &LsReply{}) }()
	for i := 0; i < 2; i++ {
		select {
		case <-done:
		case <-time.After(45 * time.Second):
			t.Fatal("two nodes joining each other by invite did not finish: deadlock")
		}
	}
	// Whatever happened, the two views agree: a node one view lists as a member is in that same mesh itself.
	consistent(t, a, b)
}

// consistent fails when one node's view lists the other as a member while the other is not in that mesh.
func consistent(t *testing.T, nodes ...*node) {
	t.Helper()
	for _, x := range nodes {
		vx := x.d.view()
		for _, y := range nodes {
			if x == y {
				continue
			}
			if _, listed := vx.MemberByNoise(y.id.NoisePub); listed && y.d.view().MeshID != vx.MeshID {
				t.Fatalf("%s's mesh lists %s as a member, but %s is in another mesh", x.id.NodeID(), y.id.NodeID(), y.id.NodeID())
			}
		}
	}
}

// Recheck 2 P1: an outgoing invite join takes the same barrier as a code join: an incoming code join reserved at b
// before b starts joining a by invite cannot be admitted afterwards, and every view ends consistent.
func TestInviteJoinRefusesAnEarlierCodeJoinRequest(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	solo := func(name string, direct bool) *node {
		st := shortDir(t)
		id := identity(t, st, rs.URL, name)
		if _, err := mesh.Found(st, id, name, 1); err != nil {
			t.Fatal(err)
		}
		if direct {
			return startWith(t, ctx, rs, st, func(o *Options) {
				o.DirectListen = "127.0.0.1:0"
				o.InterfaceAddrs = noInterfaces
			})
		}
		return start(t, ctx, rs, st, nil)
	}
	a, b, c := solo("a", false), solo("b", true), solo("c", false)
	cj, err := Dial(c.st)
	if err != nil {
		t.Fatal(err)
	}
	defer cj.Close()
	cj.SetDeadline(time.Now().Add(30 * time.Second))
	if err = cj.Send(Request{Op: "join.code", Address: b.d.DirectAddr(), Name: "c"}); err != nil {
		t.Fatal(err)
	}
	var code struct{ T, Code, Node string }
	if err = cj.Next(&code); err != nil {
		t.Fatal(err)
	}
	var atB codeWatch
	for deadline := time.Now().Add(15 * time.Second); len(atB.Requests) == 0; {
		if err := Call(b.st, Request{Op: "join.code.watch"}, &atB); err != nil {
			t.Fatal(err)
		}
		if time.Now().After(deadline) {
			t.Fatal("c's request never showed at b")
		}
	}
	// b joins a by invite; while that runs, b's person accepts c and c confirms.
	tok := a.invite(t, time.Minute)
	joined := make(chan error, 1)
	go func() { joined <- Call(b.st, Request{Op: "join", Token: tok.String()}, &LsReply{}) }()
	var ans struct{ State string }
	_ = Call(b.st, Request{Op: "join.code.answer", ID: atB.Requests[0].ID, Accept: true}, &ans)
	_ = cj.Send(Request{Op: "confirm"})
	var cls LsReply
	cerr := cj.Next(&cls)
	if err := <-joined; err != nil {
		t.Logf("b's invite join: %v", err)
	}
	if cerr == nil {
		// c may only have joined if b had not started its invite join yet: then b's join must have stopped before its
		// card reached a, so a must not list b as a member.
		if _, inA := a.d.view().MemberByNoise(b.id.NoisePub); inA {
			t.Fatal("b admitted c, yet a admitted b: b's card went out while b was admitting c")
		}
	}
	consistent(t, a, b, c)
}
