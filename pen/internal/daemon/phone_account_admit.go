package daemon

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	phoneAccountStreamName      = "account-phone"
	maxPhoneAccountPending      = 16
	phoneAccountPendingTTL      = 5 * time.Minute
	phoneAccountReplaceCooldown = 5 * time.Second
	maxPhoneAccountWatchers     = 8
	phoneAccountMaxFrameBytes   = 4096
	phoneStagedBlockFile        = "phone_staged_block.json"
)

// PhoneAccountPendingView is the strictly sanitized non-secret projection of a pending mobile
// OAuth phone admission request surfaced over local control op `phone.account.watch` / `phone.account.pending`.
// Zero raw assertions, JWTs, signing keys, or card bytes ever appear here.
type PhoneAccountPendingView struct {
	RequestID   string `json:"requestId"`
	SASCode     string `json:"sasCode"`
	Fingerprint string `json:"fingerprint"`
	Name        string `json:"name"`
	Platform    string `json:"platform"`
	Email       string `json:"email,omitempty"`
	At          int64  `json:"at"`
	ExpiresAt   int64  `json:"expiresAt"`
}

// PhoneAccountClaimResult is returned by `phone.account.claim` to the local host so it can
// durably write phones.json and push service.clients while the phone's Noise key remains
// blocked in phone_staged_block.json until atomic `phone.account.commit`.
type PhoneAccountClaimResult struct {
	RequestID       string `json:"requestId"`
	ExpectedAcctGen uint64 `json:"expectedAcctGen"`
	NoisePub        string `json:"noisePub"`
	Name            string `json:"name"`
	Platform        string `json:"platform"`
	AccountID       string `json:"accountId"`
	MeshID          string `json:"meshId"`
}

// PhoneAccountCommitResult is returned by `phone.account.commit`.
type PhoneAccountCommitResult struct {
	RequestID string `json:"requestId"`
	Committed bool   `json:"committed"`
	Aborted   bool   `json:"aborted,omitempty"`
	Reason    string `json:"reason,omitempty"`
}

type phoneAdmitDecision struct {
	accepted      bool
	deviceID      string
	environmentID string
	label         string
	reason        string
}

type phoneAdmitEntry struct {
	requestID   string
	noisePub    string
	signPub     string
	name        string
	platform    string
	email       string
	accountID   string
	sub         string
	meshID      string
	loginURL    string
	bindingKid  string
	channel     string
	sas         string
	fingerprint string
	atMs        int64
	expiresAtMs int64
	committing  bool
	decided     chan phoneAdmitDecision
	once        sync.Once
}

func (e *phoneAdmitEntry) resolve(dec phoneAdmitDecision) {
	e.once.Do(func() {
		select {
		case e.decided <- dec:
		default:
		}
		close(e.decided)
	})
}

func (e *phoneAdmitEntry) view() PhoneAccountPendingView {
	return PhoneAccountPendingView{
		RequestID:   e.requestID,
		SASCode:     e.sas,
		Fingerprint: e.fingerprint,
		Name:        e.name,
		Platform:    e.platform,
		Email:       e.email,
		At:          e.atMs,
		ExpiresAt:   e.expiresAtMs,
	}
}

type stagedBlockFile struct {
	Blocked []string `json:"blocked"`
}

type phoneAdmitBook struct {
	mu           sync.Mutex
	st           *state.Store
	entries      map[string]*phoneAdmitEntry // keyed by full 128-bit requestId ("pa_<32hex>")
	byNoisePub   map[string]string           // noisePub -> active requestId
	lastStartMs  map[string]int64            // noisePub -> cooldown timestamp
	stagedBlocks map[string]struct{}         // noisePub -> blocked in admitClient until commit/abort; persisted 0600
	watchers     map[chan []byte]struct{}
}

