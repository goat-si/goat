package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Issue #7089: getting a new computer into the account's fleet when the old one was away, denied it, or signed in again.

func recoveryAccount(name string) login.Account {
	return login.Account{AccountID: "acct_" + name, Sub: "google-sub-" + name, Email: name + "@trygoat.ai", Provider: login.ProviderGoogle}
}

func fastJoin(o *Options) {
	o.AccountJoinRetry = 50 * time.Millisecond
	o.AccountJoinInitialWait = 3 * time.Second
	o.AccountCheckPending = 100 * time.Millisecond
}

// lockedPair signs machine a in, whose mesh stays locked, and leaves machine b waiting for its approval.
func lockedPair(t *testing.T, ctx context.Context, rs *relaytest.Server, name string) (*logintest.Server, *node, *node, *AccountMeshJoinStatus) {
	t.Helper()
	f := loginFake(t)
	f.Interval = 1
	acct := recoveryAccount(name)
	f.AutoApprove = &acct
	a := founder(t, ctx, rs, "machine-a", nil)
	b := founderWith(t, ctx, rs, "machine-b", fastJoin)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatal(err)
	}
	res, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatal(err)
	}
	return f, a, b, waitForPendingApproval(t, b.d, res.MeshJoin, 10*time.Second, "machine B")
}

func queuedOf(id *ident.Identity, name string, at time.Time) Pending {
	fp := ident.Fingerprint(id.NoisePub)
	card, err := mesh.MakeCard(id, "testmesh", id.NodeID(), ident.B64.EncodeToString(make([]byte, 16)), name)
	if err != nil {
		panic(err)
	}
	return Pending{ID: fp[:9], Fingerprint: fp, Name: name, NodeID: id.NodeID(), SignPub: ident.B64.EncodeToString(id.SignPub), At: at.UnixMilli(), Card: card}
}

func TestDenialsWithinADayLastLongerAndSurviveARestart(t *testing.T) {
	st := shortDir(t)
	id := newcomer(t)
	key := ident.B64.EncodeToString(id.SignPub)
	at := time.UnixMilli(1_800_000_000_000)
	for i, want := range []time.Duration{15 * time.Minute, 2 * time.Hour, 24 * time.Hour, 24 * time.Hour} {
		b, err := loadPending(st) // a restart before every denial
		if err != nil {
			t.Fatal(err)
		}
		if b.isDenied(key, at) {
			t.Fatalf("denial %d did not end in time", i)
		}
		if err := b.remove(queuedOf(id, "new-laptop", at), true, at); err != nil {
			t.Fatal(err)
		}
		if got := b.deniedUntil(key, at); got != at.Add(want).UnixMilli() {
			t.Fatalf("denial %d lasts %v, want %v", i+1, time.Duration(got-at.UnixMilli())*time.Millisecond, want)
		}
		if v := b.deniedViews(at); len(v) != 1 || v[0].Strikes != i+1 || v[0].Name != "new-laptop" {
			t.Fatalf("denied views = %+v", v)
		}
		if !b.isDenied(key, at.Add(want-time.Millisecond)) || b.isDenied(key, at.Add(want)) {
			t.Fatalf("denial %d does not end exactly after %v", i+1, want)
		}
		if i < 2 {
			at = at.Add(want)
		} else {
			at = at.Add(24 * time.Hour) // a full day later the count starts again
			if i == 2 {
				b, _ := loadPending(st)
				if err := b.denyKey(key, denySubject{}, at); err != nil {
					t.Fatal(err)
				}
				if got := b.deniedUntil(key, at); got != at.Add(15*time.Minute).UnixMilli() {
					t.Fatalf("a denial a day later lasts until %d", got)
				}
				return
			}
		}
	}
}

