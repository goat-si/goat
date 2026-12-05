package mesh

import (
	"bytes"
	"errors"
	"math"
	"net/url"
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

// MaxOwnerAccountIDLen is the maximum length of an optional mesh owner account identifier in bytes.
const MaxOwnerAccountIDLen = 255

// MaxOwnerAvatarLen is the maximum length of an optional mesh owner avatar value in bytes.
const MaxOwnerAvatarLen = 512

// MaxOwnerAvatarTokenRunes is the maximum length in runes of a non-URL owner avatar token or emoji.
const MaxOwnerAvatarTokenRunes = 64

// ErrOwnerRequiresV2 is returned when an owner record is signed, verified, or appended on a non-EpochShared mesh.
var ErrOwnerRequiresV2 = errors.New("mesh: owner record requires protocol version 2")

// OwnerProfile holds the mutable metadata carried by a signed TypeOwner record.
type OwnerProfile struct {
	OwnerName string
	AccountID string
	Avatar    string
}

// Owner is the mesh's resolved owner metadata from the winning signed owner record.
type Owner struct {
	OwnerName    string `json:"ownerName"`
	AccountID    string `json:"accountId,omitempty"`
	Avatar       string `json:"avatar,omitempty"`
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

// ValidOwnerAccountID reports whether s is a valid optional owner account identifier: valid UTF-8,
// 1 to MaxOwnerAccountIDLen bytes, with no whitespace, control, format (Cf), line-separator (Zl),
// or paragraph-separator (Zp) characters.
func ValidOwnerAccountID(s string) bool {
	if !utf8.ValidString(s) || len(s) < 1 || len(s) > MaxOwnerAccountIDLen {
		return false
	}
	for _, r := range s {
		if unicode.IsSpace(r) || unicode.IsControl(r) || unicode.Is(unicode.Cf, r) || unicode.Is(unicode.Zl, r) || unicode.Is(unicode.Zp, r) {
			return false
		}
	}
	return true
}

// ValidOwnerAvatar reports whether s is a valid optional owner avatar value: valid UTF-8, 1 to
// MaxOwnerAvatarLen bytes, and either:
//  1. A safe https:// URL (parsed via net/url, scheme strictly "https", non-empty hostname, no
//     userinfo, and free of whitespace, control, Cf, Zl, and Zp characters), or
//  2. A short non-URI token or emoji sequence (1 to MaxOwnerAvatarTokenRunes runes, no ':', '/',
//     '\\', whitespace, control, Zl, or Zp characters, no Cf characters except ZWJ U+200D, and at
//     least one visible rune other than ZWJ U+200D or variation selector U+FE0F).
//
// Dangerous URI schemes (javascript:, data:, http:, file:, vbscript:, etc.) are rejected.
func ValidOwnerAvatar(s string) bool {
	if !utf8.ValidString(s) || len(s) < 1 || len(s) > MaxOwnerAvatarLen {
		return false
	}
	if strings.HasPrefix(s, "https://") {
		for _, r := range s {
			if unicode.IsSpace(r) || unicode.IsControl(r) || unicode.Is(unicode.Cf, r) || unicode.Is(unicode.Zl, r) || unicode.Is(unicode.Zp, r) {
				return false
			}
		}
		u, err := url.Parse(s)
		if err != nil || u.Scheme != "https" || u.Opaque != "" || u.User != nil || u.Host == "" || u.Hostname() == "" {
			return false
		}
		return true
	}
	if utf8.RuneCountInString(s) > MaxOwnerAvatarTokenRunes {
		return false
	}
	visible := false
	for _, r := range s {
		if r == ':' || r == '/' || r == '\\' || unicode.IsSpace(r) || unicode.IsControl(r) || unicode.Is(unicode.Zl, r) || unicode.Is(unicode.Zp, r) {
			return false
		}
		if unicode.Is(unicode.Cf, r) && r != '\u200d' {
			return false
		}
		if r != '\u200d' && r != '\ufe0f' {
			visible = true
		}
	}
	return visible
}

func validateOwnerProfile(p OwnerProfile) error {
	if !ValidOwnerName(p.OwnerName) {
		return errors.New("mesh: invalid owner name")
	}
	if p.AccountID != "" && !ValidOwnerAccountID(p.AccountID) {
		return errors.New("mesh: invalid owner accountId")
	}
	if p.Avatar != "" && !ValidOwnerAvatar(p.Avatar) {
		return errors.New("mesh: invalid owner avatar")
	}
	return nil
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
	o := &Owner{
		OwnerName:    *r.B.OwnerName,
		Lamport:      *r.B.Lamport,
		UpdatedAt:    *r.B.UpdatedAt,
		SignerNodeID: signerNodeID(r),
		SignPub:      r.B.By,
		RecordHash:   r.Hash,
	}
	if r.B.AccountID != nil {
		o.AccountID = *r.B.AccountID
	}
	if r.B.Avatar != nil {
		o.Avatar = *r.B.Avatar
	}
	return o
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

// FoundWithOwner creates a new EpochShared mesh with id as its founder and an initial signed
// owner record (lamport 1), and persists both atomically when st is set.
func FoundWithOwner(st *state.Store, id *ident.Identity, name, ownerName string, at int64) (*Store, error) {
	return FoundWithOwnerProfile(st, id, name, OwnerProfile{OwnerName: ownerName}, at)
}

// FoundWithOwnerProfile creates a new EpochShared mesh with id as its founder and an initial
// signed owner record carrying optional accountId and avatar metadata (lamport 1), and persists
// both atomically when st is set.
func FoundWithOwnerProfile(st *state.Store, id *ident.Identity, name string, owner OwnerProfile, at int64) (*Store, error) {
	if err := validateOwnerProfile(owner); err != nil {
		return nil, err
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
		OwnerName: owner.OwnerName,
		AccountID: owner.AccountID,
		Avatar:    owner.Avatar,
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

// SetOwner signs and stores a new owner record for an EpochShared mesh with the next Lamport counter.
func (s *Store) SetOwner(id *ident.Identity, ownerName string, at int64) (*Record, error) {
	return s.SetOwnerProfile(id, OwnerProfile{OwnerName: ownerName}, at)
}

// RenameOwner signs an owner record with ownerName that keeps the current record's accountId and avatar. The current
// record is read and the new one appended in one store-locked step, so a concurrent sync or rename can never have
// older account or avatar fields re-signed with a newer Lamport counter. The same name again signs nothing (nil, nil).
func (s *Store) RenameOwner(id *ident.Identity, ownerName string, at int64) (*Record, error) {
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
	profile := OwnerProfile{OwnerName: ownerName}
	lamport := uint64(1)
	if o := s.view.Owner; o != nil {
		if o.OwnerName == ownerName {
			s.mu.Unlock()
			return nil, nil
		}
		if o.Lamport == math.MaxUint64 {
			s.mu.Unlock()
			return nil, errors.New("mesh: owner lamport overflow")
		}
		profile.AccountID, profile.Avatar = o.AccountID, o.Avatar
		lamport = o.Lamport + 1
	}
	if err := validateOwnerProfile(profile); err != nil {
		s.mu.Unlock()
		return nil, err
	}
	return s.appendLocked(id, TypeOwner, at, Fields{
		OwnerName: profile.OwnerName,
		AccountID: profile.AccountID,
		Avatar:    profile.Avatar,
		Lamport:   lamport,
		UpdatedAt: at,
	})
}

// SetOwnerProfile signs and stores a new owner record carrying optional accountId and avatar
// metadata for an EpochShared mesh with the next Lamport counter.
func (s *Store) SetOwnerProfile(id *ident.Identity, owner OwnerProfile, at int64) (*Record, error) {
	if err := validateOwnerProfile(owner); err != nil {
		return nil, err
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
	return s.appendLocked(id, TypeOwner, at, Fields{
		OwnerName: owner.OwnerName,
		AccountID: owner.AccountID,
		Avatar:    owner.Avatar,
		Lamport:   lamport,
		UpdatedAt: at,
	})
}
