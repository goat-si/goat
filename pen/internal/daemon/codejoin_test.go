package daemon

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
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
