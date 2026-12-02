package relayserver

import (
	"container/list"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"
	"sync"
	"time"
)

// Owner slot bounds.
const (
	DefaultMaxOwnerSlots  = 65536
	MaxOwnerSlotTTL       = 30 * 24 * time.Hour
	MaxOwnerSlotBodyBytes = 8 << 10
)

var (
	// ErrInvalidOwnerClaim is returned when an owner lineage claim omits required fields or has generation 0.
	ErrInvalidOwnerClaim = errors.New("relayserver: invalid owner lineage claim")
	// ErrOwnerSlotConflict is returned when a competing lineage attempts to occupy an already-claimed account owner slot.
	ErrOwnerSlotConflict = errors.New("relayserver: owner lineage slot conflict")
	// ErrStaleOwnerGeneration is returned when a claim or transfer specifies a non-advancing generation.
	ErrStaleOwnerGeneration = errors.New("relayserver: stale owner lineage generation")
	// ErrOwnerSlotNotFound is returned when transferring or releasing an account with no active owner slot.
	ErrOwnerSlotNotFound = errors.New("relayserver: owner lineage slot not found")
	// ErrOwnerSlotsFull is returned when the bounded owner slot registry is at capacity with live slots.
	ErrOwnerSlotsFull = errors.New("relayserver: owner slot registry at capacity")
)

// OwnerLineageClaim requests claiming, refreshing, or transferring the single canonical owner lineage slot for an account.
type OwnerLineageClaim struct {
	AccountID   string    `json:"accountId"`
	LineageID   string    `json:"lineageId"`
	OwnerNodeID string    `json:"ownerNodeId,omitempty"`
	Generation  uint64    `json:"generation"`
	UpdatedAt   time.Time `json:"updatedAt,omitempty"`
	ExpiresAt   time.Time `json:"expiresAt,omitempty"`
}

// OwnerSlotState is the canonical 1-slot owner lineage currently bound to an account.
type OwnerSlotState struct {
	AccountID   string    `json:"accountId"`
	LineageID   string    `json:"lineageId"`
	OwnerNodeID string    `json:"ownerNodeId,omitempty"`
	Generation  uint64    `json:"generation"`
	UpdatedAt   time.Time `json:"updatedAt"`
	ExpiresAt   time.Time `json:"expiresAt,omitempty"`
}

func (st OwnerSlotState) expired(now time.Time) bool {
	return !st.ExpiresAt.IsZero() && !now.Before(st.ExpiresAt)
}

func normalizeOwnerClaim(c OwnerLineageClaim, now time.Time) (OwnerSlotState, error) {
	c.AccountID = strings.TrimSpace(c.AccountID)
	c.LineageID = strings.TrimSpace(c.LineageID)
	c.OwnerNodeID = strings.TrimSpace(c.OwnerNodeID)
	if c.AccountID == "" || c.LineageID == "" || c.Generation == 0 {
		return OwnerSlotState{}, ErrInvalidOwnerClaim
	}
	now = now.UTC()
	updatedAt := now
	if !c.UpdatedAt.IsZero() {
		updatedAt = c.UpdatedAt.UTC()
	}
	var expiresAt time.Time
	if !c.ExpiresAt.IsZero() {
		expiresAt = c.ExpiresAt.UTC()
		if maxExp := now.Add(MaxOwnerSlotTTL); expiresAt.After(maxExp) {
			expiresAt = maxExp
		}
		if !expiresAt.After(now) {
			return OwnerSlotState{}, ErrInvalidOwnerClaim
		}
	}
	return OwnerSlotState{
		AccountID:   c.AccountID,
		LineageID:   c.LineageID,
		OwnerNodeID: c.OwnerNodeID,
		Generation:  c.Generation,
		UpdatedAt:   updatedAt,
		ExpiresAt:   expiresAt,
	}, nil
}

type ownerTombstone struct {
	accountID string
	maxGen    uint64
	updatedAt time.Time
	orderElem *list.Element
}

