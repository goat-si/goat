package daemon

import (
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net"
	"os"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// MaxPhoneAccountAdmits bounds queued mobile OAuth phone admission requests per host.
	MaxPhoneAccountAdmits = 16
	// PhoneAccountAdmitTTL bounds how long a queued mobile OAuth admission stays actionable.
	PhoneAccountAdmitTTL = 10 * time.Minute

	maxAccountPhoneSessions  = 4
	phoneAccountAdmitMaxBody = 4096
	accountRoomKeyFile       = "account-room-key.json"
	accountRoomKeyBytes      = 32
)

// PhoneAccountAdmitView is the sanitized view broadcast on `phone.account.watch` and returned by
// `phone.account.pending`. It never carries raw assertions, signatures, or Ed25519 signPub keys.
type PhoneAccountAdmitView struct {
	ID          string `json:"id"`
	DeviceName  string `json:"deviceName"`
	Platform    string `json:"platform"`
	Email       string `json:"email,omitempty"`
	Code        string `json:"code"`
	Fingerprint string `json:"fingerprint"`
	At          int64  `json:"at"`
	ExpiresAt   int64  `json:"expiresAt"`
}

// PhoneAccountAdmitAnswer is the local control response for `phone.account.answer`.
// When State == "approved", the local host persists NoisePub into `<data_dir>/mesh/phones.json`
// and updates `service.clients` so the phone connects as an ordinary revocable listed client.
type PhoneAccountAdmitAnswer struct {
	ID         string `json:"id"`
	State      string `json:"state"`
	MeshID     string `json:"meshId,omitempty"`
	AcctGen    uint64 `json:"acctGen"`
	AccountID  string `json:"accountId,omitempty"`
	DeviceName string `json:"deviceName,omitempty"`
	Platform   string `json:"platform,omitempty"`
	NoisePub   string `json:"noisePub,omitempty"`
	Email      string `json:"email,omitempty"`
}

// AccountRoomKeyResult is returned by local control op `account.room.key` so the host can
// deliver the 32-byte E2EE `pen-account-room-v1` key strictly over an already-admitted listed
// phone Noise_IK session (never via auth.trygoat.ai or the relay).
type AccountRoomKeyResult struct {
	AccountID string `json:"accountId"`
	MeshID    string `json:"meshId"`
	RoomKey   string `json:"roomKey"`
	RelayURL  string `json:"relayUrl,omitempty"`
}

type phoneAdmitEntry struct {
	ID          string
	MeshID      string
	AccountID   string
	JoinGen     uint64
	DeviceName  string
	Platform    string
	Email       string
	Code        string
	Fingerprint string
	NoisePub    string
	SignPub     string // kept in memory only for 24h deny cooldown; never serialized in views
	At          int64
	ExpiresAt   int64
}

type phoneAdmitBook struct {
	mu       sync.Mutex
	list     []phoneAdmitEntry
	watchers map[chan []byte]struct{}
}

func (b *phoneAdmitBook) pruneLocked(now time.Time) {
	nowMs := now.UnixMilli()
	b.list = slices.DeleteFunc(b.list, func(e phoneAdmitEntry) bool { return nowMs >= e.ExpiresAt })
}

func sanitizePhoneAdmitViews(entries []phoneAdmitEntry) []PhoneAccountAdmitView {
	out := make([]PhoneAccountAdmitView, 0, len(entries))
	for _, e := range entries {
		out = append(out, PhoneAccountAdmitView{
			ID:          e.ID,
			DeviceName:  e.DeviceName,
			Platform:    e.Platform,
			Email:       e.Email,
			Code:        e.Code,
			Fingerprint: e.Fingerprint,
			At:          e.At,
			ExpiresAt:   e.ExpiresAt,
		})
	}
	return out
}

func phoneAdmitJSONLine(entries []phoneAdmitEntry) []byte {
	line, _ := json.Marshal(map[string]any{
		"t":        "phone-account-admits",
		"requests": sanitizePhoneAdmitViews(entries),
	})
	return append(line, '\n')
}

func (b *phoneAdmitBook) publishLocked() {
	if len(b.watchers) == 0 {
		return
	}
	line := phoneAdmitJSONLine(b.list)
	for ch := range b.watchers {
		select {
		case ch <- line:
		default:
			close(ch)
			delete(b.watchers, ch)
		}
	}
}

