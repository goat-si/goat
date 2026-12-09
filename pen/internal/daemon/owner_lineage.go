package daemon

import (
	"container/list"
	"errors"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

var (
	// ErrInvalidOwnerLineage is returned when a lineage claim lacks required fields or has generation 0.
	ErrInvalidOwnerLineage = errors.New("daemon: invalid owner lineage")
	// ErrSplitBrainOwnerLineage is returned when a competing second lineage/mesh attempts to claim an account's single owner slot.
	ErrSplitBrainOwnerLineage = errors.New("daemon: split-brain owner lineage conflict")
	// ErrStaleOwnerLineageGeneration is returned when a claim or transfer does not advance generation monotonically.
	ErrStaleOwnerLineageGeneration = errors.New("daemon: stale owner lineage generation")
	// ErrOwnerLineageNotFound is returned when verifying, transferring, or releasing an account with no claimed owner slot.
	ErrOwnerLineageNotFound = errors.New("daemon: owner lineage slot not found")
)

// CanonicalOwnerLineage is the single canonical owner lineage admitted for an AccountSub.
type CanonicalOwnerLineage struct {
	AccountSub  string    `json:"accountSub"`
	LineageID   string    `json:"lineageId"`
	MeshID      string    `json:"meshId,omitempty"`
	OwnerNodeID string    `json:"ownerNodeId,omitempty"`
	Generation  uint64    `json:"generation"`
	Lamport     uint64    `json:"lamport,omitempty"`
	UpdatedAt   time.Time `json:"updatedAt"`
}

// DefaultMaxOwnerLineageSlots bounds tombstone history retained by OwnerLineageGuard.
const DefaultMaxOwnerLineageSlots = 65536

type ownerLineageTombstone struct {
	accountSub string
	maxGen     uint64
	updatedAt  time.Time
	orderElem  *list.Element
}

// OwnerLineageGuard enforces the strict 1-slot canonical owner lineage invariant per AccountSub
// so no split-brain ownership can ever be admitted concurrently or sequentially without an
// authorized monotonic transfer.
type OwnerLineageGuard struct {
	nowFn         func() time.Time
	maxTombstones int

	mu         sync.Mutex
	slots      map[string]CanonicalOwnerLineage
	tombstones map[string]*ownerLineageTombstone
	tombOrder  *list.List
}

// NewOwnerLineageGuard constructs an empty 1-slot owner lineage guard.
func NewOwnerLineageGuard(now func() time.Time) *OwnerLineageGuard {
	if now == nil {
		now = time.Now
	}
	return &OwnerLineageGuard{
		nowFn:         now,
		maxTombstones: DefaultMaxOwnerLineageSlots,
		slots:         make(map[string]CanonicalOwnerLineage),
		tombstones:    make(map[string]*ownerLineageTombstone),
		tombOrder:     list.New(),
	}
}

func (g *OwnerLineageGuard) deleteTombstoneLocked(accountSub string) {
	if cur, ok := g.tombstones[accountSub]; ok {
		if cur.orderElem != nil {
			g.tombOrder.Remove(cur.orderElem)
			cur.orderElem = nil
		}
		delete(g.tombstones, accountSub)
	}
}

func (g *OwnerLineageGuard) recordTombstoneLocked(accountSub string, gen uint64, now time.Time) {
	if accountSub == "" || gen == 0 {
		return
	}
	if cur, ok := g.tombstones[accountSub]; ok {
		if gen > cur.maxGen {
			cur.maxGen = gen
		}
		cur.updatedAt = now
		if cur.orderElem != nil {
			g.tombOrder.MoveToBack(cur.orderElem)
		}
		return
	}
	capLimit := g.maxTombstones
	if capLimit <= 0 {
		capLimit = DefaultMaxOwnerLineageSlots
	}
	for len(g.tombstones) >= capLimit {
		front := g.tombOrder.Front()
		if front == nil {
			break
		}
		oldest := front.Value.(*ownerLineageTombstone)
		g.tombOrder.Remove(front)
		oldest.orderElem = nil
		delete(g.tombstones, oldest.accountSub)
	}
	t := &ownerLineageTombstone{
		accountSub: accountSub,
		maxGen:     gen,
		updatedAt:  now,
	}
	t.orderElem = g.tombOrder.PushBack(t)
	g.tombstones[accountSub] = t
}

func normalizeOwnerLineage(c CanonicalOwnerLineage, now time.Time) (CanonicalOwnerLineage, error) {
	c.AccountSub = strings.TrimSpace(c.AccountSub)
	c.LineageID = strings.TrimSpace(c.LineageID)
	c.MeshID = strings.TrimSpace(c.MeshID)
	c.OwnerNodeID = strings.TrimSpace(c.OwnerNodeID)
	if c.LineageID == "" && c.MeshID != "" {
		c.LineageID = c.MeshID
	}
	if c.AccountSub == "" || c.LineageID == "" || c.Generation == 0 {
		return CanonicalOwnerLineage{}, ErrInvalidOwnerLineage
	}
	if c.UpdatedAt.IsZero() {
		c.UpdatedAt = now.UTC()
	} else {
		c.UpdatedAt = c.UpdatedAt.UTC()
	}
	return c, nil
}

// ClaimOwnerLineage claims or idempotently refreshes the single canonical owner slot for claim.AccountSub.
// A competing second LineageID or MeshID for the same AccountSub fails closed with ErrSplitBrainOwnerLineage.
func (g *OwnerLineageGuard) ClaimOwnerLineage(claim CanonicalOwnerLineage) (CanonicalOwnerLineage, error) {
	next, err := normalizeOwnerLineage(claim, g.nowFn())
	if err != nil {
		return CanonicalOwnerLineage{}, err
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	if cur, ok := g.slots[next.AccountSub]; ok {
		if cur.LineageID != next.LineageID {
			return cur, ErrSplitBrainOwnerLineage
		}
		if cur.MeshID != "" && next.MeshID != "" && cur.MeshID != next.MeshID {
			return cur, ErrSplitBrainOwnerLineage
		}
		if next.Generation < cur.Generation {
			return cur, ErrStaleOwnerLineageGeneration
		}
		if next.Generation == cur.Generation && next.Lamport < cur.Lamport {
			return cur, ErrStaleOwnerLineageGeneration
		}
		if next.MeshID == "" {
			next.MeshID = cur.MeshID
		}
		if next.OwnerNodeID == "" {
			next.OwnerNodeID = cur.OwnerNodeID
		}
		if next.Lamport < cur.Lamport {
			next.Lamport = cur.Lamport
		}
		g.slots[next.AccountSub] = next
		return next, nil
	}
	if tomb, ok := g.tombstones[next.AccountSub]; ok && next.Generation <= tomb.maxGen {
		return CanonicalOwnerLineage{AccountSub: next.AccountSub, Generation: tomb.maxGen}, ErrStaleOwnerLineageGeneration
	}
	g.slots[next.AccountSub] = next
	g.deleteTombstoneLocked(next.AccountSub)
	return next, nil
}

// VerifyOwnerLineage asserts that (accountSub, lineageID) matches the canonical 1-slot owner lineage.
func (g *OwnerLineageGuard) VerifyOwnerLineage(accountSub, lineageID string) error {
	accountSub = strings.TrimSpace(accountSub)
	lineageID = strings.TrimSpace(lineageID)
	if accountSub == "" || lineageID == "" {
		return ErrInvalidOwnerLineage
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	cur, ok := g.slots[accountSub]
	if !ok {
		return ErrOwnerLineageNotFound
	}
	if cur.LineageID != lineageID {
		return ErrSplitBrainOwnerLineage
	}
	return nil
}

// verifyIfPresent checks lineageID against accountSub's slot only when a slot has been claimed.
func (g *OwnerLineageGuard) verifyIfPresent(accountSub, lineageID string) error {
	g.mu.Lock()
	defer g.mu.Unlock()
	cur, ok := g.slots[accountSub]
	if !ok {
		return nil
	}
	if cur.LineageID != lineageID {
		return ErrSplitBrainOwnerLineage
	}
	return nil
}

// TransferOwnerLineage atomically swaps accountSub's single canonical owner slot from prevLineageID
// to next, requiring current.LineageID == prevLineageID and next.Generation > current.Generation.
func (g *OwnerLineageGuard) TransferOwnerLineage(accountSub, prevLineageID string, next CanonicalOwnerLineage) (CanonicalOwnerLineage, error) {
	accountSub = strings.TrimSpace(accountSub)
	prevLineageID = strings.TrimSpace(prevLineageID)
	if accountSub == "" || prevLineageID == "" {
		return CanonicalOwnerLineage{}, ErrInvalidOwnerLineage
	}
	if strings.TrimSpace(next.AccountSub) == "" {
		next.AccountSub = accountSub
	} else if strings.TrimSpace(next.AccountSub) != accountSub {
		return CanonicalOwnerLineage{}, ErrInvalidOwnerLineage
	}
	norm, err := normalizeOwnerLineage(next, g.nowFn())
	if err != nil {
		return CanonicalOwnerLineage{}, err
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	cur, ok := g.slots[accountSub]
	if !ok {
		return CanonicalOwnerLineage{}, ErrOwnerLineageNotFound
	}
	if cur.LineageID != prevLineageID {
		return cur, ErrSplitBrainOwnerLineage
	}
	if norm.Generation <= cur.Generation {
		return cur, ErrStaleOwnerLineageGeneration
	}
	g.slots[accountSub] = norm
	g.deleteTombstoneLocked(accountSub)
	return norm, nil
}

// ReleaseOwnerLineage removes accountSub's slot only if lineageID matches the canonical slot,
// recording its generation tombstone so stale generations cannot reclaim the slot.
func (g *OwnerLineageGuard) ReleaseOwnerLineage(accountSub, lineageID string) error {
	accountSub = strings.TrimSpace(accountSub)
	lineageID = strings.TrimSpace(lineageID)
	if accountSub == "" || lineageID == "" {
		return ErrInvalidOwnerLineage
	}
	now := g.nowFn().UTC()
	g.mu.Lock()
	defer g.mu.Unlock()
	cur, ok := g.slots[accountSub]
	if !ok {
		return ErrOwnerLineageNotFound
	}
	if cur.LineageID != lineageID {
		return ErrSplitBrainOwnerLineage
	}
	g.recordTombstoneLocked(accountSub, cur.Generation, now)
	delete(g.slots, accountSub)
	return nil
}

// ForceReleaseOwnerLineage removes any owner slot for accountSub while preserving its generation
// high-water tombstone so stale generations cannot reclaim the slot.
func (g *OwnerLineageGuard) ForceReleaseOwnerLineage(accountSub string) bool {
	accountSub = strings.TrimSpace(accountSub)
	if accountSub == "" {
		return false
	}
	now := g.nowFn().UTC()
	g.mu.Lock()
	defer g.mu.Unlock()
	cur, ok := g.slots[accountSub]
	if ok {
		g.recordTombstoneLocked(accountSub, cur.Generation, now)
		delete(g.slots, accountSub)
	}
	return ok
}

// Current returns the canonical owner lineage for accountSub, if claimed.
func (g *OwnerLineageGuard) Current(accountSub string) (CanonicalOwnerLineage, bool) {
	accountSub = strings.TrimSpace(accountSub)
	if accountSub == "" {
		return CanonicalOwnerLineage{}, false
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	cur, ok := g.slots[accountSub]
	return cur, ok
}

// TombstoneMaxGen returns the high-water generation recorded when accountSub was released,
// allowing a fresh verified identity-provider re-enrollment to claim maxGen + 1 without
// weakening ReconcileView's fail-closed rejection of generation 1.
func (g *OwnerLineageGuard) TombstoneMaxGen(accountSub string) (uint64, bool) {
	accountSub = strings.TrimSpace(accountSub)
	if accountSub == "" {
		return 0, false
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	tomb, ok := g.tombstones[accountSub]
	if !ok {
		return 0, false
	}
	return tomb.maxGen, true
}

// ReconcileView reconciles a resolved mesh.View (Account.Sub + MeshID + Owner) with the 1-slot
// canonical owner lineage guard. If the mesh is not bound to an account, it returns (zero, false, nil).
// If another MeshID is already canonical for v.Account.Sub, it fails closed with ErrSplitBrainOwnerLineage.
func (g *OwnerLineageGuard) ReconcileView(v *mesh.View) (CanonicalOwnerLineage, bool, error) {
	if v == nil || v.Account == nil || strings.TrimSpace(v.Account.Sub) == "" || strings.TrimSpace(v.MeshID) == "" {
		return CanonicalOwnerLineage{}, false, nil
	}
	sub := strings.TrimSpace(v.Account.Sub)
	meshID := strings.TrimSpace(v.MeshID)
	var ownerNodeID string
	var lamport uint64
	if v.Owner != nil {
		ownerNodeID = strings.TrimSpace(v.Owner.SignerNodeID)
		lamport = v.Owner.Lamport
	}
	now := g.nowFn().UTC()

	g.mu.Lock()
	defer g.mu.Unlock()
	if cur, ok := g.slots[sub]; ok {
		if cur.LineageID != meshID || (cur.MeshID != "" && cur.MeshID != meshID) {
			return cur, true, ErrSplitBrainOwnerLineage
		}
		if ownerNodeID != "" {
			cur.OwnerNodeID = ownerNodeID
		}
		if cur.MeshID == "" {
			cur.MeshID = meshID
		}
		if lamport > cur.Lamport {
			cur.Lamport = lamport
		}
		cur.UpdatedAt = now
		g.slots[sub] = cur
		return cur, true, nil
	}
	const initialGen uint64 = 1
	if tomb, ok := g.tombstones[sub]; ok && initialGen <= tomb.maxGen {
		return CanonicalOwnerLineage{AccountSub: sub, Generation: tomb.maxGen}, true, ErrStaleOwnerLineageGeneration
	}
	slot := CanonicalOwnerLineage{
		AccountSub:  sub,
		LineageID:   meshID,
		MeshID:      meshID,
		OwnerNodeID: ownerNodeID,
		Generation:  initialGen,
		Lamport:     lamport,
		UpdatedAt:   now,
	}
	g.slots[sub] = slot
	delete(g.tombstones, sub)
	return slot, true, nil
}

// OwnerLineageGuard returns the daemon's 1-slot owner lineage guard.
func (d *Daemon) OwnerLineageGuard() *OwnerLineageGuard { return d.ownerGuard }

// ClaimOwnerLineage claims or refreshes the daemon's canonical 1-slot owner lineage for an account
// and kicks any stray tracked sessions bound to a non-canonical lineage for that account.
func (d *Daemon) ClaimOwnerLineage(claim CanonicalOwnerLineage) (CanonicalOwnerLineage, error) {
	st, err := d.ownerGuard.ClaimOwnerLineage(claim)
	if err != nil {
		return st, err
	}
	d.kickTokenSessionsByLineage(st.AccountSub, func(lin string) bool {
		return lin != "" && lin != st.LineageID
	}, "owner-lineage-conflict")
	return st, nil
}

// VerifyOwnerLineage asserts that (accountSub, lineageID) matches the daemon's canonical 1-slot owner lineage.
func (d *Daemon) VerifyOwnerLineage(accountSub, lineageID string) error {
	return d.ownerGuard.VerifyOwnerLineage(accountSub, lineageID)
}

// TransferOwnerLineage atomically transfers accountSub's single canonical owner slot from prevLineageID
// to next and immediately kicks/closes all active daemon token sessions bound to the superseded lineage.
func (d *Daemon) TransferOwnerLineage(accountSub, prevLineageID string, next CanonicalOwnerLineage) (CanonicalOwnerLineage, int, error) {
	st, err := d.ownerGuard.TransferOwnerLineage(accountSub, prevLineageID, next)
	if err != nil {
		return st, 0, err
	}
	kicked := d.kickTokenSessionsByLineage(st.AccountSub, func(lin string) bool {
		return lin != "" && lin != st.LineageID
	}, "owner-lineage-superseded")
	return st, kicked, nil
}

// ReconcileOwnerLineage reconciles v against the daemon's 1-slot owner lineage guard.
func (d *Daemon) ReconcileOwnerLineage(v *mesh.View) (CanonicalOwnerLineage, bool, error) {
	return d.ownerGuard.ReconcileView(v)
}

func (d *Daemon) kickTokenSessionsByLineage(accountSub string, matchLineage func(string) bool, reason string) int {
	var doomed []TokenSession
	d.tokenMu.Lock()
	for id, sess := range d.tokenSessions {
		acct := sess.AccountID
		if acct == "" {
			acct = sess.Subject
		}
		if acct == accountSub && matchLineage(sess.OwnerLineageID) {
			doomed = append(doomed, sess)
			delete(d.tokenSessions, id)
		}
	}
	d.tokenMu.Unlock()

	for _, sess := range doomed {
		if sess.Close != nil {
			sess.Close(wire.CodeReplaced, reason)
		}
	}
	return len(doomed)
}