// OwnerSlotRegistry enforces a strict 1-slot canonical owner lineage invariant per account
// with bounded memory, expired-lease pruning, and bounded O(1)-evicted tombstones preserving
// monotonic generation high-water marks across release and lease expiry.
type OwnerSlotRegistry struct {
	maxSlots int

	mu         sync.Mutex
	slots      map[string]OwnerSlotState
	tombstones map[string]*ownerTombstone
	tombOrder  *list.List
}

// NewOwnerSlotRegistry creates an owner slot registry bounded to maxSlots live accounts.
func NewOwnerSlotRegistry(maxSlots int) *OwnerSlotRegistry {
	if maxSlots <= 0 {
		maxSlots = DefaultMaxOwnerSlots
	}
	return &OwnerSlotRegistry{
		maxSlots:   maxSlots,
		slots:      make(map[string]OwnerSlotState),
		tombstones: make(map[string]*ownerTombstone),
		tombOrder:  list.New(),
	}
}

func (r *OwnerSlotRegistry) deleteTombstoneLocked(accountID string) {
	if cur, ok := r.tombstones[accountID]; ok {
		if cur.orderElem != nil {
			r.tombOrder.Remove(cur.orderElem)
			cur.orderElem = nil
		}
		delete(r.tombstones, accountID)
	}
}

func (r *OwnerSlotRegistry) recordTombstoneLocked(accountID string, gen uint64, now time.Time) {
	if accountID == "" || gen == 0 {
		return
	}
	if cur, ok := r.tombstones[accountID]; ok {
		if gen > cur.maxGen {
			cur.maxGen = gen
		}
		cur.updatedAt = now
		if cur.orderElem != nil {
			r.tombOrder.MoveToBack(cur.orderElem)
		}
		return
	}
	for len(r.tombstones) >= r.maxSlots {
		front := r.tombOrder.Front()
		if front == nil {
			break
		}
		oldest := front.Value.(*ownerTombstone)
		r.tombOrder.Remove(front)
		oldest.orderElem = nil
		delete(r.tombstones, oldest.accountID)
	}
	t := &ownerTombstone{
		accountID: accountID,
		maxGen:    gen,
		updatedAt: now,
	}
	t.orderElem = r.tombOrder.PushBack(t)
	r.tombstones[accountID] = t
}

func (r *OwnerSlotRegistry) pruneLocked(now time.Time) int {
	pruned := 0
	for acct, st := range r.slots {
		if st.expired(now) {
			r.recordTombstoneLocked(acct, st.Generation, now)
			delete(r.slots, acct)
			pruned++
		}
	}
	return pruned
}

// Prune removes expired owner slot leases as of now.
func (r *OwnerSlotRegistry) Prune(now time.Time) int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.pruneLocked(now.UTC())
}

// Len returns the number of entries currently in the registry.
func (r *OwnerSlotRegistry) Len() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return len(r.slots)
}

// Get returns the active canonical owner slot for accountID, if any.
func (r *OwnerSlotRegistry) Get(accountID string, now time.Time) (OwnerSlotState, bool) {
	accountID = strings.TrimSpace(accountID)
	if accountID == "" {
		return OwnerSlotState{}, false
	}
	now = now.UTC()
	r.mu.Lock()
	defer r.mu.Unlock()
	st, ok := r.slots[accountID]
	if !ok {
		return OwnerSlotState{}, false
	}
	if st.expired(now) {
		r.recordTombstoneLocked(accountID, st.Generation, now)
		delete(r.slots, accountID)
		return OwnerSlotState{}, false
	}
	return st, true
}

