package daemon

import (
	"context"
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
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
			b := startWithDaemon(t, ctx, rs, bst, func(*Options) {}, func(d *Daemon) {
				d.allowLoopbackCodeJoin = true
			})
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
	watch, err := Dial(a.st)
	if err != nil {
		t.Fatal(err)
	}
	defer watch.Close()
	watch.SetDeadline(time.Now().Add(15 * time.Second))
	if err := watch.Send(Request{Op: "join.code.watch"}); err != nil {
		t.Fatal(err)
	}
	var w codeWatch
	if err := watch.Next(&w); err != nil {
		t.Fatal(err)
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
		for len(w.Requests) != i+1 {
			if err := watch.Next(&w); err != nil {
				t.Fatal(err)
			}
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
		d.allowLoopbackCodeJoin = true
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
	b := startWithDaemon(t, ctx, rs, bst, func(*Options) {}, func(d *Daemon) {
		d.allowLoopbackCodeJoin = true
	})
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
			return startWithDaemon(t, ctx, rs, st, func(o *Options) {
				o.DirectListen = "127.0.0.1:0"
				o.InterfaceAddrs = noInterfaces
			}, func(d *Daemon) {
				d.allowLoopbackCodeJoin = true
			})
		}
		return startWithDaemon(t, ctx, rs, st, func(*Options) {}, func(d *Daemon) {
			d.allowLoopbackCodeJoin = true
		})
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
	b := startWithDaemon(t, ctx, rs, bst, func(*Options) {}, func(d *Daemon) {
		d.allowLoopbackCodeJoin = true
	})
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
			return startWithDaemon(t, ctx, rs, st, func(o *Options) {
				o.DirectListen = "127.0.0.1:0"
				o.InterfaceAddrs = noInterfaces
			}, func(d *Daemon) {
				d.allowLoopbackCodeJoin = true
			})
		}
		return startWithDaemon(t, ctx, rs, st, func(*Options) {}, func(d *Daemon) {
			d.allowLoopbackCodeJoin = true
		})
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

func TestCodeJoinPreHelloStarvationBlocked(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")

	watch, err := Dial(a.st)
	if err != nil {
		t.Fatal(err)
	}
	defer watch.Close()
	watch.SetDeadline(time.Now().Add(15 * time.Second))
	if err := watch.Send(Request{Op: "join.code.watch"}); err != nil {
		t.Fatal(err)
	}
	var w codeWatch
	if err := watch.Next(&w); err != nil {
		t.Fatal(err)
	}

	open := func(id *ident.Identity, name string) (*session.Secure, error) {
		conn, err := relay.DialDirect(ctx, directURL(a), a.d.NodeID())
		if err != nil {
			return nil, err
		}
		return session.Initiate(ctx, conn, session.KindSession, a.d.NodeID(), a.id.NoisePub, id, nil, session.Payload{V: 1, Stream: "join-code", Name: name})
	}

	// Open 4 silent pre-hello connections that never send "hello".
	var silent []*session.Secure
	defer func() {
		for _, s := range silent {
			s.Close(wire.CodeNormal)
		}
	}()
	for i := 0; i < 4; i++ {
		id, _ := ident.Generate(nil)
		sec, err := open(id, "silent")
		if err != nil {
			t.Fatalf("silent[%d]: %v", i, err)
		}
		silent = append(silent, sec)
	}

	// A legitimate joiner must not be starved by silent pre-hello slots.
	legitID, _ := ident.Generate(nil)
	legit, err := open(legitID, "legit")
	if err != nil {
		t.Fatalf("legitimate joiner starved by silent pre-hello connections: %v", err)
	}
	defer legit.Close(wire.CodeNormal)
	if err := (&mesh.Lines{L: legit}).Write(mesh.Msg{T: "hello", SignPub: ident.B64.EncodeToString(legitID.SignPub)}); err != nil {
		t.Fatal(err)
	}
	if err := watch.Next(&w); err != nil {
		t.Fatal(err)
	}
	if len(w.Requests) != 1 || w.Requests[0].Name != "legit" {
		t.Fatalf("watch = %+v, want 1 visible request named legit", w.Requests)
	}
}

func TestCodeJoinSSRFBlocksLoopbackHTTP(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	b := founder(t, ctx, rs, "joiner", nil)

	var hit atomic.Bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hit.Store(true)
		http.Error(w, "should not be contacted", http.StatusTeapot)
	}))
	defer srv.Close()

	var reply struct{ T string }
	err := Call(b.st, Request{Op: "join.code", Address: srv.Listener.Addr().String(), Name: "joiner"}, &reply)
	if err == nil {
		t.Fatal("expected loopback code-join target to be rejected")
	}
	if hit.Load() {
		t.Fatalf("SSRF: controlJoinCode contacted loopback HTTP server %s (err=%v)", srv.Listener.Addr(), err)
	}
}

