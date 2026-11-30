package relaytest

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"os"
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
	// Only member 6 (Members[5], the target below) has a program behind it.
	f, err := StartFleet(fctx, rs.URL, 12, FleetOptions{Home: home, Name: "box", Log: rs.Log, ServiceMap: map[string]string{"#6": echoServer(t)}})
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
	// Member 2 has no entry: it ends the stream.
	target = f.Members[1]
	if sec, err = open(id, session.Payload{V: 1, Stream: "service", Name: "goat2"}); err == nil {
		err = stream.Splice(ctx, sec, strings.NewReader("x"), io.Discard, nil)
	}
	if err == nil {
		t.Fatal("an unmapped member's service stream ended cleanly")
	}
	target = f.Members[5]

	stranger, _ := ident.Generate(nil)
	if _, err := open(stranger, session.Payload{V: 1, Stream: "mesh"}); err == nil {
		t.Fatal("a stranger's mesh session was admitted")
	}

	// The fake members log their close after the caller's end; wait for it.
	want := map[string]bool{"members_ready": false, "session_close": false, "service_close": false, "service_ended": false, "session_refused": false, "socket_open": false, "msg": false, "uplink": false, "sid_both_ways": false, "auth": false, "service_sid": false}
	deadline := time.Now().Add(10 * time.Second)
	for {
		var last int64 = -1
		// A session's client messages and its uplink frames carry the same sid, so a harness pairs requests and answers.
		clientSids, nodeSids := map[float64]bool{}, map[float64]bool{}
		var serviceSid float64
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
				want[ev] = want[ev] || e["name"] == "goat2" && e["to"] == f.Members[5].NodeID() && e["result"] == "piped" && e["bytes_in"].(float64) == 10 && e["bytes_out"].(float64) == 10 && e["sid"].(float64) > 0
				if e["to"] == f.Members[5].NodeID() && e["result"] == "piped" {
					serviceSid = e["sid"].(float64)
				}
				want["service_ended"] = want["service_ended"] || e["to"] == f.Members[1].NodeID() && e["result"] == "ended"
			case "msg":
				want[ev] = true
				if e["node"] == f.Members[5].NodeID() {
					sid := e["sid"].(float64)
					switch {
					case e["role"] == "client" && e["kind"] == "data" && sid > 0:
						clientSids[sid] = true
					case e["role"] == "node" && e["kind"] == "data" && sid > 0:
						nodeSids[sid] = true
					case e["role"] == "node" && e["kind"] == "auth":
						want["auth"] = true
					}
				}
			default:
				if _, ok := want[ev]; ok {
					want[ev] = true
				}
			}
		}
		missing := ""
		for sid := range clientSids {
			if nodeSids[sid] {
				want["sid_both_ways"] = true
			}
		}
		// The service stream's events carry the relay's sid for that session.
		want["service_sid"] = serviceSid > 0 && clientSids[serviceSid] && nodeSids[serviceSid]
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
	if s := evs[len(evs)-1]; s["ev"] != "summary" || s["totals"].(map[string]any)["service_close"].(float64) != 2 {
		t.Fatalf("last line %v", s)
	}
}

// A harness maps members by their place before their ids exist, and reads the ids from WriteMembers' file.
func TestServiceMapsNameMembersByPlaceAndWriteMembersListsThem(t *testing.T) {
	dir := t.TempDir()
	path := dir + "/map.txt"
	text := "# fake remotes\n#1 127.0.0.1:9001\n#12 /tmp/r12.sock  # unix\n* 127.0.0.1:9000\n\n"
	if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
	m, err := ReadServiceMap(path)
	if err != nil || len(m) != 3 || m["#1"] != "127.0.0.1:9001" || m["#12"] != "/tmp/r12.sock" || m["*"] != "127.0.0.1:9000" {
		t.Fatalf("read %v, %v", m, err)
	}
	for _, bad := range []string{"#0 a:1\n", "#01 a:1\n", "nodeid a:1\n", "#1\n"} {
		os.WriteFile(path, []byte(bad), 0o644)
		if _, err := ReadServiceMap(path); err == nil {
			t.Fatalf("%q was taken", bad)
		}
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if _, err := StartFleet(ctx, "http://127.0.0.1:1", 3, FleetOptions{ServiceMap: map[string]string{"#4": "a:1"}}); err == nil {
		t.Fatal("#4 was taken for a fleet of 3")
	}
	f, err := StartFleet(ctx, "http://127.0.0.1:1", 3, FleetOptions{})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { cancel(); f.Close() }()
	if err := f.WriteMembers(dir + "/members.txt"); err != nil {
		t.Fatal(err)
	}
	b, _ := os.ReadFile(dir + "/members.txt")
	want := fmt.Sprintf("1 %s\n2 %s\n3 %s\n", f.Members[0].NodeID(), f.Members[1].NodeID(), f.Members[2].NodeID())
	if string(b) != want {
		t.Fatalf("members file %q, want %q", b, want)
	}
}