// Claim binds accountID to claim.LineageID if empty/expired, refreshes it idempotently if
// same lineage with Generation >= current.Generation, and fails closed with ErrOwnerSlotConflict
// on any competing lineage or ErrStaleOwnerGeneration on regression (including across tombstones).
func (r *OwnerSlotRegistry) Claim(claim OwnerLineageClaim, now time.Time) (OwnerSlotState, error) {
	now = now.UTC()
	next, err := normalizeOwnerClaim(claim, now)
	if err != nil {
		return OwnerSlotState{}, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if cur, ok := r.slots[next.AccountID]; ok {
		if cur.expired(now) {
			r.recordTombstoneLocked(next.AccountID, cur.Generation, now)
			delete(r.slots, next.AccountID)
		} else {
			if cur.LineageID != next.LineageID {
				return cur, ErrOwnerSlotConflict
			}
			if next.Generation < cur.Generation {
				return cur, ErrStaleOwnerGeneration
			}
			if next.OwnerNodeID == "" {
				next.OwnerNodeID = cur.OwnerNodeID
			}
			r.slots[next.AccountID] = next
			return next, nil
		}
	}
	if tomb, ok := r.tombstones[next.AccountID]; ok && next.Generation <= tomb.maxGen {
		return OwnerSlotState{AccountID: next.AccountID, Generation: tomb.maxGen}, ErrStaleOwnerGeneration
	}
	if len(r.slots) >= r.maxSlots {
		r.pruneLocked(now)
		if len(r.slots) >= r.maxSlots {
			return OwnerSlotState{}, ErrOwnerSlotsFull
		}
	}
	r.slots[next.AccountID] = next
	r.deleteTombstoneLocked(next.AccountID)
	return next, nil
}

// Transfer atomically hands off the canonical 1-slot owner lineage from fromLineageID to next,
// requiring current.LineageID == fromLineageID and next.Generation > current.Generation.
func (r *OwnerSlotRegistry) Transfer(accountID, fromLineageID string, next OwnerLineageClaim, now time.Time) (OwnerSlotState, error) {
	accountID = strings.TrimSpace(accountID)
	fromLineageID = strings.TrimSpace(fromLineageID)
	if accountID == "" || fromLineageID == "" {
		return OwnerSlotState{}, ErrInvalidOwnerClaim
	}
	if strings.TrimSpace(next.AccountID) == "" {
		next.AccountID = accountID
	} else if strings.TrimSpace(next.AccountID) != accountID {
		return OwnerSlotState{}, ErrInvalidOwnerClaim
	}
	now = now.UTC()
	norm, err := normalizeOwnerClaim(next, now)
	if err != nil {
		return OwnerSlotState{}, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	cur, ok := r.slots[accountID]
	if !ok {
		return OwnerSlotState{}, ErrOwnerSlotNotFound
	}
	if cur.expired(now) {
		r.recordTombstoneLocked(accountID, cur.Generation, now)
		delete(r.slots, accountID)
		return OwnerSlotState{}, ErrOwnerSlotNotFound
	}
	if cur.LineageID != fromLineageID {
		return cur, ErrOwnerSlotConflict
	}
	if norm.Generation <= cur.Generation {
		return cur, ErrStaleOwnerGeneration
	}
	r.slots[accountID] = norm
	r.deleteTombstoneLocked(accountID)
	return norm, nil
}

// Release releases accountID's owner slot only if the caller matches the canonical lineageID.
func (r *OwnerSlotRegistry) Release(accountID, lineageID string, now time.Time) error {
	accountID = strings.TrimSpace(accountID)
	lineageID = strings.TrimSpace(lineageID)
	if accountID == "" || lineageID == "" {
		return ErrInvalidOwnerClaim
	}
	now = now.UTC()
	r.mu.Lock()
	defer r.mu.Unlock()
	cur, ok := r.slots[accountID]
	if !ok {
		return ErrOwnerSlotNotFound
	}
	if cur.expired(now) {
		r.recordTombstoneLocked(accountID, cur.Generation, now)
		delete(r.slots, accountID)
		return ErrOwnerSlotNotFound
	}
	if cur.LineageID != lineageID {
		return ErrOwnerSlotConflict
	}
	r.recordTombstoneLocked(accountID, cur.Generation, now)
	delete(r.slots, accountID)
	return nil
}

// ForceRelease removes any owner slot for accountID (admin revocation path) while recording
// its generation tombstone so stale generations cannot reclaim the slot.
func (r *OwnerSlotRegistry) ForceRelease(accountID string) bool {
	return r.forceReleaseAt(accountID, time.Now().UTC())
}

func (r *OwnerSlotRegistry) forceReleaseAt(accountID string, now time.Time) bool {
	accountID = strings.TrimSpace(accountID)
	if accountID == "" {
		return false
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	cur, ok := r.slots[accountID]
	if ok {
		r.recordTombstoneLocked(accountID, cur.Generation, now.UTC())
		delete(r.slots, accountID)
	}
	return ok
}

// VerifyConnection checks whether (accountID, lineageID) is permitted under the canonical 1-slot invariant.
// If accountID has a live canonical slot and lineageID differs, it returns ErrOwnerSlotConflict.
func (r *OwnerSlotRegistry) VerifyConnection(accountID, lineageID string, now time.Time) error {
	accountID = strings.TrimSpace(accountID)
	lineageID = strings.TrimSpace(lineageID)
	if accountID == "" || lineageID == "" {
		return nil
	}
	now = now.UTC()
	r.mu.Lock()
	defer r.mu.Unlock()
	cur, ok := r.slots[accountID]
	if !ok {
		return nil
	}
	if cur.expired(now) {
		r.recordTombstoneLocked(accountID, cur.Generation, now)
		delete(r.slots, accountID)
		return nil
	}
	if cur.LineageID != lineageID {
		return ErrOwnerSlotConflict
	}
	return nil
}

func (s *Server) initOwnerSlots() {
	s.ownerOnce.Do(func() {
		s.ownerSlots = NewOwnerSlotRegistry(s.MaxOwnerSlots)
	})
}

// OwnerSlots returns the server's 1-slot owner lineage registry.
func (s *Server) OwnerSlots() *OwnerSlotRegistry {
	s.initOwnerSlots()
	return s.ownerSlots
}

// OwnerSlot returns the active canonical owner lineage slot for accountID, if any.
func (s *Server) OwnerSlot(accountID string) (OwnerSlotState, bool) {
	s.initOwnerSlots()
	return s.ownerSlots.Get(accountID, s.clockNow())
}

// ClaimOwnerSlot enforces the 1-slot canonical owner lineage invariant on the relay and kicks
// any stray active sockets bound to a competing lineage for the same account.
func (s *Server) ClaimOwnerSlot(claim OwnerLineageClaim) (OwnerSlotState, error) {
	s.initOwnerSlots()
	state, err := s.ownerSlots.Claim(claim, s.clockNow())
	if err != nil {
		return state, err
	}
	s.kickSockets(CodeOwnerConflict, func(k *sock) bool {
		return k.ownerAccountID == state.AccountID && k.ownerLineageID != "" && k.ownerLineageID != state.LineageID
	})
	return state, nil
}

// TransferOwnerSlot atomically transfers accountID's canonical owner slot from fromLineageID to next
// and immediately kicks every active relay socket bound to the superseded (accountID, fromLineageID).
func (s *Server) TransferOwnerSlot(accountID, fromLineageID string, next OwnerLineageClaim) (OwnerSlotState, int, error) {
	s.initOwnerSlots()
	state, err := s.ownerSlots.Transfer(accountID, fromLineageID, next, s.clockNow())
	if err != nil {
		return state, 0, err
	}
	acct := state.AccountID
	kicked := s.kickSockets(CodeOwnerConflict, func(k *sock) bool {
		return k.ownerAccountID == acct && k.ownerLineageID != "" && k.ownerLineageID != state.LineageID
	})
	return state, kicked, nil
}

// ReleaseOwnerSlot releases accountID's owner slot if lineageID matches the canonical slot.
func (s *Server) ReleaseOwnerSlot(accountID, lineageID string) error {
	s.initOwnerSlots()
	return s.ownerSlots.Release(accountID, lineageID, s.clockNow())
}

// ForceReleaseOwnerSlot forcefully clears accountID's owner slot and kicks sockets bound to it.
func (s *Server) ForceReleaseOwnerSlot(accountID string) int {
	s.initOwnerSlots()
	accountID = strings.TrimSpace(accountID)
	s.ownerSlots.forceReleaseAt(accountID, s.clockNow())
	if accountID == "" {
		return 0
	}
	return s.kickSockets(CodeOwnerConflict, func(k *sock) bool {
		return k.ownerAccountID == accountID && k.ownerLineageID != ""
	})
}

// hasCompetingOwnerSockLocked reports whether any active socket for accountID holds a different owner lineage.
// Caller must hold s.mu.
func (s *Server) hasCompetingOwnerSockLocked(accountID, lineageID string) bool {
	if accountID == "" || lineageID == "" {
		return false
	}
	for existing := range s.ownerAccountSocks[accountID] {
		if existing.ownerLineageID != "" && existing.ownerLineageID != lineageID {
			return true
		}
	}
	return false
}

func (s *Server) verifyOwnerLineageHandshake(accountID, lineageID string) error {
	if accountID == "" || lineageID == "" {
		return nil
	}
	s.initOwnerSlots()
	if err := s.ownerSlots.VerifyConnection(accountID, lineageID, s.clockNow()); err != nil {
		return err
	}
	s.mu.Lock()
	conflict := s.hasCompetingOwnerSockLocked(accountID, lineageID)
	s.mu.Unlock()
	if conflict {
		return ErrOwnerSlotConflict
	}
	return nil
}

func (s *Server) handleOwnerSlotClaim(w http.ResponseWriter, r *http.Request) {
	if !s.authorizeAdmin(w, r) {
		return
	}
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	body, err := io.ReadAll(io.LimitReader(r.Body, MaxOwnerSlotBodyBytes+1))
	if err != nil {
		http.Error(w, "bad request", http.StatusBadRequest)
		return
	}
	if len(body) > MaxOwnerSlotBodyBytes {
		http.Error(w, "request entity too large", http.StatusRequestEntityTooLarge)
		return
	}
	var claim OwnerLineageClaim
	if err := json.Unmarshal(body, &claim); err != nil {
		http.Error(w, "invalid json", http.StatusBadRequest)
		return
	}
	state, err := s.ClaimOwnerSlot(claim)
	if err != nil {
		writeOwnerSlotError(w, err, state)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "slot": state})
}

type ownerSlotTransferReq struct {
	AccountID     string            `json:"accountId"`
	FromLineageID string            `json:"fromLineageId"`
	Next          OwnerLineageClaim `json:"next"`
}

func (s *Server) handleOwnerSlotTransfer(w http.ResponseWriter, r *http.Request) {
	if !s.authorizeAdmin(w, r) {
		return
	}
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	body, err := io.ReadAll(io.LimitReader(r.Body, MaxOwnerSlotBodyBytes+1))
	if err != nil {
		http.Error(w, "bad request", http.StatusBadRequest)
		return
	}
	if len(body) > MaxOwnerSlotBodyBytes {
		http.Error(w, "request entity too large", http.StatusRequestEntityTooLarge)
		return
	}
	var req ownerSlotTransferReq
	if err := json.Unmarshal(body, &req); err != nil {
		http.Error(w, "invalid json", http.StatusBadRequest)
		return
	}
	state, kicked, err := s.TransferOwnerSlot(req.AccountID, req.FromLineageID, req.Next)
	if err != nil {
		writeOwnerSlotError(w, err, state)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "slot": state, "kicked": kicked})
}

func (s *Server) handleOwnerSlotGet(w http.ResponseWriter, r *http.Request) {
	if !s.authorizeAdmin(w, r) {
		return
	}
	if r.Method != http.MethodGet {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	accountID := strings.TrimSpace(r.URL.Query().Get("accountId"))
	if accountID == "" {
		http.Error(w, "missing accountId", http.StatusBadRequest)
		return
	}
	state, ok := s.OwnerSlot(accountID)
	if !ok {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(map[string]any{"ok": true, "slot": state})
}

func writeOwnerSlotError(w http.ResponseWriter, err error, current OwnerSlotState) {
	status := http.StatusBadRequest
	switch {
	case errors.Is(err, ErrOwnerSlotConflict), errors.Is(err, ErrStaleOwnerGeneration):
		status = http.StatusConflict
	case errors.Is(err, ErrOwnerSlotNotFound):
		status = http.StatusNotFound
	case errors.Is(err, ErrOwnerSlotsFull):
		status = http.StatusTooManyRequests
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	resp := map[string]any{"ok": false, "error": err.Error()}
	if current.AccountID != "" {
		resp["current"] = current
	}
	_ = json.NewEncoder(w).Encode(resp)
}
