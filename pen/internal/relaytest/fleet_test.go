package relaytest

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
)

// The largest fleet fits the shared epoch's shares: every fake member and the node under test are members.
func TestTheLargestFleetIsOneSignedMeshWithEveryMember(t *testing.T) {
	f := &Fleet{}
	var err error
	if f.Observed, err = ident.Generate(nil); err != nil {
		t.Fatal(err)
	}
	for range MaxFleet {
		id, err := ident.Generate(nil)
		if err != nil {
			t.Fatal(err)
		}
		f.Members = append(f.Members, id)
	}
	if err := f.build("observed"); err != nil {
		t.Fatal(err)
	}
	if MaxFleet < 200 {
		t.Fatalf("MaxFleet %d is below the 200 fake devices PART4 asks for", MaxFleet)
	}
	// A node that loads the records from scratch (a joiner) computes the same members.
	s, err := mesh.FromJoin(nil, f.MeshID, f.store.Records())
	if err != nil {
		t.Fatal(err)
	}
	if got := len(s.View().Members); got != MaxFleet+1 {
		t.Fatalf("a joiner sees %d members, want %d", got, MaxFleet+1)
	}
	// The node under test signs nothing: every record it holds at start is a fake member's.
	observed := ident.B64.EncodeToString(f.Observed.SignPub)
	for _, r := range f.store.Records() {
		if r.B.By == observed {
			t.Fatalf("the node under test signed a %s record", r.B.Type)
		}
	}
}

// syncBuffer is an io.Writer safe for the log's concurrent use and the test's reads.
type syncBuffer struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuffer) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *syncBuffer) events(t *testing.T) []map[string]any {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []map[string]any
	sc := bufio.NewScanner(bytes.NewReader(s.b.Bytes()))
	for sc.Scan() {
		var m map[string]any
		if err := json.Unmarshal(sc.Bytes(), &m); err != nil {
			t.Fatalf("event line %q: %v", sc.Text(), err)
		}
		out = append(out, m)
	}
	return out
}

func echoServer(t *testing.T) string {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				io.Copy(c, c)
				c.(*net.TCPConn).CloseWrite()
			}()
		}
	}()
	return ln.Addr().String()
}

// The node under test, started from the written home, syncs with a fake member over the relay, and its service
// stream reaches the mapped program; every step is in the event log, and a stranger is refused.
func TestAFleetAnswersTheNodeUnderTestAndLogsEachEvent(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := New()
	defer rs.Close()
	var buf syncBuffer
	rs.Log = NewEventLog(&buf)
	home := t.TempDir()
	fctx, stop := context.WithCancel(ctx)
	f, err := StartFleet(fctx, rs.URL, 12, FleetOptions{Home: home, Name: "box", Log: rs.Log, ServiceMap: map[string]string{"*": echoServer(t)}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { stop(); f.Close() }()
	if err := f.WaitReady(ctx, rs); err != nil {
		t.Fatal(err)
	}

	st, err := state.OpenDir(home)
	if err != nil {
		t.Fatal(err)
	}
	id, err := st.LoadIdentity()
	if err != nil || id.NodeID() != f.Observed.NodeID() {
		t.Fatalf("home identity %v, %v", id, err)
	}
	cfg, err := st.LoadConfig()
	if err != nil || cfg.Name != "box" || len(cfg.RelayList()) != 1 || cfg.RelayList()[0] != rs.URL {
		t.Fatalf("home config %+v, %v", cfg, err)
	}
	ms, err := mesh.Load(st)
	if err != nil {
		t.Fatal(err)
	}
	if got := len(ms.View().Members); got != 13 {
		t.Fatalf("the home's mesh has %d members, want 13", got)
	}

	target := f.Members[5]
	open := func(as *ident.Identity, p session.Payload) (*session.Secure, error) {
		conn, err := relay.Dial(ctx, rs.URL, target.NodeID())
		if err != nil {
			return nil, err
		}
		return session.Initiate(ctx, conn, session.KindSession, target.NodeID(), target.NoisePub, as, nil, p)
	}
	sec, err := open(id, session.Payload{V: 1, Stream: "mesh"})
	if err != nil {
		t.Fatal(err)
	}
	if err := mesh.SyncInitiateAs(ctx, sec, ms, func([]*mesh.Record) error { return nil }, nil, mesh.VersionShared); err != nil {
		t.Fatal(err)
	}
	sec.Close(0)

	sec, err = open(id, session.Payload{V: 1, Stream: "service", Name: "goat2"})
	if err != nil {
		t.Fatal(err)
	}
	var got bytes.Buffer
	if err := stream.Splice(ctx, sec, strings.NewReader("mesh_hello"), &got, nil); err != nil {
		t.Fatal(err)
	}
	if got.String() != "mesh_hello" {
		t.Fatalf("the mapped program answered %q", got.String())
	}

	stranger, _ := ident.Generate(nil)
	if _, err := open(stranger, session.Payload{V: 1, Stream: "mesh"}); err == nil {
		t.Fatal("a stranger's mesh session was admitted")
	}

	// The fake members log their close after the caller's end; wait for it.
	want := map[string]bool{"members_ready": false, "session_close": false, "service_close": false, "session_refused": false, "socket_open": false, "msg": false, "uplink": false}
	deadline := time.Now().Add(10 * time.Second)
	for {
		var last int64 = -1
		for _, e := range buf.events(t) {
			ts := int64(e["ts_ms"].(float64))
			if ts < last {
				t.Fatalf("ts_ms went back: %v", e)
			}
			last = ts
			ev := e["ev"].(string)
			switch ev {
			case "members_ready":
				want[ev] = e["n"].(float64) == 12
			case "session_close":
				want[ev] = want[ev] || e["stream"] == "mesh" && e["from"] == f.Observed.NodeID() && e["to"] == target.NodeID() && e["ok"] == true
			case "service_close":
				want[ev] = want[ev] || e["name"] == "goat2" && e["result"] == "piped" && e["bytes_in"].(float64) == 10 && e["bytes_out"].(float64) == 10
			default:
				if _, ok := want[ev]; ok {
					want[ev] = true
				}
			}
		}
		missing := ""
		for k, ok := range want {
			if !ok {
				missing += " " + k
			}
		}
		if missing == "" {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("events missing:%s", missing)
		}
		time.Sleep(50 * time.Millisecond)
	}
	rs.Log.Summary()
	evs := buf.events(t)
	if s := evs[len(evs)-1]; s["ev"] != "summary" || s["totals"].(map[string]any)["service_close"].(float64) != 1 {
		t.Fatalf("last line %v", s)
	}
}
