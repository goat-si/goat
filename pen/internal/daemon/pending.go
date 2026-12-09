package daemon

import (
	"context"
	"errors"
	"net"
	"slices"
	"sort"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

const (
	// MaxPending caps queued account requests (oldest dropped); PendingTTL is how long one stays.
	MaxPending = 32
	PendingTTL = 24 * time.Hour
	// DenyTTL is how long goat2-pen deny refuses a key.
	DenyTTL = 24 * time.Hour
)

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
}

type pendingFile struct {
	Pending []Pending        `json:"pending"`
	Denied  map[string]int64 `json:"denied"`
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

// pendingBook keeps pending.json: queued requests and keys denied for 24 hours.
type pendingBook struct {
	st       *state.Store
	mu       sync.Mutex
	list     []Pending
	denied   map[string]int64
	watchers map[chan []byte]struct{}
}

func loadPending(st *state.Store) (*pendingBook, error) {
	var f pendingFile
	if _, err := st.ReadJSON("pending.json", &f); err != nil {
		return nil, err
	}
	b := &pendingBook{st: st, denied: map[string]int64{}}
	for _, p := range f.Pending {
		if p.Card != nil && p.Card.Verify() == nil {
			b.list = append(b.list, p)
		}
	}
	for k, until := range f.Denied {
		b.denied[k] = until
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
}

func (b *pendingBook) saveLocked() error {
	unlock, err := b.st.Lock()
	if err != nil {
		return err
	}
	defer unlock()
	return b.st.WriteJSON("pending.json", pendingFile{Pending: b.list, Denied: b.denied}, 0o600)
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
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	b.list = slices.DeleteFunc(b.list, func(x Pending) bool { return x.SignPub == p.SignPub })
	b.list = append(b.list, p)
	sort.SliceStable(b.list, func(i, j int) bool { return b.list[i].At < b.list[j].At })
	if len(b.list) > MaxPending {
		b.list = b.list[len(b.list)-MaxPending:]
	}
	if err := b.saveLocked(); err != nil {
		return err
	}
	b.publishLocked()
	return nil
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
	b.mu.Lock()
	defer b.mu.Unlock()
	until, ok := b.denied[signPub]
	return ok && now.UnixMilli() < until
}

// find resolves a full fingerprint, or an 8-character id that exactly one request matches.
func (b *pendingBook) find(arg string, now time.Time) (Pending, error) {
	return MatchPending(b.all(now), arg)
}

// denyKey records a 24-hour denial for signPub without needing a pending machine-join entry
// (used when denying a mobile OAuth phone admission request so both account-phone and
// verifySameAccountClientAssertion fail closed for 24 hours).
func (b *pendingBook) denyKey(signPub string, now time.Time) error {
	if signPub == "" {
		return nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	b.denied[signPub] = now.Add(DenyTTL).UnixMilli()
	return b.saveLocked()
}

// remove drops a request; deny also refuses its key for 24 hours.
func (b *pendingBook) remove(p Pending, deny bool, now time.Time) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.list = slices.DeleteFunc(b.list, func(x Pending) bool { return x.SignPub == p.SignPub })
	if deny {
		b.denied[p.SignPub] = now.Add(DenyTTL).UnixMilli()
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
	if n == 0 && len(b.denied) == 0 {
		return 0, nil
	}
	b.list = nil
	clear(b.denied)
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