func TestPendingFileKeepsTheOldDeniedMapAndReadsAnOldFile(t *testing.T) {
	st := shortDir(t)
	id := newcomer(t)
	key := ident.B64.EncodeToString(id.SignPub)
	now := time.UnixMilli(1_800_000_000_000)
	b, err := loadPending(st)
	if err != nil {
		t.Fatal(err)
	}
	if err := b.remove(queuedOf(id, "x", now), true, now); err != nil {
		t.Fatal(err)
	}
	var old struct {
		Denied map[string]int64 `json:"denied"`
	}
	if _, err := st.ReadJSON("pending.json", &old); err != nil || old.Denied[key] != now.Add(15*time.Minute).UnixMilli() {
		t.Fatalf("an older pen reads %+v, %v", old, err)
	}
	// An older pen wrote the file: no details. The denial holds, is listed without a key and counts as one strike.
	if err := st.WriteJSON("pending.json", map[string]any{"pending": nil, "denied": old.Denied}, 0o600); err != nil {
		t.Fatal(err)
	}
	if b, err = loadPending(st); err != nil {
		t.Fatal(err)
	}
	v := b.deniedViews(now)
	if len(v) != 1 || v[0].Fingerprint != ident.Fingerprint(id.SignPub) || v[0].ID != v[0].Fingerprint[:9] {
		t.Fatalf("views = %+v", v)
	}
	if err := b.denyKey(key, denySubject{}, now.Add(time.Minute)); err != nil {
		t.Fatal(err)
	}
	if got := b.deniedUntil(key, now.Add(time.Minute)); got != now.Add(time.Minute+2*time.Hour).UnixMilli() {
		t.Fatalf("the denial after an old one ends at %d", got)
	}
	if n, err := b.clearAll(); n != 0 || err != nil || len(b.denyMeta) != 0 {
		t.Fatalf("clearAll = %d, %v, meta %v", n, err, b.denyMeta)
	}
	// Details alone (their denial over) go too.
	b.denyMeta[key] = denyMeta{LastDeniedAt: now.UnixMilli()}
	if _, err := b.clearAll(); err != nil || len(b.denyMeta) != 0 {
		t.Fatalf("clearAll kept %v (%v)", b.denyMeta, err)
	}
}

func TestDeniedOpsAreLocalShowNoKeyAndUndenyLetsTheMachineAskAgain(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, a, b, pending := lockedPair(t, ctx, rs, "denied-ops")
	var any map[string]any
	if err := Call(a.st, Request{Op: "account.deny", Subject: pending.RequestID}, &any); err != nil {
		t.Fatal(err)
	}
	waitUntil(t, 10*time.Second, "machine B to learn of the denial", func() bool { return b.d.accountJoinStatus().State == "refused" })
	for _, op := range []string{"account.denied", "account.undeny"} {
		if err := Call(a.st, Request{Op: op, Subject: pending.RequestID, Caller: "remote"}, &any); err == nil || !strings.Contains(err.Error(), ErrRemoteSelfLockoutBlocked.Error()) {
			t.Fatalf("%s for a remote caller: %v", op, err)
		}
	}
	var raw json.RawMessage
	if err := Call(a.st, Request{Op: "account.denied"}, &raw); err != nil {
		t.Fatal(err)
	}
	for _, secret := range []string{ident.B64.EncodeToString(b.id.SignPub), ident.B64.EncodeToString(b.id.NoisePub), "signPub", "noisePub"} {
		if strings.Contains(string(raw), secret) {
			t.Fatalf("account.denied shows %q: %s", secret, raw)
		}
	}
	var list struct{ Denied []DeniedView }
	if err := json.Unmarshal(raw, &list); err != nil || len(list.Denied) != 1 || list.Denied[0].Name != "machine-b" ||
		list.Denied[0].Fingerprint != ident.Fingerprint(b.id.NoisePub) || list.Denied[0].Strikes != 1 {
		t.Fatalf("account.denied = %s (%v)", raw, err)
	}
	var cleared struct{ Cleared bool }
	if err := Call(a.st, Request{Op: "account.undeny", Subject: list.Denied[0].ID}, &cleared); err != nil || !cleared.Cleared {
		t.Fatalf("undeny = %+v, %v", cleared, err)
	}
	if err := Call(a.st, Request{Op: "account.undeny", Subject: list.Denied[0].ID}, &cleared); err != nil || cleared.Cleared {
		t.Fatalf("a second undeny = %+v, %v", cleared, err)
	}
	res, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatal(err)
	}
	waitForPendingApproval(t, b.d, res.MeshJoin, 10*time.Second, "machine B after undeny")
}

