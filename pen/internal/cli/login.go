package cli

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/signal"
	"slices"
	"strings"
	"syscall"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

const (
	// loginRetry is how often a joiner retries while no member is online or its request is queued.
	loginRetry = 5 * time.Second
	// loginPatience is how long a queued request waits for approval.
	loginPatience = 30 * time.Minute
	// memberSyncWait bounds one fetch of the member list from one member: a member bounds a mesh session by 2
	// minutes, so one that stalls after its handshake does not hold the login.
	memberSyncWait = 2 * time.Minute
)

// Seams for tests: how goat2-pen login starts the daemon, builds its login client, waits between retries and
// gets the context that Ctrl-C or SIGTERM ends.
var (
	startDaemon = func(st *state.Store, noService bool, stderr io.Writer) error {
		args := []string{}
		if noService {
			args = append(args, "--no-service")
		}
		if code := RunUp(args, io.Discard, stderr); code != 0 {
			return errors.New("goat2-pen up failed")
		}
		return nil
	}
	newLoginClient = login.New
	retryAfter     = time.After
	nowFn          = time.Now
	loginContext   = func() (context.Context, context.CancelFunc) {
		return signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	}
)

// loginState is login.json: the account this node last signed in with.
type loginState struct {
	LoginURL string `json:"loginUrl"`
	Sub      string `json:"sub"`
	Email    string `json:"email"`
	MeshID   string `json:"meshId"`
}

const loginFile = "login.json"

func defaultLoginURL() string {
	if u := os.Getenv(state.Env("LOGIN")); u != "" {
		return u
	}
	return login.DefaultURL
}

// confirm asks a yes/no question on Stdin; --yes answers for scripts.
func confirm(stdout io.Writer, yes bool, question string) bool {
	fmt.Fprintf(stdout, "%s [y/N] ", question)
	if yes {
		fmt.Fprintln(stdout, "yes (--yes)")
		return true
	}
	line, _ := bufio.NewReader(Stdin).ReadString('\n')
	switch strings.ToLower(strings.TrimSpace(line)) {
	case "y", "yes":
		return true
	}
	return false
}

// RunLogin signs this machine in with Google through the login service, then founds and binds a
// mesh, or joins the account's mesh (contract "Accounts").
func RunLogin(args []string, stdout, stderr io.Writer) int {
	fs := newFlags("login", stderr)
	loginURL := fs.String("login-url", defaultLoginURL(), "login service URL")
	var relayURLs multiFlag
	fs.Var(&relayURLs, "relay", "relay URL (https://...); repeat for several relays")
	name := fs.String("name", "", "this node's name")
	owner := fs.String("owner", "", "mesh owner name (only when initializing a new mesh)")
	noService := fs.Bool("no-service", false, "never install a systemd or launchd service")
	yes := fs.Bool("yes", false, "found or join without asking (for scripts)")
	if _, err := parse(fs, args); err != nil {
		return 2
	}
	ownerSet := flagPassed(fs, "owner")
	if ownerSet && !mesh.ValidOwnerName(*owner) {
		return fail(stderr, fmt.Errorf("invalid --owner %q: must be 1 to 64 characters, non-empty, and contain no control characters", *owner))
	}
	if *loginURL == "" {
		fmt.Fprintln(stderr, login.NoServiceYet)
		return 1
	}
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	if ownerSet {
		if _, err := mesh.Load(st); err == nil {
			return fail(stderr, errors.New("--owner can only be used when initializing a new mesh"))
		} else if !errors.Is(err, os.ErrNotExist) {
			return fail(stderr, err)
		}
	}
	// As goat2-pen join: the left marker goes in the same state-lock hold that makes the identity.
	id, _, err := st.EnsureIdentityClearing(daemon.LeftMarker)
	if err != nil {
		return fail(stderr, err)
	}
	cfg, err := startConfig(st, relayURLs, *name, false)
	if err != nil {
		return fail(stderr, err)
	}
	ctx, cancel := loginContext()
	defer cancel()
	l := &loginRun{st: st, id: id, name: cfg.Name, relays: cfg.RelayList(), owner: *owner, ownerSet: ownerSet, noService: *noService, yes: *yes,
		lc: newLoginClient(*loginURL), stdout: stdout, stderr: stderr}
	if err := l.run(ctx); err != nil {
		return fail(stderr, err)
	}
	return 0
}

