package mesh

import (
	"bytes"
	"errors"
	"math"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// TypeOwner is the mesh record type carrying signed mesh owner metadata (Pen 2 / EpochShared).
const TypeOwner = "owner"

// MaxOwnerNameRunes is the maximum length of a mesh owner display name in Unicode code points.
const MaxOwnerNameRunes = 64

// ErrOwnerRequiresV2 is returned when an owner record is signed, verified, or appended on a v1 mesh.
var ErrOwnerRequiresV2 = errors.New("mesh: owner record requires protocol version 2")

// Owner is the mesh's resolved owner metadata from the winning signed owner record.
type Owner struct {
	OwnerName    string `json:"ownerName"`
	Lamport      uint64 `json:"lamport"`
	UpdatedAt    int64  `json:"updatedAt"`
	SignerNodeID string `json:"signerNodeId"`
	SignPub      string `json:"signPub,omitempty"`
	RecordHash   string `json:"recordHash,omitempty"`
}

// ValidOwnerName reports whether s is a valid mesh owner display name: valid UTF-8, 1 to
// MaxOwnerNameRunes runes, not empty or whitespace-only, and free of control, format (Cf),
// line-separator (Zl), and paragraph-separator (Zp) characters.
func ValidOwnerName(s string) bool {
	if !utf8.ValidString(s) {
		return false
	}
	n := utf8.RuneCountInString(s)
	if n < 1 || n > MaxOwnerNameRunes {
		return false
	}
	if strings.TrimSpace(s) == "" {
		return false
	}
	for _, r := range s {
		if unicode.IsControl(r) || unicode.Is(unicode.Cf, r) || unicode.Is(unicode.Zl, r) || unicode.Is(unicode.Zp, r) {
			return false
		}
	}
	return true
}

func signerNodeID(r *Record) string {
	pub, err := ident.DecodeKey(r.B.By)
	if err != nil {
		return ""
	}
	return ident.NodeID(pub)
}

func ownerFromRecord(r *Record) *Owner {
	if r == nil || r.B.OwnerName == nil || r.B.Lamport == nil || r.B.UpdatedAt == nil {
		return nil
	}
	return &Owner{
		OwnerName:    *r.B.OwnerName,
		Lamport:      *r.B.Lamport,
		UpdatedAt:    *r.B.UpdatedAt,
		SignerNodeID: signerNodeID(r),
		SignPub:      r.B.By,
		RecordHash:   r.Hash,
	}
}

// ownerBetter reports whether owner record a beats owner record b under the deterministic
// (lamport, updatedAt, signerNodeId) tie-break (larger wins), with a total-order fallback on
// signer counter and raw record hash.
func ownerBetter(a, b *Record) bool {
	if *a.B.Lamport != *b.B.Lamport {
		return *a.B.Lamport > *b.B.Lamport
	}
	if *a.B.UpdatedAt != *b.B.UpdatedAt {
		return *a.B.UpdatedAt > *b.B.UpdatedAt
	}
	if na, nb := signerNodeID(a), signerNodeID(b); na != nb {
		return na > nb
	}
	if a.B.N != b.B.N {
		return a.B.N > b.B.N
	}
	return bytes.Compare(a.Sum[:], b.Sum[:]) > 0
}

// FoundWithOwner creates a new v2 (EpochShared) mesh with id as its founder and an initial signed
// owner record (lamport 1), and persists both atomically when st is set.
func FoundWithOwner(st *state.Store, id *ident.Identity, name, ownerName string, at int64) (*Store, error) {
	if !ValidOwnerName(ownerName) {
		return nil, errors.New("mesh: invalid owner name")
	}
	nonce, err := randomNonce()
	if err != nil {
		return nil, err
	}
	card, err := MakeCard(id, foundMesh, foundMesh, nonce, name)
	if err != nil {
		return nil, err
	}
	found, err := SignV(EpochShared, id, foundMesh, TypeFound, 1, nil, at, Fields{Card: card})
	if err != nil {
		return nil, err
	}
	meshID := MeshIDOf(found)
	ownerRec, err := SignV(EpochShared, id, meshID, TypeOwner, 2, []string{found.Hash}, at, Fields{
		OwnerName: ownerName,
		Lamport:   1,
		UpdatedAt: at,
	})
	if err != nil {
		return nil, err
	}
	s := NewStore(st, meshID)
	s.self = ident.B64.EncodeToString(id.SignPub)
	if _, err := s.Merge([]*Record{found, ownerRec}); err != nil {
		return nil, err
	}
	if s.Len() != 2 {
		return nil, errors.New("mesh: founding owner record was not stored")
	}
	s.selfN, s.selfLast = 2, ownerRec.Hash
	if err := s.Save(); err != nil {
		return nil, err
	}
	return s, nil
}

// SetOwner signs and stores a new owner record for a v2 (EpochShared) mesh with the next Lamport counter.
func (s *Store) SetOwner(id *ident.Identity, ownerName string, at int64) (*Record, error) {
	if !ValidOwnerName(ownerName) {
		return nil, errors.New("mesh: invalid owner name")
	}
	s.mu.Lock()
	if !s.shares || s.version < EpochShared {
		s.mu.Unlock()
		return nil, ErrOwnerRequiresV2
	}
	if !s.memberLocked(id) {
		s.mu.Unlock()
		return nil, ErrNotMember
	}
	lamport := uint64(1)
	if s.view.Owner != nil {
		if s.view.Owner.Lamport == math.MaxUint64 {
			s.mu.Unlock()
			return nil, errors.New("mesh: owner lamport overflow")
		}
		lamport = s.view.Owner.Lamport + 1
	}
	return s.appendLocked(id, TypeOwner, at, Fields{OwnerName: ownerName, Lamport: lamport, UpdatedAt: at})
}