func TestADeniedMachineLearnsItAndUntilWhenWhileItWaitsAndWhenItSignsInAgain(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, a, b, pending := lockedPair(t, ctx, rs, "deny-time")
	if pending.ListedHostCount == nil || *pending.ListedHostCount != 1 {
		t.Fatalf("listedHostCount = %v, want 1", pending.ListedHostCount)
	}
	var any map[string]any
	if err := Call(a.st, Request{Op: "account.deny", Subject: pending.RequestID}, &any); err != nil {
		t.Fatal(err)
	}
	until := a.d.pending.deniedUntil(ident.B64.EncodeToString(b.id.SignPub), time.Now())
	check := func(when string, st *AccountMeshJoinStatus) {
		t.Helper()
		if st == nil || st.State != "refused" || st.RefusalCode != refusalDenied || st.DeniedUntilMs != until || until == 0 {
			t.Fatalf("%s: meshJoin = %+v, want refused until %d", when, st, until)
		}
	}
	waitUntil(t, 10*time.Second, "the waiting machine to see the denial", func() bool { return b.d.accountJoinStatus().State != "pending_approval" })
	check("while waiting", b.d.accountJoinStatus())
	res, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatal(err)
	}
	check("on a new sign-in", res.MeshJoin)
}

// askPending is check-pending from identity id.
func askPending(ctx context.Context, rs *relaytest.Server, to *node, id *ident.Identity) (mesh.PendingStatus, error) {
	sec, err := OpenAny(ctx, []string{rs.URL}, to.id.NodeID(), func(conn relay.Conn) (*session.Secure, error) {
		return session.Initiate(ctx, conn, session.KindAccount, to.id.NodeID(), to.id.NoisePub, id, nil, session.Payload{V: 1, Stream: "account", Name: "x"})
	})
	if err != nil {
		return mesh.PendingStatus{}, err
	}
	defer sec.Close(wire.CodeNormal)
	return mesh.CheckPending(ctx, sec)
}

func TestCheckPendingTellsOnlyTheMachineItself(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, a, b, _ := lockedPair(t, ctx, rs, "check-self")
	if st, err := askPending(ctx, rs, a, b.id); err != nil || st.Status != mesh.PendingQueued || st.QRStale {
		t.Fatalf("machine B hears %+v, %v", st, err)
	}
	var refused *mesh.RefusedError
	if st, err := askPending(ctx, rs, a, newcomer(t)); !errors.As(err, &refused) || strings.Contains(refused.Reason, "denied") {
		t.Fatalf("a stranger hears %+v, %v", st, err)
	}
}

func TestASignOutAndInOnTheMemberGivesTheWaitingMachineANewChallenge(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, a, b, pending := lockedPair(t, ctx, rs, "qr-again")
	if _, err := a.d.AccountLogout(); err != nil {
		t.Fatal(err)
	}
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatal(err)
	}
	waitUntil(t, 15*time.Second, "a new challenge of the current epoch", func() bool {
		st := b.d.accountJoinStatus()
		list := a.d.pending.all(time.Now())
		return st.State == "pending_approval" && st.QRChallenge != "" && st.QRChallenge != pending.QRChallenge &&
			len(list) == 1 && list[0].QRChallenge == st.QRChallenge && !list[0].QRUsed && list[0].AcctGen == a.d.acctGenAtomic.Load()
	})
}