func newPhoneAdmitBook(st *state.Store) (*phoneAdmitBook, error) {
	b := &phoneAdmitBook{
		st:           st,
		entries:      map[string]*phoneAdmitEntry{},
		byNoisePub:   map[string]string{},
		lastStartMs:  map[string]int64{},
		stagedBlocks: map[string]struct{}{},
		watchers:     map[chan []byte]struct{}{},
	}
	if st != nil {
		var f stagedBlockFile
		ok, err := st.ReadJSON(phoneStagedBlockFile, &f)
		if err != nil {
			return nil, fmt.Errorf("load %s: %w", phoneStagedBlockFile, err)
		}
		if ok {
			for _, key := range f.Blocked {
				if trimmed := strings.TrimSpace(key); trimmed != "" {
					b.stagedBlocks[trimmed] = struct{}{}
				}
			}
		}
	}
	return b, nil
}

func (b *phoneAdmitBook) saveStagedBlocksLocked() error {
	if b.st == nil {
		return nil
	}
	if len(b.stagedBlocks) == 0 {
		if err := os.Remove(b.st.Path(phoneStagedBlockFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		return nil
	}
	keys := make([]string, 0, len(b.stagedBlocks))
	for k := range b.stagedBlocks {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return b.st.WriteJSON(phoneStagedBlockFile, stagedBlockFile{Blocked: keys}, 0o600)
}

func (b *phoneAdmitBook) isStagedBlocked(noisePub string) bool {
	if b == nil {
		return false
	}
	b.mu.Lock()
	_, blocked := b.stagedBlocks[noisePub]
	b.mu.Unlock()
	return blocked
}

func (b *phoneAdmitBook) pruneLocked(nowMs int64) bool {
	changed := false
	for id, e := range b.entries {
		if e.expiresAtMs <= nowMs {
			delete(b.entries, id)
			if b.byNoisePub[e.noisePub] == id {
				delete(b.byNoisePub, e.noisePub)
			}
			e.resolve(phoneAdmitDecision{accepted: false, reason: "expired"})
			changed = true
		}
	}
	return changed
}

func (b *phoneAdmitBook) viewsLocked() []PhoneAccountPendingView {
	out := make([]PhoneAccountPendingView, 0, len(b.entries))
	for _, e := range b.entries {
		out = append(out, e.view())
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].At != out[j].At {
			return out[i].At < out[j].At
		}
		return out[i].RequestID < out[j].RequestID
	})
	return out
}

func phoneAccountWatchLine(views []PhoneAccountPendingView) []byte {
	if views == nil {
		views = []PhoneAccountPendingView{}
	}
	raw, _ := json.Marshal(map[string]any{
		"t":        "phone-account-pending",
		"requests": views,
	})
	return append(raw, '\n')
}

func (b *phoneAdmitBook) publishLocked() {
	if len(b.watchers) == 0 {
		return
	}
	line := phoneAccountWatchLine(b.viewsLocked())
	for ch := range b.watchers {
		select {
		case ch <- line:
		default:
			close(ch)
			delete(b.watchers, ch)
		}
	}
}

func generatePhoneRequestID() (string, error) {
	var raw [16]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", err
	}
	return "pa_" + hex.EncodeToString(raw[:]), nil
}

func validPhoneRequestID(id string) bool {
	if len(id) != 35 || !strings.HasPrefix(id, "pa_") {
		return false
	}
	for i := 3; i < len(id); i++ {
		c := id[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) {
			return false
		}
	}
	return true
}

func sanitizePhoneDisplayName(raw, fallback string) string {
	var b strings.Builder
	for _, r := range strings.TrimSpace(raw) {
		if r < 0x20 || r == 0x7f || r == '\u2028' || r == '\u2029' {
			continue
		}
		if b.Len() >= 64 {
			break
		}
		b.WriteRune(r)
	}
	out := strings.TrimSpace(b.String())
	if out != "" {
		return out
	}
	if fallback != "" {
		return fallback
	}
	return "Phone"
}

