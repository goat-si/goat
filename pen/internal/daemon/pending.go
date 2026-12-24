package daemon

import (
	"cmp"
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"math/big"
	"net"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

const (
	// MaxPending caps queued account requests (oldest dropped); PendingTTL is how long one stays.
	MaxPending = 32
	PendingTTL = 24 * time.Hour
	// denyStrikeWindow is how long a denial counts toward the next one's length (denyTTL).
	denyStrikeWindow = 24 * time.Hour
	// qrReuseMin is the lifetime a live QR challenge must have left to be handed out again for a repeated request.
	qrReuseMin = 30 * time.Second

	// Short-lived Scenario 1 QR challenge bounds and rate limits (C4 T1/T3).
	DefaultQRChallengeTTL = 90 * time.Second
	MinQRChallengeTTL     = 60 * time.Second
	MaxQRChallengeTTL     = 120 * time.Second
	QRRateLimitMax        = 5
	QRRateLimitWindow     = 5 * time.Minute
)

// deniedReason is the refusal of a denied key. Joiners match its beginning (refusalCodeOf), so it stays as it is.
const deniedReason = "a member denied this machine; it may ask again later"

// denyTTL is how long a key is refused after its strikes-th denial within denyStrikeWindow of the one before.
func denyTTL(strikes int) time.Duration {
	switch {
	case strikes <= 1:
		return 15 * time.Minute
	case strikes == 2:
		return 2 * time.Hour
	default:
		return 24 * time.Hour
	}
}

// ErrQRRateLimited is returned when more than 5 QR challenges are minted/refreshed within 5 minutes.
var ErrQRRateLimited = errors.New("qr_rate_limited: too many QR challenges issued; try again shortly")

// Pending is a queued account join on a locked mesh.
type Pending struct {
	// ID is the first 8 characters of the fingerprint ("XXXX XXXX").
	ID          string `json:"id"`
	Fingerprint string `json:"fingerprint"`
	Name        string `json:"name"`
	NodeID      string `json:"nodeId"`
	SignPub     string `json:"signPub"`
	Email       string `json:"email"`
	Sub         string `json:"sub"`
	AccountID   string `json:"accountId,omitempty"`
	// Kid is the login key the request's assertion was checked against ("" in older entries).
	Kid string `json:"kid,omitempty"`
	// Issuer is the login service URL it was checked against ("" in older entries).
	Issuer    string     `json:"issuer,omitempty"`
	Assertion string     `json:"assertion"`
	At        int64      `json:"at"`
	Card      *mesh.Card `json:"card"`
	// Scenario 1 Mobile QR approval fields (persisted in 0600 pending.json; never exposed in PendingView).
	RequestID          string `json:"requestId,omitempty"`
	QRChallenge        string `json:"qrChallenge,omitempty"`
	QRExpiresAt        int64  `json:"qrExpiresAt,omitempty"`
	QRUsed             bool   `json:"qrUsed,omitempty"`
	VerifyCode         string `json:"verifyCode,omitempty"`
	DeviceOS           string `json:"deviceOs,omitempty"`
	ObservedRemoteAddr string `json:"observedRemoteAddr,omitempty"`
	HostFingerprint    string `json:"hostFingerprint,omitempty"`
	MeshID             string `json:"meshId,omitempty"`
	ApproverNodeID     string `json:"approverNodeId,omitempty"`
	AcctGen            uint64 `json:"acctGen,omitempty"`
}

// denySubject is what a denial remembers about the machine or phone it refuses.
type denySubject struct {
	ID, Fingerprint, Name, NoisePub string
}

// denyMeta is one denial's details, by signing key beside pendingFile.Denied. It outlives Until so that the next
// denial within denyStrikeWindow lasts longer. NoisePub lets the refused machine itself ask for its state
// (pendingBook.status); neither key ever leaves this file.
type denyMeta struct {
	ID           string `json:"id"`
	Fingerprint  string `json:"fingerprint"`
	Name         string `json:"name"`
	NoisePub     string `json:"noisePub"`
	Strikes      int    `json:"strikes"`
	LastDeniedAt int64  `json:"lastDeniedAt"`
	Until        int64  `json:"until"`
}

// pendingFile is pending.json. Denied alone decides whether a key is refused, so an older pen that knows nothing of
// DenyMeta refuses the same keys.
type pendingFile struct {
	Pending  []Pending           `json:"pending"`
	Denied   map[string]int64    `json:"denied"`
	DenyMeta map[string]denyMeta `json:"denyMeta,omitempty"`
}

// DeniedView is one denial as op account.denied lists it, without any key.
type DeniedView struct {
	ID            string `json:"id"`
	Fingerprint   string `json:"fingerprint"`
	Name          string `json:"name"`
	DeniedUntilMs int64  `json:"deniedUntilMs"`
	Strikes       int    `json:"strikes"`
}

// PendingView is the sanitized non-secret view of a queued account join for watch/UI/HTTP consumers.
type PendingView struct {
	ID          string `json:"id"`
	Fingerprint string `json:"fingerprint"`
	Name        string `json:"name"`
	NodeID      string `json:"nodeId"`
	Email       string `json:"email,omitempty"`
	At          int64  `json:"at"`
	ExpiresAt   int64  `json:"expiresAt"`
}

// pendingBook keeps pending.json: queued requests and the denied keys.
type pendingBook struct {
	st       *state.Store
	mu       sync.Mutex
	list     []Pending
	denied   map[string]int64
	denyMeta map[string]denyMeta
	qrIssued []int64
	watchers map[chan []byte]struct{}
}

func clampQRTTL(ttl time.Duration) time.Duration {
	if ttl <= 0 {
		return DefaultQRChallengeTTL
	}
	if ttl < MinQRChallengeTTL {
		return MinQRChallengeTTL
	}
	if ttl > MaxQRChallengeTTL {
		return MaxQRChallengeTTL
	}
	return ttl
}

func randomToken128() (string, error) {
	var raw [16]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", err
	}
	return ident.B64.EncodeToString(raw[:]), nil
}