func TestCodeJoinSilentPreHelloTimesOut(t *testing.T) {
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
		o.CodeJoinTTL = 10 * time.Minute
		o.CodeJoinHelloTimeout = 150 * time.Millisecond
	})

	peerID, _ := ident.Generate(nil)
	conn, err := relay.DialDirect(ctx, directURL(a), a.d.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	sec, err := session.Initiate(ctx, conn, session.KindSession, a.d.NodeID(), a.id.NoisePub, peerID, nil, session.Payload{V: 1, Stream: "join-code", Name: "silent"})
	if err != nil {
		t.Fatal(err)
	}
	defer sec.Close(wire.CodeNormal)

	rctx, rcancel := context.WithTimeout(ctx, 5*time.Second)
	defer rcancel()
	if _, err := sec.Recv(rctx); relay.CodeOf(err) != wire.CodeTimeout {
		t.Fatalf("silent pre-hello session: got %v, want close %d (timeout)", err, wire.CodeTimeout)
	}

	deadline := time.Now().Add(5 * time.Second)
	for {
		a.d.codeJoins.mu.Lock()
		n := len(a.d.codeJoins.pending)
		a.d.codeJoins.mu.Unlock()
		if n == 0 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("timed-out pre-hello slot was not cleaned up (%d pending)", n)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

type fakeCodeJoinConn struct {
	peerKey string
	mu      sync.Mutex
	closed  uint16
}

func (f *fakeCodeJoinConn) Send([]byte) error                    { return nil }
func (f *fakeCodeJoinConn) Recv(context.Context) ([]byte, error) { return nil, relay.ErrClosed }
func (f *fakeCodeJoinConn) Close(code uint16) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.closed == 0 {
		f.closed = code
	}
	return nil
}
func (f *fakeCodeJoinConn) Relay() string   { return relay.DirectLabel }
func (f *fakeCodeJoinConn) PeerKey() string { return f.peerKey }
func (f *fakeCodeJoinConn) closedCode() uint16 {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.closed
}

func TestCodeJoinPreHelloPerSourceAndGlobalLRUEviction(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := directFounder(t, ctx, rs, "a")

	reserve := func(peerKey, name string) (*codeJoinRequest, *fakeCodeJoinConn, error) {
		id, _ := ident.Generate(nil)
		fc := &fakeCodeJoinConn{peerKey: peerKey}
		r, err := a.d.reserveCodeJoin(id.NoisePub, name, fc)
		return r, fc, err
	}

	// Fill all 4 pre-hello slots from 4 distinct source IPs.
	r1, c1, err := reserve("10.0.0.1", "p1")
	if err != nil {
		t.Fatal(err)
	}
	r2, c2, err := reserve("10.0.0.2", "p2")
	if err != nil {
		t.Fatal(err)
	}
	r3, c3, err := reserve("10.0.0.3", "p3")
	if err != nil {
		t.Fatal(err)
	}
	r4, c4, err := reserve("10.0.0.4", "p4")
	if err != nil {
		t.Fatal(err)
	}

	// A 5th distinct source evicts the oldest pre-hello (c1) via LRU with CodeCaps.
	r5, c5, err := reserve("10.0.0.5", "p5")
	if err != nil {
		t.Fatalf("5th distinct source should evict oldest pre-hello: %v", err)
	}
	if got := c1.closedCode(); got != wire.CodeCaps {
		t.Fatalf("oldest pre-hello close code = %d, want %d", got, wire.CodeCaps)
	}
	if c2.closedCode() != 0 || c3.closedCode() != 0 || c4.closedCode() != 0 || c5.closedCode() != 0 {
		t.Fatalf("unexpected eviction of newer pre-hello slots")
	}

	// A second pre-hello from the same source (10.0.0.2) evicts its own prior slot (c2), leaving c3/c4/c5 intact.
	r2b, c2b, err := reserve("10.0.0.2", "p2b")
	if err != nil {
		t.Fatalf("same-source replacement failed: %v", err)
	}
	if got := c2.closedCode(); got != wire.CodeCaps {
		t.Fatalf("same-source prior pre-hello close code = %d, want %d", got, wire.CodeCaps)
	}
	if c3.closedCode() != 0 || c4.closedCode() != 0 || c5.closedCode() != 0 || c2b.closedCode() != 0 {
		t.Fatalf("same-source cap should not evict other sources")
	}

	// Mark the 4 active entries ready (UI-visible). A 5th reservation must fail with CodeCaps and evict none.
	a.d.codeJoins.mu.Lock()
	for _, r := range []*codeJoinRequest{r3, r4, r5, r2b} {
		r.ready = true
	}
	a.d.codeJoins.mu.Unlock()

	if _, _, err := reserve("10.0.0.6", "p6"); relay.CodeOf(err) != wire.CodeCaps {
		t.Fatalf("5th when 4 ready: got %v, want %d", err, wire.CodeCaps)
	}
	if c3.closedCode() != 0 || c4.closedCode() != 0 || c5.closedCode() != 0 || c2b.closedCode() != 0 {
		t.Fatalf("ready UI-visible slots must never be evicted")
	}

	// Removing already-evicted slots is a safe no-op.
	a.d.removeCodeJoin(r1)
	a.d.removeCodeJoin(r2)
	for _, r := range []*codeJoinRequest{r3, r4, r5, r2b} {
		a.d.removeCodeJoin(r)
	}
}

func TestValidateCodeJoinAddress(t *testing.T) {
	allowed := []string{
		"100.64.0.1:47021",
		"100.100.1.2:47021",
		"100.127.255.254:47021",
		"10.0.0.1:47021",
		"10.255.255.254:47022",
		"172.16.0.1:47021",
		"172.31.255.254:47021",
		"192.168.1.20:47021",
		"[fc00::1]:47021",
		"[fd7a:115c:a1e0::1]:47021",
	}
	for _, addr := range allowed {
		got, err := validateCodeJoinAddress(addr, false)
		if err != nil {
			t.Errorf("validateCodeJoinAddress(%q, false) unexpected error: %v", addr, err)
		}
		if got != addr {
			t.Errorf("validateCodeJoinAddress(%q, false) = %q, want %q", addr, got, addr)
		}
	}

	blocked := []string{
		// Loopback
		"127.0.0.1:47021",
		"127.1.2.3:80",
		"[::1]:47021",
		// Unspecified & RFC 1122 0/8
		"0.0.0.0:47021",
		"0.1.2.3:80",
		"[::]:47021",
		// Link-local & cloud metadata (IMDS)
		"169.254.169.254:80",
		"169.254.0.1:47021",
		"169.254.170.2:80",
		"[fe80::1]:47021",
		"[fe80::1%en0]:47021",
		// Multicast & broadcast
		"224.0.0.1:47021",
		"239.255.255.250:1900",
		"[ff02::1]:47021",
		"[ff01::1]:47021",
		"255.255.255.255:47021",
		// Public routed & boundary IPs outside CGNAT/RFC1918
		"8.8.8.8:80",
		"1.1.1.1:47021",
		"93.184.216.34:47021",
		"100.63.255.254:47021",
		"100.128.0.1:47021",
		"172.15.255.254:47021",
		"172.32.0.1:47021",
		"[2001:4860:4860::8888]:47021",
		// IPv4-mapped IPv6 & zoned ULA
		"[::ffff:127.0.0.1]:80",
		"[::ffff:169.254.169.254]:80",
		"[::ffff:10.0.0.1]:47021",
		"[::ffff:8.8.8.8]:80",
		"[fd00::1%en0]:47021",
		// Invalid ports, hostnames, URL syntax
		"10.0.0.1:0",
		"10.0.0.1",
		"localhost:47021",
		"example.com:47021",
		"10.0.0.1:47021/path",
		"user@10.0.0.1:47021",
	}
	for _, addr := range blocked {
		if got, err := validateCodeJoinAddress(addr, false); err == nil {
			t.Errorf("validateCodeJoinAddress(%q, false) = %q, want error", addr, got)
		}
	}

	// Test-only loopback override admits loopback only and still rejects IMDS/link-local/unspecified/public/mapped IPs.
	for _, addr := range []string{"127.0.0.1:47021", "[::1]:47021"} {
		if _, err := validateCodeJoinAddress(addr, true); err != nil {
			t.Errorf("validateCodeJoinAddress(%q, true) unexpected error: %v", addr, err)
		}
	}
	for _, addr := range []string{"169.254.169.254:80", "[fe80::1]:47021", "0.0.0.0:47021", "8.8.8.8:80", "[::ffff:127.0.0.1]:80"} {
		if got, err := validateCodeJoinAddress(addr, true); err == nil {
			t.Errorf("validateCodeJoinAddress(%q, true) = %q, want error", addr, got)
		}
	}
}

func TestCodeJoinSSRFBlockedAndAllowedDialTargets(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	var dialedMu sync.Mutex
	var dialed []string
	errSentinel := errors.New("test-dial-intercepted")

	st := shortDir(t)
	id := identity(t, st, rs.URL, "joiner")
	if _, err := mesh.Found(st, id, "joiner", 1); err != nil {
		t.Fatal(err)
	}
	b := startWithDaemon(t, ctx, rs, st, func(*Options) {}, func(d *Daemon) {
		d.codeJoinDial = func(ctx context.Context, network, addr string) (net.Conn, error) {
			dialedMu.Lock()
			dialed = append(dialed, addr)
			dialedMu.Unlock()
			return nil, errSentinel
		}
	})

	blockedTargets := []string{
		"127.0.0.1:47021",
		"[::1]:47021",
		"169.254.169.254:80",
		"[fe80::1]:47021",
		"0.0.0.0:47021",
		"[::]:47021",
		"224.0.0.1:47021",
		"8.8.8.8:80",
		"[2001:4860:4860::8888]:47021",
		"[::ffff:127.0.0.1]:80",
		"[::ffff:169.254.169.254]:80",
	}
	for _, target := range blockedTargets {
		var reply struct{ T string }
		err := Call(b.st, Request{Op: "join.code", Address: target, Name: "joiner"}, &reply)
		if err == nil {
			t.Fatalf("blocked target %q unexpectedly succeeded", target)
		}
		if strings.Contains(err.Error(), errSentinel.Error()) {
			t.Fatalf("blocked target %q reached dialer!", target)
		}
	}
	dialedMu.Lock()
	if len(dialed) != 0 {
		t.Fatalf("blocked targets invoked dialer: %v", dialed)
	}
	dialedMu.Unlock()

	allowedTargets := []string{
		"100.64.1.2:47021",
		"10.0.0.5:47021",
		"172.16.0.9:47021",
		"192.168.1.20:47021",
		"[fd7a:115c:a1e0::1]:47021",
	}
	for _, target := range allowedTargets {
		var reply struct{ T string }
		err := Call(b.st, Request{Op: "join.code", Address: target, Name: "joiner"}, &reply)
		if err == nil || !strings.Contains(err.Error(), errSentinel.Error()) {
			t.Fatalf("allowed target %q: got err=%v, want sentinel dial error", target, err)
		}
	}
	dialedMu.Lock()
	defer dialedMu.Unlock()
	if len(dialed) != len(allowedTargets) {
		t.Fatalf("dialed %v, want %v", dialed, allowedTargets)
	}
	for i, want := range allowedTargets {
		if dialed[i] != want {
			t.Fatalf("dialed[%d] = %q, want %q", i, dialed[i], want)
		}
	}
}