type loginRun struct {
	st        *state.Store
	id        *ident.Identity
	name      string
	relays    []string
	owner     string
	ownerSet  bool
	noService bool
	yes       bool
	lc        *login.Client
	stdout    io.Writer
	stderr    io.Writer
	tok       *login.Token
	signedIn  time.Time
}

func (l *loginRun) run(ctx context.Context) error {
	s, err := l.lc.Start(ctx, l.id, l.name)
	if err != nil {
		return fmt.Errorf("could not start a sign-in at %s (%w); check --login-url, or try again later if the service is down", l.lc.URL, err)
	}
	fmt.Fprintf(l.stdout, "To sign in, open %s and type the code %s\n", s.VerificationURI, s.UserCode)
	fmt.Fprintf(l.stdout, "  this machine: %s, fingerprint %s\n  waiting for the sign-in...\n", l.name, ident.Fingerprint(l.id.NoisePub))
	tok, err := l.lc.Wait(ctx, l.id, s)
	if err != nil {
		return err
	}
	l.tok, l.signedIn = tok, time.Now()
	fmt.Fprintf(l.stdout, "signed in as %s\n", shownEmail(tok.Account.Email))
	cur, err := mesh.Load(l.st)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if tok.Mesh == nil || tok.Mesh.MeshID == "" {
		return l.foundAndBind(ctx, cur)
	}
	if l.ownerSet {
		return errors.New("--owner cannot be used when joining an existing mesh")
	}
	if cur != nil && cur.MeshID == tok.Mesh.MeshID {
		if _, ok := cur.View().Members[ident.B64.EncodeToString(l.id.SignPub)]; ok {
			fmt.Fprintf(l.stdout, "this machine is already a member of mesh %s\n", cur.MeshID)
			if err := startDaemon(l.st, l.noService, l.stderr); err != nil {
				return err
			}
			if err := l.bindAgain(ctx, cur.MeshID); err != nil {
				return err
			}
			return l.register(ctx, cur.MeshID)
		}
	}
	if cur != nil && len(cur.View().Members) > 1 {
		return multiMemberRefusal(cur.MeshID, cur.View(), tok)
	}
	return l.join(ctx)
}

// multiMemberRefusal says why goat2-pen login leaves a mesh of several machines alone when the account is registered
// with another mesh, and the ways on (issue #6233): leave it to join the account's mesh, or keep it by having the
// account's fleet registration reset and signing in again, which then binds this mesh (foundAndBind). A mesh bound to
// another Google account gets no reset advice: binding it to this one would replace that binding.
func multiMemberRefusal(meshID string, v *mesh.View, tok *login.Token) error {
	head := fmt.Sprintf("this machine is in mesh %s with %d members, and %s is registered with mesh %s (an account holds one mesh); "+
		"to join that mesh, goat2-pen leave first", meshID, len(v.Members), shownEmail(tok.Account.Email), tok.Mesh.MeshID)
	if v.Account != nil && v.Account.Sub != tok.Account.Sub {
		return fmt.Errorf("%s. Mesh %s is bound to another account", head, meshID)
	}
	return fmt.Errorf("%s. To keep this mesh instead, %s; after the reset, run goat2-pen login again here to bind this mesh",
		head, login.FleetResetHelp(tok.Mesh.MeshID))
}

// account is the binding this sign-in vouches for.
func (l *loginRun) account() mesh.Account {
	return mesh.Account{LoginURL: l.lc.URL, LoginKey: mesh.LoginKey(l.tok.LoginKey), Sub: l.tok.Account.Sub}
}

// bindAgain offers to bind a member's mesh again when it is unbound, bound to an older login key or
// bound to another account (contract "Account join": the way back after an unbind or a rotation).
func (l *loginRun) bindAgain(ctx context.Context, meshID string) error {
	var ls daemon.LsReply
	if err := daemon.Call(l.st, daemon.Request{Op: "ls"}, &ls); err != nil {
		return err
	}
	want := l.account()
	if ls.Account != nil && *ls.Account == want {
		return nil
	}
	if !confirm(l.stdout, l.yes, bindAgainQuestion(meshID, ls.Account, want, l.tok.Account.Email)) {
		fmt.Fprintln(l.stdout, "the mesh's binding is unchanged")
		return nil
	}
	acct := want
	var r map[string]any
	if err := daemon.Call(l.st, daemon.Request{Op: "login-bind", Account: &acct}, &r); err != nil {
		return err
	}
	fmt.Fprintf(l.stdout, "mesh %s is bound to %s again\n", meshID, shownEmail(l.tok.Account.Email))
	return nil
}