func randomVerifyCode6() (string, error) {
	n, err := rand.Int(rand.Reader, big.NewInt(1_000_000))
	if err != nil {
		return "", err
	}
	v := n.Int64()
	return fmt.Sprintf("%03d %03d", v/1000, v%1000), nil
}

func sanitizeDeviceOS(raw string) string {
	var out strings.Builder
	for _, r := range strings.ToLower(strings.TrimSpace(raw)) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') || r == '-' || r == '_' || r == '.' {
			out.WriteRune(r)
			if out.Len() >= 32 {
				break
			}
		}
	}
	return out.String()
}

func sanitizeIPRegion(raw string) string {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return ""
	}
	if host, _, err := net.SplitHostPort(raw); err == nil && host != "" {
		raw = host
	}
	var out strings.Builder
	for _, r := range raw {
		if unicode.IsControl(r) {
			continue
		}
		out.WriteRune(r)
		if out.Len() >= 64 {
			break
		}
	}
	return strings.TrimSpace(out.String())
}

func (b *pendingBook) allowQRIssueLocked(now time.Time) error {
	nowMs := now.UnixMilli()
	cutoff := nowMs - QRRateLimitWindow.Milliseconds()
	kept := b.qrIssued[:0]
	for _, ts := range b.qrIssued {
		if ts > cutoff {
			kept = append(kept, ts)
		}
	}
	b.qrIssued = kept
	if len(b.qrIssued) >= QRRateLimitMax {
		return ErrQRRateLimited
	}
	b.qrIssued = append(b.qrIssued, nowMs)
	return nil
}

func loadPending(st *state.Store) (*pendingBook, error) {
	var f pendingFile
	if _, err := st.ReadJSON("pending.json", &f); err != nil {
		return nil, err
	}
	b := &pendingBook{st: st, denied: map[string]int64{}, denyMeta: map[string]denyMeta{}}
	for _, p := range f.Pending {
		if p.Card != nil && p.Card.Verify() == nil {
			b.list = append(b.list, p)
		}
	}
	for k, until := range f.Denied {
		b.denied[k] = until
	}
	for k, m := range f.DenyMeta {
		b.denyMeta[k] = m
	}
	return b, nil
}

func (b *pendingBook) pruneLocked(now time.Time) {
	b.list = slices.DeleteFunc(b.list, func(p Pending) bool { return now.Sub(time.UnixMilli(p.At)) >= PendingTTL })
	for k, until := range b.denied {
		if now.UnixMilli() >= until {
			delete(b.denied, k)
		}
	}
	for k, m := range b.denyMeta {
		if _, active := b.denied[k]; !active && now.UnixMilli()-m.LastDeniedAt >= denyStrikeWindow.Milliseconds() {
			delete(b.denyMeta, k)
		}
	}
}

