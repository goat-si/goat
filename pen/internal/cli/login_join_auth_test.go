package cli

import (
	"bufio"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Issue #4252: a machine the host approved never finished goat2-pen login. Its relay dials carried the account's
// entitlement, a relay that does not take that entitlement closed them 4401, and the member-list sync read that 4401
// as the host's "not admitted yet": the login waited until its patience ran out, and a fresh login heard "already a
// member" from the host and then failed the same sync.

const joinAuthIssuer = "https://auth.example"

// entitlementRelay runs a relay that checks entitlements signed with pub (kid k1) and lets sockets without one in,
// as a relay that does not require entitlements does. clientDelay holds each client upgrade, so a relay that refuses
// at once answers a path race first.
func entitlementRelay(t *testing.T, pub ed25519.PublicKey, clientDelay time.Duration) *relaytest.Server {
	t.Helper()
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: joinAuthIssuer}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if clientDelay > 0 && strings.HasPrefix(r.URL.Path, "/v1/client/") {
			// discipline-allow: test-fixed-sleep server-side latency injection that orders the relay path race; no result is read after it
			time.Sleep(clientDelay)
		}
		rs.Relay.ServeHTTP(w, r)
	}))
	rs.URL = srv.URL
	t.Cleanup(srv.Close)
	return rs
}

func signJoinEntitlement(t *testing.T, priv ed25519.PrivateKey, relayAllowed bool) string {
	t.Helper()
	now := time.Now()
	e := relayserver.Entitlement{
		AccountID:    "acct_4252",
		Scopes:       []string{"account", "uplink", "client", "relay"},
		Tier:         "free",
		RelayAllowed: relayAllowed,
		ExpiresAt:    now.Add(time.Hour).Unix(),
		Issuer:       joinAuthIssuer,
	}
	if !relayAllowed {
		// The sign-in's pre-register token of an entitled account with a free slot: the node-bound, 10-minute
		// onboarding capability (goat-cloud /v1/device/token).
		id, err := ident.Generate(rand.Reader)
		if err != nil {
			t.Fatal(err)
		}
		e.Scopes, e.NodeID = []string{"account", "onboarding"}, id.NodeID()
		e.IssuedAt, e.ExpiresAt = now.Unix(), now.Add(10*time.Minute).Unix()
	}
	tok, err := relayserver.SignEntitlement(priv, "k1", e)
	if err != nil {
		t.Fatal(err)
	}
	return tok
}

// joinAuth is a host "a" that founded a locked mesh through goat2-pen login, with relays as its relays and a login
// service whose sign-ins carry deviceEnt as the device token's entitlement.
type joinAuth struct {
	ctx   context.Context
	f     *logintest.Server
	a     *state.Store
	wait  *relaytest.Server
	flags func(name string) []string
	tick  chan time.Time
	// nodes stops the daemon the login seam started for a store.
	nodes map[string]func()
}

func newJoinAuth(t *testing.T, deviceEnt string, wait *relaytest.Server, relays ...string) *joinAuth {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	f := logintest.New()
	f.MinPoll = 0
	f.AutoApprove = &login.Account{Sub: "1001", Email: "me@example.com"}
	f.SetEntitlement(deviceEnt)
	// The service has no post-register entitlement: every node's uplink stays anonymous.
	f.SetRefreshEntitlement(func(string, string) (string, int64) { return "", 0 })
	f.Start()
	t.Cleanup(f.Close)
	j := &joinAuth{ctx: ctx, f: f, wait: wait, tick: loginSeams(t, ctx, wait), nodes: map[string]func(){}}
	startDaemon = func(st *state.Store, _ bool, _ io.Writer) error {
		var s daemon.Status
		if daemon.Call(st, daemon.Request{Op: "status"}, &s) == nil {
			return nil
		}
		j.nodes[st.Dir] = runNode(t, ctx, wait, st)
		return nil
	}
	j.flags = func(name string) []string {
		args := []string{"--login-url", f.URL, "--name", name, "--yes", "--no-service"}
		for _, u := range relays {
			args = append(args, "--relay", u)
		}
		return args
	}
	j.a = tmpStore(t)
	t.Setenv("GOAT2_PEN_HOME", j.a.Dir)
	var out, errOut strings.Builder
	if code := RunLogin(j.flags("a"), &out, &errOut); code != 0 {
		t.Fatalf("host login: exit %d: %s", code, errOut.String())
	}
	if !lsOf(t, j.a).Locked {
		t.Fatal("a mesh founded by goat2-pen login starts locked")
	}
	return j
}