// bindAgainQuestion asks to bind a mesh bound to cur (nil: unbound) to want instead.
func bindAgainQuestion(meshID string, cur *mesh.Account, want mesh.Account, email string) string {
	switch {
	case cur == nil:
		return fmt.Sprintf("Mesh %s is not bound to a Google account. Bind it to %s again?", meshID, shownEmail(email))
	case cur.Sub == want.Sub:
		return fmt.Sprintf("Mesh %s is bound to an older login key (%s). Bind it to the service's current key %s?", meshID, cur.LoginKey.Kid, want.LoginKey.Kid)
	}
	return fmt.Sprintf("Mesh %s is bound to another Google account (sub %s). Bind it to %s instead?", meshID, safe(cur.Sub), shownEmail(email))
}

func otherAccountWarning(meshID, sub string) string {
	return fmt.Sprintf("warning: mesh %s is bound to another Google account (sub %s); binding replaces it", meshID, safe(sub))
}

// foundAndBind binds this node's mesh (founding one if there is none) to the account.
func (l *loginRun) foundAndBind(ctx context.Context, cur *mesh.Store) error {
	if cur != nil && l.ownerSet {
		return errors.New("--owner can only be used when initializing a new mesh")
	}
	q := fmt.Sprintf("No mesh is registered for %s. Found a mesh with this machine and bind it to %s?", shownEmail(l.tok.Account.Email), shownEmail(l.tok.Account.Email))
	if cur != nil {
		v := cur.View()
		if n := len(v.Members); n > 1 {
			fmt.Fprintf(l.stdout, "warning: mesh %s has %d other members; binding it lets every machine that signs in as %s join them\n", cur.MeshID, n-1, shownEmail(l.tok.Account.Email))
			q = fmt.Sprintf("No mesh is registered for %s. Bind this machine's mesh %s (%d members) to %s?", shownEmail(l.tok.Account.Email), cur.MeshID, n, shownEmail(l.tok.Account.Email))
		}
		if v.Account != nil && v.Account.Sub != l.tok.Account.Sub {
			fmt.Fprintln(l.stdout, otherAccountWarning(cur.MeshID, v.Account.Sub))
		}
	}
	if !confirm(l.stdout, l.yes, q) {
		return errors.New("nothing changed")
	}
	if cur == nil {
		if l.ownerSet {
			if _, err := mesh.FoundWithOwner(l.st, l.id, l.name, l.owner, time.Now().UnixMilli()); err != nil {
				return err
			}
		} else if _, err := mesh.FoundV(mesh.EpochShared, l.st, l.id, l.name, time.Now().UnixMilli()); err != nil {
			return err
		}
	}
	if err := startDaemon(l.st, l.noService, l.stderr); err != nil {
		return err
	}
	acct := l.account()
	var r struct {
		Status daemon.Status `json:"status"`
	}
	if err := daemon.Call(l.st, daemon.Request{Op: "login-bind", Account: &acct}, &r); err != nil {
		return err
	}
	if err := l.register(ctx, r.Status.MeshID); err != nil {
		return err
	}
	fmt.Fprintf(l.stdout, "mesh %s is bound to %s; other machines join it with goat2-pen login\n", r.Status.MeshID, shownEmail(l.tok.Account.Email))
	return nil
}

func (l *loginRun) register(ctx context.Context, meshID string) error {
	var postRegEnt string
	reg, err := l.lc.RegisterWithResult(ctx, l.id, l.tok.Assertion, meshID)
	if err != nil {
		if errors.Is(err, login.ErrOtherMesh) {
			return fmt.Errorf("%w meanwhile; run goat2-pen login again", err)
		}
		// The same node signing in again within a second gets a byte-identical assertion, which
		// already registered it.
		if !errors.Is(err, login.ErrAssertionUsed) {
			return err
		}
	} else if reg != nil {
		postRegEnt = strings.TrimSpace(reg.Entitlement)
	}
	if postRegEnt == "" && l.tok != nil {
		if acctID := l.tok.Account.CanonicalAccountID(); acctID != "" {
			if ref, rerr := l.lc.RefreshEntitlement(ctx, l.id, acctID, time.Now()); rerr == nil && ref != nil {
				postRegEnt = strings.TrimSpace(ref.Entitlement)
			}
		}
	}
	if postRegEnt != "" {
		l.tok.Entitlement = postRegEnt
		var stReply daemon.AccountStatus
		_ = daemon.Call(l.st, daemon.Request{Op: "entitlement.set", Token: postRegEnt}, &stReply)
	}
	return l.saveLogin(meshID)
}