// denyLocked refuses signPub for the length its strikes give (denyTTL). A denial an older pen wrote has no details and
// counts as one strike.
func (b *pendingBook) denyLocked(signPub string, who denySubject, now time.Time) {
	nowMs := now.UnixMilli()
	strikes := 1
	if prev, ok := b.denyMeta[signPub]; ok {
		if nowMs-prev.LastDeniedAt < denyStrikeWindow.Milliseconds() {
			strikes = max(prev.Strikes, 1) + 1
		}
	} else if until, ok := b.denied[signPub]; ok && nowMs < until {
		strikes = 2
	}
	until := now.Add(denyTTL(strikes)).UnixMilli()
	b.denied[signPub] = until
	b.denyMeta[signPub] = denyMeta{ID: who.ID, Fingerprint: who.Fingerprint, Name: who.Name, NoisePub: who.NoisePub,
		Strikes: strikes, LastDeniedAt: nowMs, Until: until}
}

// deniedUntilLocked is when signPub's denial ends, 0 when it is not denied.
func (b *pendingBook) deniedUntilLocked(signPub string, now time.Time) int64 {
	if until, ok := b.denied[signPub]; ok && now.UnixMilli() < until {
		return until
	}
	return 0
}

// deniedUntil is deniedUntilLocked under the book's lock.
func (b *pendingBook) deniedUntil(signPub string, now time.Time) int64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.deniedUntilLocked(signPub, now)
}

// deniedViewLocked shows one denial. One without details is named by the fingerprint of its signing key, a hash.
func (b *pendingBook) deniedViewLocked(signPub string) DeniedView {
	v := DeniedView{DeniedUntilMs: b.denied[signPub], Strikes: 1}
	if m, ok := b.denyMeta[signPub]; ok {
		v.ID, v.Fingerprint, v.Name, v.Strikes = m.ID, m.Fingerprint, m.Name, m.Strikes
	}
	if v.Fingerprint == "" {
		raw, err := ident.DecodeKey(signPub)
		if err != nil {
			raw = []byte(signPub)
		}
		v.Fingerprint = ident.Fingerprint(raw)
		v.ID = v.Fingerprint[:9]
	}
	return v
}

// deniedViews lists the denials in force, the one ending first first.
func (b *pendingBook) deniedViews(now time.Time) []DeniedView {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	out := make([]DeniedView, 0, len(b.denied))
	for k := range b.denied {
		out = append(out, b.deniedViewLocked(k))
	}
	slices.SortFunc(out, func(x, y DeniedView) int {
		return cmp.Or(cmp.Compare(x.DeniedUntilMs, y.DeniedUntilMs), strings.Compare(x.Fingerprint, y.Fingerprint))
	})
	return out
}