func TestQRChallengesAreReusedForARepeatedRequestAndNeverKeepAMachineOutOfTheQueue(t *testing.T) {
	b, err := loadPending(shortDir(t))
	if err != nil {
		t.Fatal(err)
	}
	now := time.UnixMilli(1_800_000_000_000)
	add := func(id *ident.Identity, challenge string, at time.Time) Pending {
		t.Helper()
		p := queuedOf(id, "m", at)
		p.RequestID, p.QRChallenge, p.VerifyCode, p.QRExpiresAt = "r"+challenge, challenge, "000 000", at.Add(DefaultQRChallengeTTL).UnixMilli()
		got, err := b.addWithQR(p, at, true)
		if err != nil {
			t.Fatal(err)
		}
		return got
	}
	first := newcomer(t)
	add(first, "c1", now)
	for i := range 10 {
		if got := add(first, "other", now.Add(time.Duration(i)*time.Second)); got.QRChallenge != "c1" || got.RequestID != "rc1" {
			t.Fatalf("repeat %d got challenge %q", i, got.QRChallenge)
		}
	}
	if got := add(first, "c2", now.Add(70*time.Second)); got.QRChallenge != "c2" {
		t.Fatalf("a challenge with 20 s left was handed out again: %q", got.QRChallenge)
	}
	for range QRRateLimitMax - 2 {
		add(newcomer(t), "cx", now.Add(71*time.Second))
	}
	late := newcomer(t)
	if got := add(late, "over", now.Add(72*time.Second)); got.QRChallenge != "" || got.VerifyCode != "" || !got.QRUsed {
		t.Fatalf("past the limit: %+v", got)
	}
	if _, err := b.find(ident.Fingerprint(late.NoisePub), now.Add(72*time.Second)); err != nil {
		t.Fatalf("the machine past the QR limit is not in the queue: %v", err)
	}
}

func TestOnlyAnExplainedRefusalOrAMismatchEndsAJoin(t *testing.T) {
	now := time.Now()
	for _, err := range []error{ErrNoMemberOnline, context.DeadlineExceeded, io.EOF, &relay.CloseError{Code: wire.CodeTimeout},
		&relay.CloseError{Code: wire.CodeNotAdmitted}, &relay.CloseError{Code: wire.CodeCrypto}, errors.New("connection reset"),
		&mesh.RefusedError{Reason: "qr_rate_limited: too many QR challenges issued; try again shortly"}} {
		if v := judgeJoin(err, now); v.refused || v.alreadyMember {
			t.Errorf("%v ends the join: %+v", err, v)
		}
	}
	for reason, code := range map[string]string{
		"a member denied this machine; it may ask again after 24 hours": refusalDenied, // an older member
		deniedReason:                                 refusalDenied,
		"this key was revoked":                       refusalRevoked,
		"account deletion is in progress":            refusalAccountDeleting,
		"login: assertion for another account":       refusalBindingMismatch,
		"this mesh is not bound to a Google account": refusalBindingMismatch,
		"malformed assertion":                        refusalOther,
	} {
		if v := judgeJoin(&mesh.RefusedError{Reason: reason}, now); !v.refused || v.code != code || v.deniedUntil != 0 {
			t.Errorf("%q: %+v, want %s", reason, v, code)
		}
	}
	if v := judgeJoin(&mesh.RefusedError{Reason: mesh.NotMemberReason, NotMember: true}, now); v.code != refusalNotMember {
		t.Errorf("not a member: %+v", v)
	}
	if v := judgeJoin(&mesh.MismatchError{Reason: "done names another mesh"}, now); !v.refused {
		t.Errorf("a protocol mismatch goes on: %+v", v)
	}
	far := now.Add(1000 * time.Hour).UnixMilli()
	if v := judgeJoin(&mesh.RefusedError{Reason: deniedReason, DeniedUntilMs: far}, now); v.deniedUntil != now.Add(24*time.Hour).UnixMilli() {
		t.Errorf("a member's end time is not held to a day: %d", v.deniedUntil)
	}
}