func (l *loginRun) saveLogin(meshID string) error {
	return l.st.WriteJSON(loginFile, loginState{LoginURL: l.lc.URL, Sub: l.tok.Account.Sub, Email: l.tok.Account.Email, MeshID: meshID}, 0o600)
}

func (l *loginRun) relayContext(ctx context.Context) context.Context {
	fresh := ""
	if l.tok != nil {
		fresh = l.tok.Entitlement
	}
	// Prefer a relay-allowed token, falling back to the account-scoped onboarding token.
	fallback := ""
	for _, tok := range []string{fresh, daemon.LoadEntitlementToken(l.st)} {
		if tok = strings.TrimSpace(tok); tok != "" {
			if !daemon.EntitlementRefusesRelay(tok) {
				return relay.WithEntitlement(ctx, tok)
			}
			if fallback == "" {
				fallback = tok
			}
		}
	}
	if fallback != "" {
		return relay.WithEntitlement(ctx, fallback)
	}
	return ctx
}

// join asks, joins the offered mesh through the first member to answer, syncs and starts the node.
func (l *loginRun) join(ctx context.Context) error {
	offer := l.tok.Mesh
	fmt.Fprintf(l.stdout, "%s is registered with mesh %s:\n", shownEmail(l.tok.Account.Email), offer.MeshID)
	for _, m := range offer.Members {
		fmt.Fprintf(l.stdout, "  %-20s %s\n", m.Name, fingerprintOf(m.NoisePub))
	}
	if len(offer.Members) == 0 {
		return l.noMembers(offer.MeshID, "lists no machines (every one logged out)")
	}
	if !confirm(l.stdout, l.yes, fmt.Sprintf("Join it as %s? Every machine in it gets full access to this one, and this one to them.", l.name)) {
		return errors.New("nothing changed")
	}
	dialCtx := l.relayContext(ctx)
	s, err := l.joinLoop(dialCtx, offer)
	if err != nil {
		return err
	}
	self := ident.B64.EncodeToString(l.id.SignPub)
	taken, others, err := daemon.FinishJoin(dialCtx, l.relays, l.id, s, l.tok.Mesh.Members, l.tok.Assertion)
	if err != nil {
		return err
	}
	if taken < 2 {
		fmt.Fprintf(l.stderr, "pen: warning: only %d of %d other members were reachable to sync with; this machine trusts what they told it\n", taken, others)
	}
	if err := l.install(s); err != nil {
		return err
	}
	// A slow approval can outlive the assertion: this node is a member, but the registry takes only a
	// live assertion, so the next goat2-pen login registers it. Clocks may differ by the contract's 60 s.
	expired := !nowFn().Before(time.Unix(l.tok.Assertion.A.Exp, 0).Add(login.Skew))
	if !expired {
		err := l.register(ctx, s.MeshID)
		var h *login.HTTPError
		if errors.As(err, &h) && strings.Contains(h.Body, "expired") {
			expired = true
		} else if err != nil {
			return err
		}
	}
	if expired {
		if err := l.saveLogin(s.MeshID); err != nil {
			return err
		}
		fmt.Fprintf(l.stdout, "the sign-in expired before the approval, so registration waits for the next goat2-pen login\n")
	}
	v := s.View()
	fmt.Fprintf(l.stdout, "member of mesh %s as %s (%d members), %d ms after sign-in\n", s.MeshID, v.Members[self].Name,
		len(v.Members), time.Since(l.signedIn).Milliseconds())
	return nil
}

