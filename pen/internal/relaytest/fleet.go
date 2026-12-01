package relaytest

import (
	"bufio"
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// MaxFleet is the largest fleet a mesh of the shared epoch holds (ADR-0026 shares): the founder's 256 admits plus
// 16 admits under each of the 15 lineages they start, less the node under test.
const MaxFleet = 1 + mesh.FounderAdmits + (mesh.MaxLineages-1)*mesh.ShareAdmits - 1

// Fleet is the relay test mode's fake devices (GOAT 2 PART4 R-A "200 fake devices"): N members of one signed mesh
// of the shared epoch, each with its own keys and an authenticated uplink, plus a node under test admitted in the
// same mesh whose home StartFleet can write. Fake members only answer: they accept a member's mesh session and serve
// mesh sync from one record set they share, and accept a member's service stream (piped to an address from
// ServiceMap, or ended). They start nothing themselves, so what a harness counts is the node under test's traffic.
type Fleet struct {
	MeshID   string
	Members  []*ident.Identity // the fake members; Members[0] founded the mesh
	Observed *ident.Identity   // the node under test

	store   *mesh.Store
	log     *EventLog
	service map[string]string // fake member nodeId, "#<i>" or "*" -> address
	index   map[string]int    // fake member nodeId -> i, its 1-based place in Members
	uplinks []*relay.Uplink
	wg      sync.WaitGroup
}

// FleetOptions configures StartFleet.
type FleetOptions struct {
	// Home, when set, is the node under test's state folder: StartFleet writes its identity (or uses the one there),
	// mesh.json and config.json naming relayURL, so goat2-pen --home Home starts as a member of the fleet's mesh.
	Home string
	// Name is the node under test's name ("observed" when empty).
	Name string
	// Log receives the fake members' events (nil: none).
	Log *EventLog
	// ServiceMap maps a fake member to the address its service streams are piped to (host:port for TCP, or a path
	// for a unix socket): by its nodeId, by "#<i>" for Members[i-1] (creation order, so a harness can map members
	// before their ids exist; WriteMembers lists them), or "*" for all; that is also the order of precedence. A
	// member with no entry ends each service stream it accepts.
	ServiceMap map[string]string
}

// StartFleet builds the mesh and starts n fake members' uplinks at relayURL; Close stops them.
func StartFleet(ctx context.Context, relayURL string, n int, opt FleetOptions) (*Fleet, error) {
	if n < 1 || n > MaxFleet {
		return nil, fmt.Errorf("relaytest: a fleet has 1 to %d members, not %d", MaxFleet, n)
	}
	name := opt.Name
	if name == "" {
		name = "observed"
	}
	if !ident.ValidName(name) {
		return nil, fmt.Errorf("relaytest: %q is not a node name", name)
	}
	f := &Fleet{log: opt.Log, service: opt.ServiceMap}
	for k := range opt.ServiceMap {
		if i, ok := memberKey(k); ok && (i < 1 || i > n) {
			return nil, fmt.Errorf("relaytest: service map entry %s names no member of %d", k, n)
		}
	}
	var st *state.Store
	var err error
	if opt.Home != "" {
		if st, err = state.OpenDir(opt.Home); err != nil {
			return nil, err
		}
		if f.Observed, _, err = st.EnsureIdentity(); err != nil {
			return nil, err
		}
	} else if f.Observed, err = ident.Generate(nil); err != nil {
		return nil, err
	}
	for i := 0; i < n; i++ {
		id, err := ident.Generate(nil)
		if err != nil {
			return nil, err
		}
		f.Members = append(f.Members, id)
	}
	f.index = make(map[string]int, n)
	for i, id := range f.Members {
		f.index[id.NodeID()] = i + 1
	}
	if err := f.build(name); err != nil {
		return nil, err
	}
	if st != nil {
		js, err := mesh.FromJoin(st, f.MeshID, f.store.Records())
		if err != nil {
			return nil, err
		}
		js.SetSelf(ident.B64.EncodeToString(f.Observed.SignPub))
		if err := js.Save(); err != nil {
			return nil, err
		}
		var cfg state.Config
		cfg.Name = name
		cfg.SetRelays([]string{relayURL})
		if err := st.SaveConfig(cfg); err != nil {
			return nil, err
		}
	}
	for _, id := range f.Members {
		u := relay.NewUplink(relayURL, id)
		u.Logf = func(string, ...any) {}
		f.uplinks = append(f.uplinks, u)
		f.wg.Add(2)
		go func() { defer f.wg.Done(); u.Run(ctx) }()
		go func() { defer f.wg.Done(); f.serve(ctx, u, id) }()
	}
	return f, nil
}

// build signs the mesh: Members[0] founds it, admits the node under test and up to 63 more members spread over the
// 15 lineages, and the first member of each lineage admits up to 16 of the rest.
func (f *Fleet) build(name string) error {
	at := time.Now().UnixMilli()
	founder := f.Members[0]
	s, err := mesh.FoundV(mesh.EpochShared, nil, founder, "fake-000", at)
	if err != nil {
		return err
	}
	f.store, f.MeshID = s, s.MeshID
	type pending struct {
		id   *ident.Identity
		name string
	}
	todo := []pending{{f.Observed, name}}
	for i, id := range f.Members[1:] {
		todo = append(todo, pending{id, fmt.Sprintf("fake-%03d", i+1)})
	}
	heads := map[int]*ident.Identity{}
	under := map[int]int{}
	// Store.Append counts from the store's own signer (the founder); other signers' admits are signed here with
	// their own counters over the latest record and, in the shared epoch, their own previous record by name.
	counters := map[string]uint64{}
	ownLast := map[string]string{}
	last := ""
	for _, r := range s.Records() {
		last = r.Hash
	}
	for i, p := range todo {
		inviter, nonce := founder, ""
		if i < mesh.FounderAdmits {
			// The founder's admits start lineages 1..15 in turn, so every lineage has a member to admit more.
			if nonce, err = nonceFor(1 + i%(mesh.MaxLineages-1)); err != nil {
				return err
			}
		} else {
			l := 1 + (i-mesh.FounderAdmits)%(mesh.MaxLineages-1)
			for under[l] >= mesh.ShareAdmits {
				l = l%(mesh.MaxLineages-1) + 1
			}
			under[l]++
			inviter = heads[l]
			if inviter == nil {
				return fmt.Errorf("relaytest: lineage %d has no fake member to admit %s", l, p.name)
			}
			if nonce, err = nonceFor(0); err != nil {
				return err
			}
		}
		card, err := mesh.MakeCard(p.id, f.MeshID, inviter.NodeID(), nonce, p.name)
		if err != nil {
			return err
		}
		var r *mesh.Record
		if inviter == founder {
			r, err = s.Append(inviter, mesh.TypeAdmit, at, mesh.Fields{Card: card})
		} else {
			k := inviter.NodeID()
			counters[k]++
			prev := []string{last}
			if own := ownLast[k]; own != "" && own != last {
				prev = append(prev, own)
				slices.Sort(prev)
			}
			r, err = mesh.SignV(mesh.EpochShared, inviter, f.MeshID, mesh.TypeAdmit, counters[k], prev, at, mesh.Fields{Card: card})
			if err == nil {
				ownLast[k] = r.Hash
				var stored []*mesh.Record
				if stored, err = s.Merge([]*mesh.Record{r}); err == nil && len(stored) != 1 {
					err = fmt.Errorf("relaytest: admit of %s by %s was not stored", p.name, k)
				}
			}
		}
		if err != nil {
			return err
		}
		last = r.Hash
		if i < mesh.FounderAdmits {
			// Lineage heads are fake members: the node under test signs nothing it did not write itself.
			if l := mesh.NonceLineage(nonce); heads[l] == nil && p.id != f.Observed {
				heads[l] = p.id
			}
		}
	}
	if got, want := len(s.View().Members), len(f.Members)+1; got != want {
		return fmt.Errorf("relaytest: the fleet's mesh has %d members, want %d", got, want)
	}
	return nil
}

// nonceFor draws an invite nonce whose founder admit starts lineage l (any nonce when l is 0).
func nonceFor(l int) (string, error) {
	b := make([]byte, 16)
	for {
		if _, err := rand.Read(b); err != nil {
			return "", err
		}
		n := ident.B64.EncodeToString(b)
		if l == 0 || mesh.NonceLineage(n) == l {
			return n, nil
		}
	}
}

// NodeIDs lists the fake members' node ids.
func (f *Fleet) NodeIDs() []string {
	out := make([]string, len(f.Members))
	for i, id := range f.Members {
		out[i] = id.NodeID()
	}
	return out
}

// WriteMembers writes path with one "<i> <nodeId>" line per fake member, i from 1 in creation order (the "#<i>"
// keys of a service map); it replaces path in one rename.
func (f *Fleet) WriteMembers(path string) error {
	var b strings.Builder
	for i, id := range f.Members {
		fmt.Fprintf(&b, "%d %s\n", i+1, id.NodeID())
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, []byte(b.String()), 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

// memberKey reads a "#<i>" service map key.
func memberKey(k string) (int, bool) {
	if !strings.HasPrefix(k, "#") {
		return 0, false
	}
	i, err := strconv.Atoi(k[1:])
	if err != nil || k[1:] != strconv.Itoa(i) {
		return -1, true
	}
	return i, true
}

// WaitReady returns once every fake member's uplink is authenticated at rs and logs {"ev":"members_ready","n":N}.
func (f *Fleet) WaitReady(ctx context.Context, rs *Server) error {
	for _, id := range f.Members {
		if err := rs.WaitOnline(ctx, id.NodeID()); err != nil {
			return err
		}
	}
	f.log.Emit("members_ready", "n", len(f.Members), "mesh", f.MeshID, "observed", f.Observed.NodeID())
	return nil
}

// Close waits for the fake members to stop; cancel StartFleet's context first.
func (f *Fleet) Close() { f.wg.Wait() }

func (f *Fleet) serve(ctx context.Context, u *relay.Uplink, id *ident.Identity) {
	for {
		c, err := u.Accept(ctx)
		if err != nil {
			return
		}
		f.wg.Add(1)
		go func() { defer f.wg.Done(); f.answer(ctx, c, id) }()
	}
}

var errNotAdmitted = &relay.CloseError{Code: wire.CodeNotAdmitted}

// answer takes one session: a member's mesh sync or service stream.
func (f *Fleet) answer(ctx context.Context, c relay.Conn, id *ident.Identity) {
	var sid uint32
	if s, ok := c.(interface{ SID() uint32 }); ok {
		sid = s.SID()
	}
	var from mesh.Member
	sec, err := session.Respond(ctx, c, id, id.NodeID(), func(kind byte, remote []byte, p session.Payload) ([]byte, error) {
		m, ok := f.store.View().MemberByNoise(remote)
		if !ok || kind != session.KindSession || p.Stream != "mesh" && p.Stream != "service" {
			return nil, errNotAdmitted
		}
		from = m
		return nil, nil
	})
	if err != nil {
		f.log.Emit("session_refused", "to", id.NodeID(), "sid", sid, "code", relay.CodeOf(err))
		return
	}
	to := id.NodeID()
	if sec.Payload.Stream == "mesh" {
		f.log.Emit("session_open", "stream", "mesh", "from", from.NodeID, "to", to, "sid", sid)
		sctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
		var merged int
		err := mesh.SyncRespondAs(sctx, sec, f.store, func(added []*mesh.Record) error { merged += len(added); return nil }, nil, mesh.VersionShared)
		cancel()
		code := wire.CodeNormal
		if err != nil {
			code = wire.CodeTimeout
		}
		sec.Close(code)
		f.log.Emit("session_close", "stream", "mesh", "from", from.NodeID, "to", to, "sid", sid, "merged", merged, "ok", err == nil)
		return
	}
	f.serveService(ctx, sec, from.NodeID, to, sid)
}

// serveService pipes a service stream to the mapped address, or ends it (as a node with no registration does).
func (f *Fleet) serveService(ctx context.Context, sec *session.Secure, from, to string, sid uint32) {
	name := sec.Payload.Name
	f.log.Emit("service_open", "from", from, "to", to, "sid", sid, "name", name)
	addr := f.service[to]
	if addr == "" {
		addr = f.service["#"+strconv.Itoa(f.index[to])]
	}
	if addr == "" {
		addr = f.service["*"]
	}
	var in, out atomic.Int64
	result := "ended"
	if addr == "" {
		sec.Close(wire.CodeOffline)
	} else {
		network := "tcp"
		if strings.HasPrefix(addr, "/") {
			network = "unix"
		}
		var d net.Dialer
		dctx, cancel := context.WithTimeout(ctx, 10*time.Second)
		conn, err := d.DialContext(dctx, network, addr)
		cancel()
		if err != nil {
			sec.Close(wire.CodeOffline)
			result = "dial failed"
		} else {
			closeWrite := func() error {
				if cw, ok := conn.(interface{ CloseWrite() error }); ok {
					return cw.CloseWrite()
				}
				return nil
			}
			err = stream.Splice(ctx, sec, countReader{conn, &out}, countWriter{conn, &in}, closeWrite)
			conn.Close()
			result = "piped"
			if err != nil && !stream.Delivered(err) {
				result = "cut"
			}
		}
	}
	f.log.Add("service_bytes_in", in.Load())
	f.log.Add("service_bytes_out", out.Load())
	f.log.Emit("service_close", "from", from, "to", to, "sid", sid, "name", name, "result", result, "bytes_in", in.Load(), "bytes_out", out.Load())
}

// countReader counts what the mapped program sent toward the caller; countWriter what the caller sent to it.
type countReader struct {
	r io.Reader
	n *atomic.Int64
}

func (c countReader) Read(p []byte) (int, error) {
	n, err := c.r.Read(p)
	c.n.Add(int64(n))
	return n, err
}

type countWriter struct {
	w io.Writer
	n *atomic.Int64
}

func (c countWriter) Write(p []byte) (int, error) {
	n, err := c.w.Write(p)
	c.n.Add(int64(n))
	return n, err
}

// ReadServiceMap reads a -service-map file: one "<nodeId|#i|*> <address>" per line. A line whose first word starts
// with "#" not followed by a digit is a comment, as is anything from a word starting with "#" after the address.
func ReadServiceMap(path string) (map[string]string, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	out := map[string]string{}
	sc := bufio.NewScanner(file)
	for line := 1; sc.Scan(); line++ {
		fields := strings.Fields(sc.Text())
		for j := 1; j < len(fields); j++ {
			if strings.HasPrefix(fields[j], "#") {
				fields = fields[:j]
				break
			}
		}
		if len(fields) == 0 || strings.HasPrefix(fields[0], "#") && (len(fields[0]) == 1 || fields[0][1] < '0' || fields[0][1] > '9') {
			continue
		}
		i, indexed := memberKey(fields[0])
		if len(fields) != 2 || indexed && i < 1 || !indexed && fields[0] != "*" && !ident.ValidNodeID(fields[0]) {
			return nil, fmt.Errorf("%s:%d: want \"<nodeId|#i|*> <address>\"", path, line)
		}
		out[fields[0]] = fields[1]
	}
	if err := sc.Err(); err != nil {
		return nil, err
	}
	if len(out) == 0 {
		return nil, errors.New(path + ": no entries")
	}
	return out, nil
}