func sanitizePhonePlatform(raw string) string {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "ios":
		return "ios"
	case "android":
		return "android"
	default:
		return "mobile"
	}
}

func (d *Daemon) isStagedPhoneBlocked(noisePub string) bool {
	return d.phoneAdmits.isStagedBlocked(noisePub)
}

// abortAllPhoneAdmits cancels all waiting phone account admissions (e.g., on logout, delete, unbind, or stop).
// Non-blocking; safe to invoke while holding d.acctSave.
func (d *Daemon) abortAllPhoneAdmits(reason string) {
	if d.phoneAdmits == nil {
		return
	}
	b := d.phoneAdmits
	b.mu.Lock()
	var toAbort []*phoneAdmitEntry
	for id, e := range b.entries {
		delete(b.entries, id)
		toAbort = append(toAbort, e)
	}
	clear(b.byNoisePub)
	b.publishLocked()
	b.mu.Unlock()
	for _, e := range toAbort {
		e.resolve(phoneAdmitDecision{accepted: false, reason: reason})
	}
}

func (d *Daemon) phoneAccountViews() []PhoneAccountPendingView {
	if d.phoneAdmits == nil {
		return []PhoneAccountPendingView{}
	}
	b := d.phoneAdmits
	nowMs := d.now().UnixMilli()
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.pruneLocked(nowMs) {
		b.publishLocked()
	}
	return b.viewsLocked()
}

func (d *Daemon) watchPhoneAccountPending(ctx context.Context, c net.Conn, fail func(error)) {
	if d.phoneAdmits == nil {
		fail(errors.New("phone account admission unavailable"))
		return
	}
	b := d.phoneAdmits
	b.mu.Lock()
	if len(b.watchers) >= maxPhoneAccountWatchers {
		b.mu.Unlock()
		fail(errors.New("too many phone account watchers"))
		return
	}
	b.pruneLocked(d.now().UnixMilli())
	ch := make(chan []byte, 16)
	b.watchers[ch] = struct{}{}
	initial := phoneAccountWatchLine(b.viewsLocked())
	b.mu.Unlock()

	defer func() {
		b.mu.Lock()
		delete(b.watchers, ch)
		b.mu.Unlock()
	}()

	if _, err := c.Write(initial); err != nil {
		return
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		buf := make([]byte, 1)
		for {
			if _, err := c.Read(buf); err != nil {
				return
			}
		}
	}()
	for {
		select {
		case <-ctx.Done():
			return
		case <-done:
			return
		case line, ok := <-ch:
			if !ok {
				return
			}
			if _, err := c.Write(line); err != nil {
				return
			}
		}
	}
}

func (d *Daemon) bindingMatchesPhoneAdmit(v *mesh.View, e *phoneAdmitEntry) bool {
	if v == nil || v.Account == nil || v.MeshID != e.meshID {
		return false
	}
	a := v.Account
	if a.LoginURL != e.loginURL || a.LoginKey.Kid != e.bindingKid {
		return false
	}
	if a.AccountID != "" {
		return e.accountID != "" && a.AccountID == e.accountID
	}
	return a.Sub != "" && a.Sub == e.sub
}