// undeny ends the one denial that subject (a full fingerprint or an 8-character id) names and forgets its strikes. It
// reports whether there was one.
func (b *pendingBook) undeny(subject string, now time.Time) (bool, error) {
	want := NormalizeFingerprint(subject)
	if len(want) != 8 && len(want) != 40 {
		return false, errors.New("give the denial's id (8 characters) or the full fingerprint (40)")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	var hits []string
	for k := range b.denied {
		fp := NormalizeFingerprint(b.deniedViewLocked(k).Fingerprint)
		if want == fp || (len(want) == 8 && strings.HasPrefix(fp, want)) {
			hits = append(hits, k)
		}
	}
	switch len(hits) {
	case 0:
		return false, nil
	case 1:
	default:
		return false, fmt.Errorf("%d denials match %q; give the full fingerprint", len(hits), subject)
	}
	k := hits[0]
	until := b.denied[k]
	meta, hadMeta := b.denyMeta[k]
	delete(b.denied, k)
	delete(b.denyMeta, k)
	if err := b.saveLocked(); err != nil {
		b.denied[k] = until
		if hadMeta {
			b.denyMeta[k] = meta
		}
		return false, err
	}
	return true, nil
}

// status is what the machine whose session proved noisePub may learn about its own request: denied (until when), or
// queued, with qrStale when its QR challenge was burned or belongs to an earlier account epoch. ok is false when the
// book holds nothing of it.
func (b *pendingBook) status(noisePub string, acctGen uint64, now time.Time) (st mesh.PendingStatus, ok bool) {
	if noisePub == "" {
		return mesh.PendingStatus{}, false
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	for k, m := range b.denyMeta {
		if m.NoisePub == noisePub {
			if until := b.deniedUntilLocked(k, now); until != 0 {
				return mesh.PendingStatus{Status: mesh.PendingDenied, DeniedUntilMs: until}, true
			}
		}
	}
	for _, p := range b.list {
		if p.Card != nil && p.Card.C.NoisePub == noisePub {
			return mesh.PendingStatus{Status: mesh.PendingQueued, QRStale: p.QRUsed || p.AcctGen != acctGen}, true
		}
	}
	return mesh.PendingStatus{}, false
}

func (b *pendingBook) saveLocked() error {
	unlock, err := b.st.Lock()
	if err != nil {
		return err
	}
	defer unlock()
	return b.st.WriteJSON("pending.json", pendingFile{Pending: b.list, Denied: b.denied, DenyMeta: b.denyMeta}, 0o600)
}

func (b *pendingBook) publishLocked() {
	if len(b.watchers) == 0 {
		return
	}
	line := pendingJSONLine(b.list)
	for ch := range b.watchers {
		select {
		case ch <- line:
		default:
			close(ch)
			delete(b.watchers, ch)
		}
	}
}

// add queues p, replacing an older request of the same key and dropping the oldest past 32.
func (b *pendingBook) add(p Pending, now time.Time) error {
	_, err := b.addWithQR(p, now, false)
	return err
}

// addWithQR is add for a request that carries a fresh QR challenge, and returns the request as it was queued. A repeated
// request whose earlier answer was lost gets its live challenge back, so retries do not use up the limit every joiner
// shares. Past the limit the request is queued without a challenge: a person can still approve it on the member.
func (b *pendingBook) addWithQR(p Pending, now time.Time, withQR bool) (Pending, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	if withQR {
		if old, ok := b.reusableQRLocked(p, now); ok {
			p.RequestID, p.QRChallenge, p.QRExpiresAt, p.VerifyCode = old.RequestID, old.QRChallenge, old.QRExpiresAt, old.VerifyCode
		} else if err := b.allowQRIssueLocked(now); err != nil {
			p.RequestID, p.QRChallenge, p.QRExpiresAt, p.VerifyCode, p.QRUsed = "", "", 0, "", true
		}
	}
	b.list = slices.DeleteFunc(b.list, func(x Pending) bool { return x.SignPub == p.SignPub })
	b.list = append(b.list, p)
	sort.SliceStable(b.list, func(i, j int) bool { return b.list[i].At < b.list[j].At })
	if len(b.list) > MaxPending {
		b.list = b.list[len(b.list)-MaxPending:]
	}
	if err := b.saveLocked(); err != nil {
		return Pending{}, err
	}
	b.publishLocked()
	return p, nil
}

// reusableQRLocked finds the live challenge an earlier request of the same machine (both keys), mesh and account epoch
// still holds.
func (b *pendingBook) reusableQRLocked(p Pending, now time.Time) (Pending, bool) {
	for _, x := range b.list {
		if x.SignPub == p.SignPub && x.Card != nil && p.Card != nil && x.Card.C.NoisePub == p.Card.C.NoisePub &&
			x.MeshID == p.MeshID && x.AcctGen == p.AcctGen && x.ApproverNodeID == p.ApproverNodeID &&
			!x.QRUsed && x.QRChallenge != "" && x.QRExpiresAt-now.UnixMilli() >= qrReuseMin.Milliseconds() {
			return x, true
		}
	}
	return Pending{}, false
}

// refreshQRForNoise rotates the short-lived QR challenge and independent 6-digit verifyCode for
// an already-queued machine matching noisePub.
func (b *pendingBook) refreshQRForNoise(
	noisePub string,
	ttl time.Duration,
	now time.Time,
	acctGen uint64,
	meshID, approverNodeID string,
	check func(Pending) error,
) (Pending, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	idx := -1
	for i := range b.list {
		if b.list[i].Card != nil && b.list[i].Card.C.NoisePub == noisePub {
			idx = i
			break
		}
	}
	if idx < 0 {
		return Pending{}, errors.New("no pending join request for this device")
	}
	if b.deniedUntilLocked(b.list[idx].SignPub, now) != 0 {
		return Pending{}, errors.New(deniedReason)
	}
	if check != nil {
		if err := check(b.list[idx]); err != nil {
			return Pending{}, err
		}
	}
	if err := b.allowQRIssueLocked(now); err != nil {
		return Pending{}, err
	}
	reqID, err := randomToken128()
	if err != nil {
		return Pending{}, err
	}
	challenge, err := randomToken128()
	if err != nil {
		return Pending{}, err
	}
	code, err := randomVerifyCode6()
	if err != nil {
		return Pending{}, err
	}
	prev := b.list[idx]
	next := prev
	next.RequestID = reqID
	next.QRChallenge = challenge
	next.QRExpiresAt = now.Add(clampQRTTL(ttl)).UnixMilli()
	next.QRUsed = false
	next.VerifyCode = code
	next.MeshID = meshID
	next.ApproverNodeID = approverNodeID
	next.AcctGen = acctGen
	b.list[idx] = next
	if err := b.saveLocked(); err != nil {
		b.list[idx] = prev
		return Pending{}, err
	}
	return next, nil
}

// clearQRChallenges burns and scrubs active QR challenges on all queued entries (logout/unbind).
func (b *pendingBook) clearQRChallenges() error {
	if b == nil {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	changed := false
	for i := range b.list {
		if b.list[i].QRChallenge != "" || b.list[i].VerifyCode != "" || !b.list[i].QRUsed {
			b.list[i].QRChallenge = ""
			b.list[i].VerifyCode = ""
			b.list[i].QRExpiresAt = 0
			b.list[i].QRUsed = true
			changed = true
		}
	}
	if !changed {
		return nil
	}
	return b.saveLocked()
}

func (b *pendingBook) all(now time.Time) []Pending {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	return append([]Pending(nil), b.list...)
}

func (b *pendingBook) views(now time.Time) []PendingView {
	return sanitizePendingViews(b.all(now))
}

func (b *pendingBook) isDenied(signPub string, now time.Time) bool {
	return b.deniedUntil(signPub, now) != 0
}

// find resolves a full fingerprint, or an 8-character id that exactly one request matches.
func (b *pendingBook) find(arg string, now time.Time) (Pending, error) {
	return MatchPending(b.all(now), arg)
}

// denyKey denies signPub without needing a pending machine-join entry (used when denying a mobile OAuth phone admission
// request so both account-phone and verifySameAccountClientAssertion fail closed while the denial lasts).
func (b *pendingBook) denyKey(signPub string, who denySubject, now time.Time) error {
	if signPub == "" {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	b.denyLocked(signPub, who, now)
	return b.saveLocked()
}

// remove drops a request; deny also refuses its key (denyLocked).
func (b *pendingBook) remove(p Pending, deny bool, now time.Time) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.list = slices.DeleteFunc(b.list, func(x Pending) bool { return x.SignPub == p.SignPub })
	if deny {
		b.pruneLocked(now)
		who := denySubject{ID: p.ID, Fingerprint: p.Fingerprint, Name: p.Name}
		if p.Card != nil {
			who.NoisePub = p.Card.C.NoisePub
		}
		b.denyLocked(p.SignPub, who, now)
	}
	if err := b.saveLocked(); err != nil {
		return err
	}
	b.publishLocked()
	return nil
}

// clearAll removes all pending account join requests and denial records.
func (b *pendingBook) clearAll() (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	n := len(b.list)
	if n == 0 && len(b.denied) == 0 && len(b.denyMeta) == 0 {
		return 0, nil
	}
	b.list = nil
	clear(b.denied)
	clear(b.denyMeta)
	if err := b.saveLocked(); err != nil {
		return n, err
	}
	b.publishLocked()
	return n, nil
}

// watchPending streams sanitized pending account join requests on the local control socket.
func (d *Daemon) watchPending(ctx context.Context, c net.Conn, fail func(error)) {
	b := d.pending
	ch := make(chan []byte, 16)
	b.mu.Lock()
	if len(b.watchers) >= 8 {
		b.mu.Unlock()
		fail(errors.New("too many pending watchers"))
		return
	}
	if b.watchers == nil {
		b.watchers = make(map[chan []byte]struct{})
	}
	b.pruneLocked(d.now())
	b.watchers[ch] = struct{}{}
	first := pendingJSONLine(b.list)
	b.mu.Unlock()
	defer func() {
		b.mu.Lock()
		delete(b.watchers, ch)
		b.mu.Unlock()
	}()
	if _, err := c.Write(first); err != nil {
		return
	}
	gone := clientGone(c)
	for {
		select {
		case p, ok := <-ch:
			if !ok {
				return
			}
			if _, err := c.Write(p); err != nil {
				return
			}
		case <-gone:
			return
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		}
	}
}