// runNode runs st's daemon in process until the returned stop (or the test's end).
func runNode(t *testing.T, ctx context.Context, rs *relaytest.Server, st *state.Store) func() {
	t.Helper()
	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", Ready: func() { close(ready) }, Logf: t.Logf})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	if err := rs.WaitOnline(ctx, d.NodeID()); err != nil {
		t.Fatal(err)
	}
	stopped := false
	stop := func() {
		if !stopped {
			stopped = true
			d.Stop()
			<-done
		}
	}
	t.Cleanup(stop)
	return stop
}

// loginProc is one goat2-pen login run; its context ends with cancel.
type loginProc struct {
	code   chan int
	cancel context.CancelFunc
	out    chan string
	fp     string
	errOut *strings.Builder
}

// startLogin runs goat2-pen login for st; with untilQueued it waits up to 30 s for the fingerprint line a queued
// request prints (fp stays "" when the login ended without one). It fires no retry before that: a retry left in
// the seam's buffer would let the login fetch the member list right after the approval.
func (j *joinAuth) startLogin(t *testing.T, st *state.Store, name string, untilQueued bool) *loginProc {
	t.Helper()
	ctx, cancel := context.WithCancel(j.ctx)
	old := loginContext
	loginContext = func() (context.Context, context.CancelFunc) { return ctx, cancel }
	t.Cleanup(func() { loginContext = old })
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	pr, pw := io.Pipe()
	p := &loginProc{code: make(chan int, 1), cancel: cancel, out: make(chan string, 1), errOut: &strings.Builder{}}
	go func() { c := RunLogin(j.flags(name), pw, p.errOut); pw.Close(); p.code <- c }()
	fps := make(chan string, 1)
	go func() {
		sc := bufio.NewScanner(pr)
		var b strings.Builder
		queued := false
		for sc.Scan() {
			line := sc.Text()
			b.WriteString(line + "\n")
			if v, ok := strings.CutPrefix(strings.TrimSpace(line), "this machine's fingerprint: "); ok && !queued {
				queued = true
				fps <- v
			}
		}
		if !queued {
			close(fps)
		}
		p.out <- b.String()
	}()
	if !untilQueued {
		return p
	}
	deadline := time.After(30 * time.Second)
	for {
		select {
		case p.fp = <-fps:
			return p
		case <-deadline:
			p.cancel()
			code := <-p.code
			t.Fatalf("the joining machine was not queued within 30 s: exit %d:\n%s%s", code, <-p.out, p.errOut.String())
		}
	}
}

// finish fires the login's retries until it ends and returns its exit code and output; a login still running after
// 30 s is ended and reported.
func (j *joinAuth) finish(t *testing.T, p *loginProc) (int, string) {
	t.Helper()
	deadline := time.After(30 * time.Second)
	for {
		select {
		case code := <-p.code:
			return code, <-p.out + p.errOut.String()
		case j.tick <- time.Time{}:
		case <-time.After(20 * time.Millisecond):
		case <-deadline:
			p.cancel()
			<-p.code
			t.Fatalf("the approved machine's login was still waiting 30 s after the approval:\n%s%s", <-p.out, p.errOut.String())
		}
	}
}

func (j *joinAuth) approve(t *testing.T, fp string) {
	t.Helper()
	if fp == "" {
		t.Fatal("the joining machine's request was not queued")
	}
	var ar daemon.ApproveResult
	if err := daemon.Call(j.a, daemon.Request{Op: "approve", Subject: fp}, &ar); err != nil {
		t.Fatal(err)
	}
}

func memberKeys(t *testing.T, st *state.Store) []string {
	t.Helper()
	var keys []string
	for _, m := range lsOf(t, st).Members {
		keys = append(keys, m.SignPub)
	}
	slices.Sort(keys)
	return keys
}

// requireSameMembers checks that a and c both list the two of them, and that the account registered c.
func (j *joinAuth) requireSameMembers(t *testing.T, c *state.Store, out string) {
	t.Helper()
	ka, kc := memberKeys(t, j.a), memberKeys(t, c)
	if len(ka) != 2 || !slices.Equal(ka, kc) {
		t.Fatalf("member lists differ: a %v, c %v; output:\n%s", ka, kc, out)
	}
	if _, nodes := j.f.Registry("1001"); len(nodes) != 2 {
		t.Fatalf("registry lists %d nodes, want a and c; output:\n%s", len(nodes), out)
	}
}