func TestAMemberThatClosesWithoutARefusalKeepsTheMachineWaitingUntilItAnswers(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	f.Interval = 1
	acct := recoveryAccount("busy")
	f.AutoApprove = &acct
	a := founder(t, ctx, rs, "machine-a", nil)
	b := founderWith(t, ctx, rs, "machine-b", fastJoin)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatal(err)
	}
	a.d.joiningOut.Store(1) // every account session is closed 4401 without a word
	res, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatal(err)
	}
	if res.MeshJoin.State != "waiting_for_online_member" || !res.MeshJoin.CanRetry {
		t.Fatalf("meshJoin = %+v, want waiting", res.MeshJoin)
	}
	// discipline-allow: test-fixed-sleep the quiet window of a negative check: a few retries of the worker may not end the join
	time.Sleep(300 * time.Millisecond) // a few retries of the worker
	if st := b.d.accountJoinStatus(); st.State != "waiting_for_online_member" {
		t.Fatalf("the worker gave up: %+v", st)
	}
	a.d.joiningOut.Store(0)
	waitUntil(t, 15*time.Second, "the request to be queued", func() bool { return b.d.accountJoinStatus().State == "pending_approval" })
}

func TestPhonesAreCountedOutAndNeverDialed(t *testing.T) {
	phone, host, self := newcomer(t), newcomer(t), newcomer(t)
	entry := func(id *ident.Identity, kind string) login.OfferedMember {
		return login.OfferedMember{NodeID: id.NodeID(), SignPub: ident.B64.EncodeToString(id.SignPub), NoisePub: ident.B64.EncodeToString(id.NoisePub), DeviceKind: kind}
	}
	if n := listedHostCount([]login.OfferedMember{entry(phone, "phone"), entry(host, "host"), entry(newcomer(t), ""), entry(self, "host")}, self.NodeID()); n != 2 {
		t.Fatalf("listedHostCount = %d, want 2", n)
	}
	raceHooks.before = func(string) { t.Error("a phone was dialed") }
	defer func() { raceHooks.before = nil }()
	as := loginFake(t).Issue(testSub, "me@example.com", self.SignPub, self.NoisePub, time.Now())
	if _, _, err := AccountJoin(context.Background(), []string{"wss://127.0.0.1:1"}, self, "x", as, []login.OfferedMember{entry(phone, "phone")}); !errors.Is(err, ErrNoMemberOnline) {
		t.Fatalf("err = %v", err)
	}
}

// b revokes the joiner, refuses it once and goes away. The records a serves say nothing of it, so without the memory of
// the refusal the second attempt would adopt them.
func TestARefusalIsNotForgottenWhenTheRefuserGoesOffline(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	bindTo(t, a, f, f.Key())
	unlockMesh(t, a)
	j := newcomer(t)
	as := f.Issue(testSub, "me@example.com", j.SignPub, j.NoisePub, time.Now())
	out, _, err := AccountJoin(ctx, []string{rs.URL}, j, "j", as, offeredBy(t, a))
	if err != nil {
		t.Fatal(err)
	}
	fresh := func() *mesh.Store {
		s, err := mesh.CheckJoined(nil, j, out.MeshID, out.Records)
		if err != nil {
			t.Fatal(err)
		}
		return s
	}
	stop(t, a) // the revoke never reaches a
	var r map[string]any
	if err := Call(b.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(j.SignPub)}, &r); err != nil {
		t.Fatal(err)
	}
	refusers := newRefuserSet()
	if _, _, err := finishJoin(ctx, []string{rs.URL}, j, fresh(), nil, as, refusers); err == nil || judgeJoin(err, time.Now()).refused {
		t.Fatalf("first attempt: %v, want a refusal that is tried again", err)
	}
	if n := refusers.names(); len(n) != 1 || n[0] != "b" {
		t.Fatalf("refusers = %v", n)
	}
	stop(t, b)
	if _, _, err := finishJoin(ctx, []string{rs.URL}, j, fresh(), nil, as, nil); err != nil {
		t.Fatalf("without the memory nobody refuses any more, so this proves nothing: %v", err)
	}
	if _, _, err := finishJoin(ctx, []string{rs.URL}, j, fresh(), nil, as, refusers); err == nil || !strings.Contains(err.Error(), "b refused") {
		t.Fatalf("the join went on after the refuser left: %v", err)
	}
}