// servePhoneAccountAdmit handles dedicated KindAccount (0x04, stream "account-phone") mobile
// OAuth phone admission sessions. It NEVER calls mesh.AdmitAccount and NEVER sets accountVerified:
// every new phone Noise key ALWAYS queues for explicit 1-click Desktop approval with matching SAS.
func (d *Daemon) servePhoneAccountAdmit(ctx context.Context, sec *session.Secure, slot *acctSlot) {
	if d.joiningOut.Load() != 0 || d.isAccountDeleting() || d.isSignedOutMarker() {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	d.accountAdmissions.Add(1)
	defer d.accountAdmissions.Add(-1)
	if d.joiningOut.Load() != 0 || d.isAccountDeleting() || d.isSignedOutMarker() {
		sec.Close(wire.CodeNotAdmitted)
		return
	}

	readCtx, readCancel := context.WithTimeout(ctx, 15*time.Second)
	raw, err := sec.Recv(readCtx)
	readCancel()
	if err != nil || len(raw) == 0 || len(raw) > phoneAccountMaxFrameBytes {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	var msg struct {
		T           string          `json:"t"`
		Assertion   json.RawMessage `json:"assertion"`
		DisplayName string          `json:"displayName"`
		Platform    string          `json:"platform"`
		AppVersion  string          `json:"appVersion"`
	}
	if err := json.Unmarshal(raw, &msg); err != nil || msg.T != "phone-assertion" || len(msg.Assertion) == 0 {
		sec.Close(wire.CodeNotAdmitted)
		return
	}

	v := d.view()
	claim, err := d.checkAssertion(msg.Assertion, v)
	if err != nil {
		reply, _ := json.Marshal(map[string]any{"t": "denied", "reason": "declined"})
		_ = sec.Send(reply)
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	remoteKey := ident.B64.EncodeToString(sec.RemoteStatic)
	if claim.NoisePub != remoteKey || memberOrRevoked(v, remoteKey) || d.svc.listedAnywhere(remoteKey) {
		reply, _ := json.Marshal(map[string]any{"t": "denied", "reason": "declined"})
		_ = sec.Send(reply)
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	if d.roomKeys != nil && d.roomKeys.isPhoneRevoked(remoteKey) {
		reply, _ := json.Marshal(map[string]any{"t": "denied", "reason": "declined"})
		_ = sec.Send(reply)
		sec.Close(wire.CodeNotAdmitted)
		return
	}

	d.mu.Lock()
	if slot != nil {
		slot.asserted = true
	}
	d.mu.Unlock()

	reqID, err := generatePhoneRequestID()
	if err != nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	now := d.now()
	nowMs := now.UnixMilli()
	expMs := now.Add(phoneAccountPendingTTL).UnixMilli()
	sas := session.PairCode(session.PairSAS(sec.HandshakeHash))
	fp := ident.Fingerprint(sec.RemoteStatic)

	entry := &phoneAdmitEntry{
		requestID:   reqID,
		noisePub:    remoteKey,
		signPub:     claim.SignPub,
		name:        sanitizePhoneDisplayName(msg.DisplayName, sec.Payload.Name),
		platform:    sanitizePhonePlatform(msg.Platform),
		email:       claim.Email,
		accountID:   claim.AccountID,
		sub:         claim.Sub,
		meshID:      v.MeshID,
		loginURL:    claim.Issuer,
		bindingKid:  claim.Kid,
		channel:     state.Channel,
		sas:         sas,
		fingerprint: fp,
		atMs:        nowMs,
		expiresAtMs: expMs,
		decided:     make(chan phoneAdmitDecision, 1),
	}

	b := d.phoneAdmits
	var replaced *phoneAdmitEntry
	b.mu.Lock()
	b.pruneLocked(nowMs)
	if prevAt, ok := b.lastStartMs[remoteKey]; ok && nowMs-prevAt < phoneAccountReplaceCooldown.Milliseconds() {
		b.mu.Unlock()
		sec.Close(wire.CodeCaps)
		return
	}
	if prevID, ok := b.byNoisePub[remoteKey]; ok {
		if prev := b.entries[prevID]; prev != nil {
			if prev.committing {
				b.mu.Unlock()
				sec.Close(wire.CodeCaps)
				return
			}
			delete(b.entries, prevID)
			replaced = prev
		}
		delete(b.byNoisePub, remoteKey)
	}
	if len(b.entries) >= maxPhoneAccountPending {
		b.mu.Unlock()
		reply, _ := json.Marshal(map[string]any{"t": "denied", "reason": "full"})
		_ = sec.Send(reply)
		sec.Close(wire.CodeCaps)
		return
	}
	b.entries[reqID] = entry
	b.byNoisePub[remoteKey] = reqID
	b.lastStartMs[remoteKey] = nowMs
	b.publishLocked()
	b.mu.Unlock()
	if replaced != nil {
		replaced.resolve(phoneAdmitDecision{accepted: false, reason: "expired"})
	}

	queuedPayload, _ := json.Marshal(map[string]any{
		"t":           "queued",
		"requestId":   reqID,
		"sas":         sas,
		"fingerprint": fp,
		"expiresAt":   expMs,
	})
	if err := sec.Send(queuedPayload); err != nil {
		b.mu.Lock()
		if cur := b.entries[reqID]; cur == entry && !cur.committing {
			delete(b.entries, reqID)
			if b.byNoisePub[remoteKey] == reqID {
				delete(b.byNoisePub, remoteKey)
			}
			b.publishLocked()
		}
		b.mu.Unlock()
		return
	}

	timer := time.NewTimer(phoneAccountPendingTTL)
	defer timer.Stop()

	select {
	case dec := <-entry.decided:
		if dec.accepted {
			admitted, _ := json.Marshal(map[string]any{
				"t":             "admitted",
				"deviceId":      dec.deviceID,
				"environmentId": dec.environmentID,
				"label":         dec.label,
			})
			_ = sec.Send(admitted)
			sec.Close(wire.CodeNormal)
			return
		}
		reason := dec.reason
		if reason == "" {
			reason = "declined"
		}
		denied, _ := json.Marshal(map[string]any{"t": "denied", "reason": reason})
		_ = sec.Send(denied)
		sec.Close(wire.CodeNotAdmitted)
	case <-timer.C:
		b.mu.Lock()
		if cur := b.entries[reqID]; cur == entry && !cur.committing {
			delete(b.entries, reqID)
			if b.byNoisePub[remoteKey] == reqID {
				delete(b.byNoisePub, remoteKey)
			}
			b.publishLocked()
		}
		b.mu.Unlock()
		denied, _ := json.Marshal(map[string]any{"t": "denied", "reason": "expired"})
		_ = sec.Send(denied)
		sec.Close(wire.CodeNotAdmitted)
	case <-ctx.Done():
		b.mu.Lock()
		if cur := b.entries[reqID]; cur == entry && !cur.committing {
			delete(b.entries, reqID)
			if b.byNoisePub[remoteKey] == reqID {
				delete(b.byNoisePub, remoteKey)
			}
			b.publishLocked()
		}
		b.mu.Unlock()
		sec.Close(wire.CodeNotAdmitted)
	}
}

// claimPhoneAccountAdmit is Step 1 of the fail-closed staged commit protocol:
// validates binding/expiry/account state under d.acctSave, transitions the request to committing,
// persists noisePub in phone_staged_block.json (surviving independent Pen restarts), and returns
// immutable phone fields + expectedAcctGen for Step 3.
func (d *Daemon) claimPhoneAccountAdmit(requestID string) (PhoneAccountClaimResult, error) {
	if !validPhoneRequestID(requestID) {
		return PhoneAccountClaimResult{}, errors.New("invalid phone request id")
	}
	if d.phoneAdmits == nil {
		return PhoneAccountClaimResult{}, errors.New("phone account admission unavailable")
	}
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	if d.isAccountDeleting() {
		return PhoneAccountClaimResult{}, errors.New("account deletion is in progress")
	}
	if d.isSignedOutMarker() {
		return PhoneAccountClaimResult{}, errors.New("account is signed out")
	}
	expectedGen := d.acctGen
	v := d.view()
	now := d.now()
	nowMs := now.UnixMilli()

	b := d.phoneAdmits
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.pruneLocked(nowMs) {
		b.publishLocked()
	}
	entry := b.entries[requestID]
	if entry == nil {
		return PhoneAccountClaimResult{}, errors.New("no pending phone request")
	}
	if entry.committing {
		return PhoneAccountClaimResult{}, errors.New("phone request already committing")
	}
	if !d.bindingMatchesPhoneAdmit(v, entry) {
		delete(b.entries, requestID)
		if b.byNoisePub[entry.noisePub] == requestID {
			delete(b.byNoisePub, entry.noisePub)
		}
		b.publishLocked()
		entry.resolve(phoneAdmitDecision{accepted: false, reason: "expired"})
		return PhoneAccountClaimResult{}, errors.New("mesh account binding changed")
	}
	if memberOrRevoked(v, entry.noisePub) || d.pending.isDenied(entry.signPub, now) {
		delete(b.entries, requestID)
		if b.byNoisePub[entry.noisePub] == requestID {
			delete(b.byNoisePub, entry.noisePub)
		}
		b.publishLocked()
		entry.resolve(phoneAdmitDecision{accepted: false, reason: "declined"})
		return PhoneAccountClaimResult{}, errors.New("phone key is revoked or denied")
	}
	if _, gone := v.Revoked[entry.signPub]; gone {
		return PhoneAccountClaimResult{}, errors.New("phone key was revoked")
	}
	if d.roomKeys != nil && d.roomKeys.isPhoneRevoked(entry.noisePub) {
		return PhoneAccountClaimResult{}, errors.New("phone key was revoked")
	}

	b.stagedBlocks[entry.noisePub] = struct{}{}
	if err := b.saveStagedBlocksLocked(); err != nil {
		delete(b.stagedBlocks, entry.noisePub)
		return PhoneAccountClaimResult{}, fmt.Errorf("persist staged phone fence: %w", err)
	}
	entry.committing = true
	return PhoneAccountClaimResult{
		RequestID:       entry.requestID,
		ExpectedAcctGen: expectedGen,
		NoisePub:        entry.noisePub,
		Name:            entry.name,
		Platform:        entry.platform,
		AccountID:       entry.accountID,
		MeshID:          entry.meshID,
	}, nil
}

// commitPhoneAccountAdmit is Step 3 of the fail-closed staged commit protocol:
// atomically verifies d.acctGen == expectedAcctGen, !deleting, !signedOut, and unchanged binding
// under d.acctSave; ONLY THEN removes noisePub from phone_staged_block.json (allowing KindSession 0x01)
// and sends {"t":"admitted",...} to the waiting phone. If any check fails, keeps noisePub blocked
// and returns Committed=false, Aborted=true so Host rolls back phones.json + service.clients first.
func (d *Daemon) commitPhoneAccountAdmit(requestID string, expectedAcctGen uint64, deviceID, envID, label string) (PhoneAccountCommitResult, error) {
	if !validPhoneRequestID(requestID) {
		return PhoneAccountCommitResult{}, errors.New("invalid phone request id")
	}
	if strings.TrimSpace(deviceID) == "" || strings.TrimSpace(envID) == "" {
		return PhoneAccountCommitResult{}, errors.New("deviceId and environmentId are required")
	}
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	b := d.phoneAdmits
	b.mu.Lock()
	entry := b.entries[requestID]
	if entry == nil || !entry.committing {
		b.mu.Unlock()
		return PhoneAccountCommitResult{RequestID: requestID, Committed: false, Aborted: true, Reason: "absent"}, nil
	}
	v := d.view()
	now := d.now()
	abortedReason := ""
	switch {
	case d.acctGen != expectedAcctGen:
		abortedReason = "account_state_changed"
	case d.isAccountDeleting():
		abortedReason = "account_deleting"
	case d.isSignedOutMarker():
		abortedReason = "signed_out"
	case !d.bindingMatchesPhoneAdmit(v, entry):
		abortedReason = "binding_changed"
	case memberOrRevoked(v, entry.noisePub) || d.pending.isDenied(entry.signPub, now):
		abortedReason = "revoked"
	case d.roomKeys != nil && d.roomKeys.isPhoneRevoked(entry.noisePub):
		abortedReason = "revoked"
	}
	if abortedReason != "" {
		// Keep noisePub in stagedBlocks until Host finishes rolling back phones.json & service.clients and calls abort.
		b.mu.Unlock()
		return PhoneAccountCommitResult{
			RequestID: requestID,
			Committed: false,
			Aborted:   true,
			Reason:    abortedReason,
		}, nil
	}

	delete(b.stagedBlocks, entry.noisePub)
	if err := b.saveStagedBlocksLocked(); err != nil {
		// Restore in-memory block if disk sync failed.
		b.stagedBlocks[entry.noisePub] = struct{}{}
		b.mu.Unlock()
		return PhoneAccountCommitResult{}, fmt.Errorf("clear staged phone fence: %w", err)
	}
	delete(b.entries, requestID)
	if b.byNoisePub[entry.noisePub] == requestID {
		delete(b.byNoisePub, entry.noisePub)
	}
	b.publishLocked()
	b.mu.Unlock()

	entry.resolve(phoneAdmitDecision{
		accepted:      true,
		deviceID:      strings.TrimSpace(deviceID),
		environmentID: strings.TrimSpace(envID),
		label:         strings.TrimSpace(label),
	})
	return PhoneAccountCommitResult{RequestID: requestID, Committed: true}, nil
}

// abortPhoneAccountAdmit releases a staged phone fence ONLY after Host confirms rollback of phones.json
// and service.clients, and closes any waiting phone stream with the supplied reason.
func (d *Daemon) abortPhoneAccountAdmit(requestID, noisePub, reason string) error {
	if d.phoneAdmits == nil {
		return nil
	}
	b := d.phoneAdmits
	b.mu.Lock()
	var entry *phoneAdmitEntry
	if validPhoneRequestID(requestID) {
		entry = b.entries[requestID]
		if entry != nil {
			delete(b.entries, requestID)
			if b.byNoisePub[entry.noisePub] == requestID {
				delete(b.byNoisePub, entry.noisePub)
			}
			if noisePub == "" {
				noisePub = entry.noisePub
			}
		}
	}
	if noisePub != "" {
		delete(b.stagedBlocks, noisePub)
	}
	err := b.saveStagedBlocksLocked()
	b.publishLocked()
	b.mu.Unlock()
	if entry != nil {
		r := strings.TrimSpace(reason)
		if r == "" {
			r = "declined"
		}
		entry.resolve(phoneAdmitDecision{accepted: false, reason: r})
	}
	return err
}

// denyPhoneAccountAdmit denies a pending phone request, records a 24h deny block on its signing key,
// and closes its waiting stream with 4401. Never touches machine joins in d.pending.list.
func (d *Daemon) denyPhoneAccountAdmit(requestID string) (PhoneAccountPendingView, error) {
	if !validPhoneRequestID(requestID) {
		return PhoneAccountPendingView{}, errors.New("invalid phone request id")
	}
	if d.phoneAdmits == nil {
		return PhoneAccountPendingView{}, errors.New("phone account admission unavailable")
	}
	b := d.phoneAdmits
	now := d.now()
	b.mu.Lock()
	b.pruneLocked(now.UnixMilli())
	entry := b.entries[requestID]
	if entry == nil {
		b.mu.Unlock()
		return PhoneAccountPendingView{}, errors.New("no pending phone request")
	}
	if entry.committing {
		b.mu.Unlock()
		return PhoneAccountPendingView{}, errors.New("phone request already committing")
	}
	delete(b.entries, requestID)
	if b.byNoisePub[entry.noisePub] == requestID {
		delete(b.byNoisePub, entry.noisePub)
	}
	delete(b.stagedBlocks, entry.noisePub)
	_ = b.saveStagedBlocksLocked()
	view := entry.view()
	b.publishLocked()
	b.mu.Unlock()

	if d.pending != nil && entry.signPub != "" {
		_ = d.pending.denyKey(entry.signPub, now)
	}
	entry.resolve(phoneAdmitDecision{accepted: false, reason: "declined"})
	return view, nil
}