// twoRelaysOneRefusingTheToken is the issue's setup: the account's entitlement goes to every relay, and one relay
// (a relay without an entitlement verifier) closes each socket that carries it with 4401 at once, while the other
// takes it and carries the sessions.
func twoRelaysOneRefusingTheToken(t *testing.T) *joinAuth {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	refusing := relaytest.New()
	t.Cleanup(refusing.Close)
	good := entitlementRelay(t, pub, 300*time.Millisecond)
	return newJoinAuth(t, signJoinEntitlement(t, priv, true), good, refusing.URL, good.URL)
}

func TestAnApprovedMachinesLoginFinishesWhenARelayRefusesItsEntitlement(t *testing.T) {
	j := twoRelaysOneRefusingTheToken(t)
	c := tmpStore(t)
	p := j.startLogin(t, c, "c", true)
	j.approve(t, p.fp)
	code, out := j.finish(t, p)
	if code != 0 || !strings.Contains(out, "member of mesh") {
		t.Fatalf("approved login: exit %d:\n%s", code, out)
	}
	j.requireSameMembers(t, c, out)
}

func TestALoginAfterTheApprovalSyncsTheMemberListInsteadOfEndingInAlreadyAMember(t *testing.T) {
	for _, restartHost := range []bool{false, true} {
		name := "login again"
		if restartHost {
			name = "login again after the host restarted"
		}
		t.Run(name, func(t *testing.T) {
			j := twoRelaysOneRefusingTheToken(t)
			c := tmpStore(t)
			// The first login is stopped after the approval, before it synced: the machine is a member on a only.
			first := j.startLogin(t, c, "c", true)
			j.approve(t, first.fp)
			first.cancel()
			if code := <-first.code; code == 0 {
				t.Fatal("the stopped login reported success")
			}
			<-first.out
			if restartHost {
				j.nodes[j.a.Dir]()
				j.nodes[j.a.Dir] = runNode(t, j.ctx, j.wait, j.a)
			}
			again := j.startLogin(t, c, "c", false)
			code, out := j.finish(t, again)
			if code != 0 || strings.Contains(out, "join refused") || !strings.Contains(out, "fetching the member list") ||
				!strings.Contains(out, "member of mesh") {
				t.Fatalf("login after the approval: exit %d:\n%s", code, out)
			}
			j.requireSameMembers(t, c, out)
		})
	}
}

func TestLoginSendsOnboardingTokenForSameAccount(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pre := signJoinEntitlement(t, priv, false)
	rs := entitlementRelay(t, pub, 0)
	post := signJoinEntitlement(t, priv, true)
	j := newJoinAuth(t, post, rs, rs.URL)
	host, _, err := j.a.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	post, err = relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		AccountID: "acct_4252", NodeID: host.NodeID(), Scopes: []string{"uplink", "client", "account"},
		Tier: "free", RelayAllowed: true, ExpiresAt: time.Now().Add(time.Hour).Unix(), Issuer: joinAuthIssuer,
	})
	if err != nil {
		t.Fatal(err)
	}
	var status daemon.AccountStatus
	if err := daemon.Call(j.a, daemon.Request{Op: "entitlement.set", Token: post}, &status); err != nil {
		t.Fatal(err)
	}
	j.nodes[j.a.Dir]()
	j.nodes[j.a.Dir] = runNode(t, j.ctx, rs, j.a)
	j.f.SetEntitlement(pre)
	c := tmpStore(t)
	p := j.startLogin(t, c, "c", true)
	if p.fp == "" {
		p.cancel()
		code := <-p.code
		t.Fatalf("the joining machine was not queued: exit %d:\n%s%s", code, <-p.out, p.errOut.String())
	}
	j.approve(t, p.fp)
	code, out := j.finish(t, p)
	if code != 0 {
		t.Fatalf("approved login: exit %d:\n%s", code, out)
	}
	j.requireSameMembers(t, c, out)
}

func TestLoginRelayContextCarriesOnboardingEntitlement(t *testing.T) {
	_, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pre, post := signJoinEntitlement(t, priv, false), signJoinEntitlement(t, priv, true)
	st := tmpStore(t)
	lr := &loginRun{st: st, tok: &login.Token{Entitlement: pre}}
	if got := relay.EntitlementOf(lr.relayContext(context.Background())); got != pre {
		t.Fatal("relayContext dropped the onboarding entitlement")
	}
	lr.tok.Entitlement = post
	if got := relay.EntitlementOf(lr.relayContext(context.Background())); got != post {
		t.Fatal("relayContext dropped a relaying entitlement")
	}
}