func inviteJoin(t *testing.T, n *node, tok mesh.Token) map[string]any {
	t.Helper()
	var r map[string]any
	if err := Call(n.st, Request{Op: "join", Token: tok.String(), Name: "machine-b"}, &r); err != nil {
		t.Fatal(err)
	}
	return r
}

func TestAnInviteToTheAccountsMeshFinishesTheWaitingSignIn(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, a, b, _ := lockedPair(t, ctx, rs, "invite-same")
	if err := b.st.WriteJSON(fleetResetPendingFile, fleetResetPending{AccountID: "acct_x", MeshID: b.ls(t).MeshID}, 0o600); err != nil {
		t.Fatal(err)
	}
	r := inviteJoin(t, b, a.invite(t, time.Minute))
	if _, asked := r["requiresPostJoinSignIn"]; asked || r["meshId"] != a.ls(t).MeshID {
		t.Fatalf("join answered %v", r)
	}
	st := b.d.AccountStatus()
	if !st.SignedIn || st.AccountID != "acct_invite-same" || st.MeshJoin == nil || st.MeshJoin.State != "joined" {
		t.Fatalf("after the invite: %+v (meshJoin %+v)", st, st.MeshJoin)
	}
	if b.d.acctJoin.held != nil {
		t.Fatal("the finished sign-in is still held")
	}
	if b.d.loadFleetResetPending() != nil {
		t.Fatal("the record of a reset of the replaced mesh is still there")
	}
}

func TestAnInviteToAnotherMeshAsksForASignInAndEndsTheJoinWithoutAConflict(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, _, b, _ := lockedPair(t, ctx, rs, "invite-other")
	other := recoveryAccount("somebody-else")
	f.AutoApprove = &other
	c := founder(t, ctx, rs, "machine-c", nil)
	if _, err := c.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatal(err)
	}
	r := inviteJoin(t, b, c.invite(t, time.Minute))
	if r["requiresPostJoinSignIn"] != true {
		t.Fatalf("join answered %v", r)
	}
	// discipline-allow: test-fixed-sleep the quiet window of a negative check: the old worker's next retries may not report a conflict
	time.Sleep(300 * time.Millisecond) // the old worker's next retries
	if st := b.d.AccountStatus(); st.SignedIn || st.MeshJoin != nil {
		t.Fatalf("after joining another account's mesh: signedIn %v, meshJoin %+v", st.SignedIn, st.MeshJoin)
	}
}

func TestASignOutBetweenTheInviteJoinAndItsFinishIsNotUndone(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, a, b, _ := lockedPair(t, ctx, rs, "invite-out")
	gen, held, err := b.d.joinInvite(ctx, a.invite(t, time.Minute).String(), "machine-b")
	if err != nil || held == nil {
		t.Fatalf("held %v, err %v", held, err)
	}
	defer held.zero()
	if _, err := b.d.AccountLogout(); err != nil {
		t.Fatal(err)
	}
	if b.d.ownAccountJoin(gen, func() {}) {
		t.Fatal("the join generation outlived the sign-out")
	}
	if err := b.d.finalizeJoinedAccount(ctx, gen, login.New(held.loginURL), held.tok, held.prov, held.loginURL, b.d.mesh()); err == nil {
		t.Fatal("the sign-in was finished after the sign-out")
	}
	if b.d.AccountStatus().SignedIn {
		t.Fatal("the machine is signed in again")
	}
}

func TestAMeshThatCannotBeSavedLeavesTheAccountJoinRunning(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root writes anywhere")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, _, b, _ := lockedPair(t, ctx, rs, "save-fails")
	dir := shortDir(t)
	s, err := mesh.Found(dir, b.id, "machine-b", 1)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(dir.Dir, 0o500); err != nil {
		t.Fatal(err)
	}
	defer os.Chmod(dir.Dir, 0o700)
	swapped := false
	if err := b.d.replaceMeshWith(s, nil, "machine-b", func() { swapped = true }); err == nil || swapped {
		t.Fatalf("err %v, swapped %v", err, swapped)
	}
	if st := b.d.accountJoinStatus(); st == nil || st.State != "pending_approval" {
		t.Fatalf("meshJoin = %+v", st)
	}
}