// joinLoop runs the account join, retrying every 5 s while no member is online, and waits up to
// 30 minutes for a member's approval when the mesh is locked.
func (l *loginRun) joinLoop(ctx context.Context, offer *login.OfferedMesh) (*mesh.Store, error) {
	dialCtx := l.relayContext(ctx)
	said := false
	for {
		out, by, err := daemon.AccountJoin(dialCtx, l.relays, l.id, l.name, l.tok.Assertion, offer.Members)
		var refused *mesh.RefusedError
		switch {
		case errors.Is(err, daemon.ErrNoMemberOnline):
			if time.Now().After(time.Unix(l.tok.Assertion.A.Exp, 0)) {
				return nil, l.noMembers(offer.MeshID, "had no machine online before the sign-in expired")
			}
			if !said {
				fmt.Fprintln(l.stdout, "no member online yet, retrying every 5 s")
				said = true
			}
		case errors.As(err, &refused) && refused.Reason == "already a member":
			// A member approved this machine and an earlier login ended before it synced: the join is done, and
			// what is left is the member list (issue #4252).
			fmt.Fprintf(l.stdout, "this machine is already a member of mesh %s; fetching the member list\n", offer.MeshID)
			return l.syncAsMember(dialCtx, by, offer)
		case err != nil:
			return nil, daemon.AccountJoinError(err)
		case out.MeshID != offer.MeshID:
			return nil, fmt.Errorf("member %s offered mesh %s, but the account is registered with %s", by.Name, out.MeshID, offer.MeshID)
		case out.QueuedID != "":
			return l.waitApproval(dialCtx, out, by)
		default:
			return mesh.CheckJoined(nil, l.id, out.MeshID, out.Records)
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-retryAfter(loginRetry):
		}
	}
}

func (l *loginRun) waitApproval(ctx context.Context, out mesh.AccountOutcome, by login.OfferedMember) (*mesh.Store, error) {
	dialCtx := l.relayContext(ctx)
	fmt.Fprintf(l.stdout, "the mesh is locked: request %s is queued on %s\n  this machine's fingerprint: %s\n  on %s run: goat2-pen approve '%s'\n",
		out.QueuedID, out.QueuedBy, ident.Fingerprint(l.id.NoisePub), out.QueuedBy, ident.Fingerprint(l.id.NoisePub))
	deadline := time.Now().Add(loginPatience)
	for time.Now().Before(deadline) {
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-retryAfter(loginRetry):
		}
		s, err := l.syncFrom(dialCtx, by, out.MeshID)
		if err == nil {
			return s, nil
		}
		if !errors.Is(err, daemon.ErrNotApproved) {
			fmt.Fprintf(l.stderr, "pen: %s: %v; retrying\n", by.Name, err)
		}
	}
	return nil, errors.New("no member approved this machine within 30 minutes; run goat2-pen login again")
}

// syncFrom fetches the mesh from member m once, within memberSyncWait.
func (l *loginRun) syncFrom(ctx context.Context, m login.OfferedMember, meshID string) (*mesh.Store, error) {
	sctx, cancel := context.WithTimeout(ctx, memberSyncWait)
	defer cancel()
	return daemon.SyncApproved(sctx, l.relays, l.id, m, meshID)
}

// syncAsMember fetches the mesh as a member: from by (the member that said this machine is one), then from every
// other offered machine, again every 5 s for up to 30 minutes while none serves it (a member that has not heard of
// the approval yet still refuses).
func (l *loginRun) syncAsMember(ctx context.Context, by login.OfferedMember, offer *login.OfferedMesh) (*mesh.Store, error) {
	order := []login.OfferedMember{by}
	for _, m := range offer.Members {
		if m.NodeID != by.NodeID {
			order = append(order, m)
		}
	}
	self := l.id.NodeID()
	order = slices.DeleteFunc(order, func(m login.OfferedMember) bool { return m.NodeID == "" || m.NodeID == self })
	if len(order) == 0 {
		return nil, l.noMembers(offer.MeshID, "lists no other machine to fetch the member list from")
	}
	pctx, cancel := context.WithTimeout(ctx, loginPatience)
	defer cancel()
	var last error
	for {
		for _, m := range order {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			if pctx.Err() != nil {
				break
			}
			s, err := l.syncFrom(pctx, m, offer.MeshID)
			if err == nil {
				return s, nil
			}
			last = err
			if !errors.Is(err, daemon.ErrNotApproved) {
				fmt.Fprintf(l.stderr, "pen: %s: %v; retrying\n", safe(m.Name), err)
			}
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-pctx.Done():
			return nil, fmt.Errorf("this machine is a member of mesh %s, but no member served the member list within 30 minutes (last: %v); run goat2-pen login again", offer.MeshID, last)
		case <-retryAfter(loginRetry):
		}
	}
}