func (b *phoneAdmitBook) add(e phoneAdmitEntry, now time.Time) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	b.list = slices.DeleteFunc(b.list, func(x phoneAdmitEntry) bool { return x.NoisePub == e.NoisePub })
	b.list = append(b.list, e)
	sort.SliceStable(b.list, func(i, j int) bool { return b.list[i].At < b.list[j].At })
	if len(b.list) > MaxPhoneAccountAdmits {
		b.list = b.list[len(b.list)-MaxPhoneAccountAdmits:]
	}
	b.publishLocked()
}

func (b *phoneAdmitBook) views(now time.Time) []PhoneAccountAdmitView {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	return sanitizePhoneAdmitViews(b.list)
}

func (b *phoneAdmitBook) take(id string, now time.Time) (phoneAdmitEntry, bool) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	for i, e := range b.list {
		if e.ID == id {
			b.list = append(b.list[:i], b.list[i+1:]...)
			b.publishLocked()
			return e, true
		}
	}
	return phoneAdmitEntry{}, false
}

func (b *phoneAdmitBook) clearAll() int {
	b.mu.Lock()
	defer b.mu.Unlock()
	n := len(b.list)
	if n == 0 {
		return 0
	}
	b.list = nil
	b.publishLocked()
	return n
}

func sanitizePhoneDeviceName(raw string) string {
	var out strings.Builder
	count := 0
	for _, r := range strings.TrimSpace(raw) {
		if unicode.IsControl(r) {
			continue
		}
		if count >= 64 {
			break
		}
		out.WriteRune(r)
		count++
	}
	name := strings.TrimSpace(out.String())
	if name == "" {
		return "Phone"
	}
	return name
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

func randomPhoneAdmitID() (string, error) {
	var raw [12]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(raw[:]), nil
}

type phoneAccountAdmitMsg struct {
	T          string          `json:"t"`
	Assertion  json.RawMessage `json:"assertion"`
	DeviceName string          `json:"deviceName"`
	Platform   string          `json:"platform"`
}

func (d *Daemon) acquireAccountPhoneSlot() bool {
	d.phoneAdmitSlotsMu.Lock()
	defer d.phoneAdmitSlotsMu.Unlock()
	if d.phoneAdmitSlots >= maxAccountPhoneSessions {
		return false
	}
	d.phoneAdmitSlots++
	return true
}

func (d *Daemon) releaseAccountPhoneSlot() {
	d.phoneAdmitSlotsMu.Lock()
	if d.phoneAdmitSlots > 0 {
		d.phoneAdmitSlots--
	}
	d.phoneAdmitSlotsMu.Unlock()
}

// serveAccountPhone handles kind 0x04 `stream: "account-phone"` admission requests from mobile
// clients authenticated via OAuth. It strictly enforces T1/T4/T6:
//   - Never commits as `accountVerified` (never bypasses `phones.json` / `dropClientsLocked`).
//   - Verifies the login assertion against the mesh account binding + 24h deny cooldown + deletion fence.
//   - Requires constant-time match between `assertion.NoisePub` and `sec.RemoteStatic`.
//   - Refuses current or revoked mesh members.
//   - Derives a 6-digit SAS bound to `sec.HandshakeHash` and queues a sanitized local-UI approval card.
func (d *Daemon) serveAccountPhone(ctx context.Context, sec *session.Secure) {
	if !d.acquireAccountPhoneSlot() {
		sec.Close(wire.CodeCaps)
		return
	}
	defer d.releaseAccountPhoneSlot()

	rctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	frame, err := sec.Recv(rctx)
	if err != nil || len(frame) > phoneAccountAdmitMaxBody {
		sec.Close(wire.CodeCrypto)
		return
	}
	defer zeroSecretBytes(frame)

	var req phoneAccountAdmitMsg
	if err := json.Unmarshal(frame, &req); err != nil || req.T != "phone-admit" || len(req.Assertion) == 0 {
		sec.Close(wire.CodeCrypto)
		return
	}

	d.acctSave.Lock()
	snapGen := d.acctGen
	d.acctSave.Unlock()

	v := d.view()
	if v == nil || v.Account == nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	snapMeshID := v.MeshID
	snapAccountID := v.Account.AccountID
	if snapAccountID == "" {
		snapAccountID = v.Account.Sub
	}
	remoteKey := ident.B64.EncodeToString(sec.RemoteStatic)
	// Refuse current or revoked mesh members from admitting through the phone path (T6).
	if memberOrRevoked(v, remoteKey) {
		sec.Close(wire.CodeNotAdmitted)
		return
	}

	claim, err := d.checkAssertion(req.Assertion, v)
	if err != nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	// Constant-time proof that the phone holding this Noise session owns the assertion (prevents relay/theft).
	if len(claim.NoisePub) != len(remoteKey) ||
		subtle.ConstantTimeCompare([]byte(claim.NoisePub), []byte(remoteKey)) != 1 {
		sec.Close(wire.CodeNotAdmitted)
		return
	}

	id, err := randomPhoneAdmitID()
	if err != nil {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	sas := session.PairSAS(sec.HandshakeHash)
	code := session.PairCode(sas)
	now := d.now()
	expiresAt := now.Add(PhoneAccountAdmitTTL)
	entry := phoneAdmitEntry{
		ID:          id,
		MeshID:      snapMeshID,
		AccountID:   snapAccountID,
		JoinGen:     snapGen,
		DeviceName:  sanitizePhoneDeviceName(req.DeviceName),
		Platform:    sanitizePhonePlatform(req.Platform),
		Email:       claim.Email,
		Code:        code,
		Fingerprint: ident.Fingerprint(sec.RemoteStatic),
		NoisePub:    remoteKey,
		SignPub:     claim.SignPub,
		At:          now.UnixMilli(),
		ExpiresAt:   expiresAt.UnixMilli(),
	}

	// Atomically verify logout/delete/mesh-replacement epoch under acctSave before enqueueing (P1 #4).
	d.acctSave.Lock()
	curV := d.view()
	curAccountID := ""
	if curV != nil && curV.Account != nil {
		curAccountID = curV.Account.AccountID
		if curAccountID == "" {
			curAccountID = curV.Account.Sub
		}
	}
	if d.isAccountDeleting() || d.acctGen != snapGen || curV == nil || curV.Account == nil ||
		curV.MeshID != snapMeshID || curAccountID != snapAccountID || d.pending.isDenied(claim.SignPub, now) {
		d.acctSave.Unlock()
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	d.phoneAdmits.add(entry, now)
	d.acctSave.Unlock()

	selfName := d.nodeName()
	resp, _ := json.Marshal(map[string]any{
		"t":           "queued",
		"id":          entry.ID,
		"code":        entry.Code,
		"machineName": selfName,
		"nodeId":      d.nodeID,
		"noisePub":    ident.B64.EncodeToString(d.id.NoisePub),
		"expiresAt":   expiresAt.UTC().Format(time.RFC3339),
	})
	if err := sec.Send(resp); err == nil {
		// Wait briefly for the phone to consume the reply and close the stream so our
		// FrameClose cannot race FrameData delivery on the relay mux.
		drainCtx, drainCancel := context.WithTimeout(ctx, 2*time.Second)
		_, _ = sec.Recv(drainCtx)
		drainCancel()
	}
	sec.Close(wire.CodeNormal)
}

func (d *Daemon) answerPhoneAccountAdmit(id string, accept bool) (PhoneAccountAdmitAnswer, error) {
	id = strings.TrimSpace(id)
	if id == "" {
		return PhoneAccountAdmitAnswer{}, errors.New("phone admit id is required")
	}
	// Serialize with logout, account deletion, and replaceMesh under acctSave (P1 #4).
	d.acctSave.Lock()
	defer d.acctSave.Unlock()

	now := d.now()
	entry, ok := d.phoneAdmits.take(id, now)
	if !ok {
		return PhoneAccountAdmitAnswer{ID: id, State: "absent"}, nil
	}
	if !accept {
		if entry.SignPub != "" {
			if err := d.pending.denyKey(entry.SignPub, now); err != nil {
				return PhoneAccountAdmitAnswer{}, err
			}
		}
		return PhoneAccountAdmitAnswer{ID: entry.ID, State: "denied"}, nil
	}
	// Re-verify account binding, mesh epoch, join generation, and deletion fence atomically.
	v := d.view()
	curAccountID := ""
	if v != nil && v.Account != nil {
		curAccountID = v.Account.AccountID
		if curAccountID == "" {
			curAccountID = v.Account.Sub
		}
	}
	if d.isAccountDeleting() || v == nil || v.Account == nil ||
		d.acctGen != entry.JoinGen || v.MeshID != entry.MeshID || curAccountID != entry.AccountID {
		return PhoneAccountAdmitAnswer{}, errors.New("this machine's account or mesh changed; request approval again")
	}
	if entry.SignPub != "" && d.pending.isDenied(entry.SignPub, now) {
		return PhoneAccountAdmitAnswer{}, errors.New("this device was denied; it may ask again after 24 hours")
	}
	return PhoneAccountAdmitAnswer{
		ID:         entry.ID,
		State:      "approved",
		MeshID:     entry.MeshID,
		AcctGen:    entry.JoinGen,
		AccountID:  entry.AccountID,
		DeviceName: entry.DeviceName,
		Platform:   entry.Platform,
		NoisePub:   entry.NoisePub,
		Email:      entry.Email,
	}, nil
}

// watchPhoneAccountAdmits streams sanitized mobile OAuth phone admission requests on the local control socket.
func (d *Daemon) watchPhoneAccountAdmits(ctx context.Context, c net.Conn, fail func(error)) {
	b := &d.phoneAdmits
	ch := make(chan []byte, 16)
	b.mu.Lock()
	if len(b.watchers) >= 8 {
		b.mu.Unlock()
		fail(errors.New("too many phone admit watchers"))
		return
	}
	if b.watchers == nil {
		b.watchers = make(map[chan []byte]struct{})
	}
	b.pruneLocked(d.now())
	b.watchers[ch] = struct{}{}
	first := phoneAdmitJSONLine(b.list)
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

type persistedAccountRoomKey struct {
	AccountID string `json:"accountId"`
	MeshID    string `json:"meshId"`
	Key       string `json:"key"`
}

// ensureAccountRoomKey returns (or mints once per accountId+meshId) the 32-byte E2EE room key
// for `pen-account-room-v1`. Always fenced under acctSave so logout, account deletion, and
// replaceMesh can never race or reuse a key from a previous mesh (P1 #5).
func (d *Daemon) ensureAccountRoomKey() (AccountRoomKeyResult, error) {
	d.acctSave.Lock()
	defer d.acctSave.Unlock()

	if d.isAccountDeleting() {
		return AccountRoomKeyResult{}, errors.New("account deletion is in progress")
	}
	v := d.view()
	if v == nil || v.Account == nil {
		return AccountRoomKeyResult{}, errors.New("mesh is not bound to an account")
	}
	accountID := strings.TrimSpace(v.Account.AccountID)
	d.mu.Lock()
	if d.localAcct == nil {
		d.mu.Unlock()
		return AccountRoomKeyResult{}, errors.New("not signed in")
	}
	if accountID == "" {
		accountID = strings.TrimSpace(d.localAcct.AccountID)
	}
	meshID := v.MeshID
	if accountID == "" || meshID == "" {
		d.mu.Unlock()
		return AccountRoomKeyResult{}, errors.New("account or mesh id unavailable")
	}
	var keyCopy []byte
	if len(d.localAcct.RoomKey) == accountRoomKeyBytes {
		keyCopy = append([]byte(nil), d.localAcct.RoomKey...)
	}
	d.mu.Unlock()

	if len(keyCopy) != accountRoomKeyBytes {
		if d.st != nil {
			var stored persistedAccountRoomKey
			if ok, err := d.st.ReadJSON(accountRoomKeyFile, &stored); err == nil && ok &&
				stored.AccountID == accountID && stored.MeshID == meshID {
				if dec, err := ident.B64.DecodeString(stored.Key); err == nil && len(dec) == accountRoomKeyBytes {
					keyCopy = dec
				}
			}
		}
		if len(keyCopy) != accountRoomKeyBytes {
			keyCopy = make([]byte, accountRoomKeyBytes)
			if _, err := rand.Read(keyCopy); err != nil {
				return AccountRoomKeyResult{}, err
			}
			if d.st != nil {
				if err := d.st.WriteJSON(accountRoomKeyFile, persistedAccountRoomKey{
					AccountID: accountID,
					MeshID:    meshID,
					Key:       ident.B64.EncodeToString(keyCopy),
				}, 0o600); err != nil {
					zeroSecretBytes(keyCopy)
					return AccountRoomKeyResult{}, err
				}
			}
		}
		d.mu.Lock()
		if d.localAcct == nil || d.isAccountDeleting() {
			d.mu.Unlock()
			zeroSecretBytes(keyCopy)
			return AccountRoomKeyResult{}, errors.New("not signed in")
		}
		zeroSecretBytes(d.localAcct.RoomKey)
		d.localAcct.RoomKey = append([]byte(nil), keyCopy...)
		d.mu.Unlock()
	}
	defer zeroSecretBytes(keyCopy)

	return AccountRoomKeyResult{
		AccountID: accountID,
		MeshID:    meshID,
		RoomKey:   ident.B64.EncodeToString(keyCopy),
		RelayURL:  d.relayURL(),
	}, nil
}

func (d *Daemon) clearAccountRoomKeyFile() error {
	if d.st == nil {
		return nil
	}
	if err := os.Remove(d.st.Path(accountRoomKeyFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return nil
}