// The account moved to another fleet, and this mesh still carries its binding. The service would not register the machine
// here, so the waiting sign-in must not count as finished.
func TestAnInviteToAMeshTheAccountLeftAsksForASignIn(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, _, b, _ := lockedPair(t, ctx, rs, "invite-displaced")
	acct := recoveryAccount("invite-displaced")
	old := founder(t, ctx, rs, "old-fleet", nil)
	if _, err := old.d.mesh().Append(old.id, mesh.TypeAccount, time.Now().UnixMilli(), mesh.Fields{Bind: &mesh.Account{
		LoginURL: f.URL, LoginKey: mesh.LoginKey(f.Key()), Sub: acct.Sub, AccountID: acct.AccountID, Provider: login.ProviderGoogle}}); err != nil {
		t.Fatal(err)
	}
	r := inviteJoin(t, b, old.invite(t, time.Minute))
	if v := b.d.view(); v.Account == nil || v.Account.AccountID != acct.AccountID {
		t.Fatalf("the joined mesh is bound to %+v, so this proves nothing", v.Account)
	}
	if st := b.d.AccountStatus(); r["requiresPostJoinSignIn"] != true || st.SignedIn {
		t.Fatalf("join answered %v, signedIn %v", r, st.SignedIn)
	}
}

func TestANewerSignInThatEndsInAConflictEndsTheOlderOne(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f, _, b, _ := lockedPair(t, ctx, rs, "newer-conflict")
	start, err := b.d.AccountLogin(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatal(err)
	}
	b.d.acctJoinMu.Lock()
	gen, held := b.d.acctJoin.gen, b.d.acctJoin.held != nil
	b.d.acctJoinMu.Unlock()
	if !held {
		t.Fatal("no sign-in is held, so this proves nothing")
	}
	var res AccountLoginResult
	if err := Call(b.st, Request{Op: "account.login.complete", Provider: login.ProviderGoogle, LoginURL: f.URL, DeviceCode: start.DeviceCode, Interval: 1, ExpiresIn: 30, HasHostPhones: true}, &res); err != nil {
		t.Fatal(err)
	}
	b.d.acctJoinMu.Lock()
	defer b.d.acctJoinMu.Unlock()
	if st := b.d.acctJoin.status; st == nil || st.State != "conflict_non_solo" || b.d.acctJoin.held != nil || b.d.acctJoin.gen == gen {
		t.Fatalf("status %+v, held %v, generation %d after %d", b.d.acctJoin.status, b.d.acctJoin.held != nil, b.d.acctJoin.gen, gen)
	}
}

func TestAPhoneInTheListDoesNotHideThatEveryMachineRefused(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	a := founder(t, ctx, rs, "a", nil)
	c := joiner(t, ctx, rs, a.invite(t, time.Minute), "c")
	bindTo(t, a, f, f.Key())
	listed := offeredBy(t, a)
	if _, err := c.d.mesh().Append(c.id, mesh.TypeRevoke, time.Now().UnixMilli(), mesh.Fields{Subjects: []string{ident.B64.EncodeToString(a.id.SignPub)}}); err != nil {
		t.Fatal(err)
	}
	if _, err := a.d.mesh().Merge(c.d.mesh().Records()); err != nil {
		t.Fatal(err)
	}
	j, phone := newcomer(t), newcomer(t)
	listed = append(listed, login.OfferedMember{NodeID: phone.NodeID(), SignPub: ident.B64.EncodeToString(phone.SignPub), NoisePub: ident.B64.EncodeToString(phone.NoisePub), Name: "phone", DeviceKind: "phone"})
	as := f.Issue(testSub, "me@example.com", j.SignPub, j.NoisePub, time.Now())
	_, _, err := AccountJoin(ctx, []string{rs.URL}, j, "j", as, listed)
	if v := judgeJoin(err, time.Now()); !v.refused || v.code != refusalNotMember {
		t.Fatalf("err = %v, verdict %+v", err, v)
	}
}