// install saves the joined set: a running daemon adopts it, otherwise it becomes mesh.json and the
// node starts.
func (l *loginRun) install(s *mesh.Store) error {
	var ls daemon.LsReply
	var status daemon.Status
	if err := daemon.Call(l.st, daemon.Request{Op: "status"}, &status); err == nil {
		if err := s.SaveFile(l.st, daemon.JoinedFile); err != nil {
			return err
		}
		return daemon.Call(l.st, daemon.Request{Op: "adopt"}, &ls)
	} else if !errors.Is(err, daemon.ErrNotRunning) {
		return err
	}
	s.Adopt()
	if err := s.SaveFile(l.st, "mesh.json"); err != nil {
		return err
	}
	os.Remove(l.st.Path("offers.json"))
	return startDaemon(l.st, l.noService, l.stderr)
}

// RunLogout forgets this node at the login service and drops the local login state, the daemon's account and
// entitlement included (a gated daemon nobody is meant to reach then leaves the relay); the node stays in its mesh
// (goat2-pen leave leaves it).
func RunLogout(args []string, stdout, stderr io.Writer) int {
	if _, err := parse(newFlags("logout", stderr), args); err != nil {
		return 2
	}
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	var ls loginState
	ok, err := st.ReadJSON(loginFile, &ls)
	if err != nil {
		return fail(stderr, err)
	}
	if ok {
		id, err := st.LoadIdentity()
		if err != nil {
			return fail(stderr, err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
		defer cancel()
		if err := newLoginClient(ls.LoginURL).Forget(ctx, id, id.NodeID(), time.Now()); err != nil {
			return fail(stderr, fmt.Errorf("the login service did not forget this node: %w", err))
		}
	}
	// Before login.json goes, so a logout the daemon refused can be run again.
	hadAccount, pending, err := signOutDaemon(st)
	if err != nil {
		return fail(stderr, fmt.Errorf("the daemon did not sign out: %w", err))
	}
	if ok {
		if err := os.Remove(st.Path(loginFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
			return fail(stderr, err)
		}
		fmt.Fprintf(stdout, "signed out of %s; this node stays in mesh %s (goat2-pen leave leaves it)\n", shownEmail(ls.Email), ls.MeshID)
	} else if hadAccount {
		fmt.Fprintln(stdout, "signed out on this machine; this node stays in its mesh (goat2-pen leave leaves it)")
	} else if !pending {
		fmt.Fprintln(stdout, "not signed in")
	}
	if pending {
		fmt.Fprintln(stdout, "no pen daemon answered; it signs out as soon as one runs")
	}
	return 0
}

// signOutDaemon ends the daemon's own sign-in (its account and entitlement): left alone, the daemon stayed signed in
// and kept its relay uplinks after goat2-pen logout. When no call reaches a daemon it leaves a request (daemon/signout.go)
// that a starting daemon honours before its first uplink and a running one within a second, asks once more, and waits
// up to signOutAnswer for a daemon to take it; pending reports one nobody took (no daemon runs, or none answers yet).
func signOutDaemon(st *state.Store) (hadAccount, pending bool, err error) {
	call := func() error {
		var r daemon.AccountLogoutResult
		err := daemon.CallWithin(st, daemon.Request{Op: "account.logout"}, &r, opTimeout)
		hadAccount = hadAccount || r.HadAccount
		return err
	}
	if err := call(); !errors.Is(err, daemon.ErrNotRunning) {
		return hadAccount, false, err
	}
	if err := daemon.RequestSignOut(st); err != nil {
		return false, false, err
	}
	if err := call(); !errors.Is(err, daemon.ErrNotRunning) {
		return hadAccount, false, err // that daemon answered; its sign-out removed the request (a failed one keeps it)
	}
	deadline := time.Now().Add(signOutAnswer)
	for daemon.SignOutPending(st) {
		if !time.Now().Before(deadline) {
			return false, true, nil
		}
		time.Sleep(50 * time.Millisecond)
	}
	return false, false, nil // a daemon the socket did not reach signed out through the request
}

// signOutAnswer is how long goat2-pen logout waits for a daemon its calls did not reach to take the request: twice the
// running daemon's check interval.
const signOutAnswer = 2 * time.Second

// noMembers explains the ways on when the account's mesh has no machine to join through: the
// registry keeps one mesh per account, so binding another needs the account's fleet registration reset first, and the
// login service has no page for that (issue #6233).
func (l *loginRun) noMembers(meshID, why string) error {
	return fmt.Errorf("mesh %s %s. Run goat2-pen login on one of its machines to list it again and retry here, "+
		"or %s; after the reset, run goat2-pen login here to bind this machine's mesh", meshID, why, login.FleetResetHelp(meshID))
}
