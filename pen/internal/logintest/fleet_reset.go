package logintest

import (
	"crypto/ed25519"
	"net/http"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
)

// FleetResets counts the fleet resets the service acted on.
func (s *Server) FleetResets() int64 { return s.fleetResets.Load() }

// Displace takes nodeID off its account as a fleet reset on machine actor would.
func (s *Server) Displace(accountID, nodeID, actor string, at time.Time) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if e := s.registry[accountID]; e != nil {
		delete(e.nodes, nodeID)
	}
	s.displaced[nodeID] = login.DisplacedError{DisplacedAtMs: at.UnixMilli(), ActorNodeName: actor}
}

func (s *Server) fleetReset(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		Assertion     *login.Assertion `json:"assertion"`
		OldMeshID     string           `json:"oldMeshId"`
		NewMeshID     string           `json:"newMeshId"`
		Name          string           `json:"name"`
		TS            uint64           `json:"ts"`
		Proof         string           `json:"proof"`
		ConfirmPhrase string           `json:"confirmPhrase"`
		RecoveryCode  string           `json:"recoveryCode,omitempty"`
	}
	if !s.FleetReset || !decode(r, &in) || in.Assertion == nil || in.NewMeshID == "" || in.ConfirmPhrase != login.FleetResetConfirmPhrase {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	if in.OldMeshID == in.NewMeshID {
		reply(w, http.StatusBadRequest, map[string]string{"error": "same_mesh"})
		return
	}
	a, now := in.Assertion, s.now()
	sign, err1 := ident.DecodeKey(a.A.SignPub)
	proof, err2 := ident.B64.DecodeString(in.Proof)
	skew := now.Sub(time.UnixMilli(int64(in.TS)))
	if err1 != nil || err2 != nil || a.Verify(s.Key()) != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow ||
		!ed25519.Verify(sign, login.FleetResetMessage(a.Body, a.A.AccountID, in.OldMeshID, in.NewMeshID, in.TS), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_proof"})
		return
	}
	if s.OnFleetReset != nil {
		s.OnFleetReset()
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	refuse := func(code int, reason string) { reply(w, code, map[string]string{"error": reason}) }
	old := s.registry[a.A.AccountID]
	oldMesh := ""
	if old != nil {
		oldMesh = old.meshID
	}
	switch {
	case !s.resetFor[a.Hash()]:
		refuse(http.StatusForbidden, login.FleetResetIntentRequired)
		return
	case s.RecoveryCode != "" && in.RecoveryCode == "":
		refuse(http.StatusForbidden, login.FleetResetRecoveryCodeRequired)
		return
	case s.RecoveryCode != in.RecoveryCode:
		refuse(http.StatusForbidden, login.FleetResetInvalidRecoveryCode)
		return
	case oldMesh != in.OldMeshID:
		refuse(http.StatusConflict, login.FleetResetMeshMismatch)
		return
	case s.used[a.Hash()]:
		refuse(http.StatusConflict, "assertion_used")
		return
	}
	s.used[a.Hash()] = true
	s.resetAt[a.A.AccountID] = now
	s.fleetResets.Add(1)
	node := ident.NodeID(sign)
	count := 0
	if old != nil {
		for id := range old.nodes {
			if id != node {
				count++
				s.displaced[id] = login.DisplacedError{DisplacedAtMs: now.UnixMilli(), ActorNodeName: in.Name}
			}
		}
	}
	delete(s.displaced, node)
	s.registry[a.A.AccountID] = &entry{meshID: in.NewMeshID, nodes: map[string]login.OfferedMember{
		node: {NodeID: node, SignPub: a.A.SignPub, NoisePub: a.A.NoisePub, Name: in.Name}}}
	if s.FleetResetUnregistered.Load() {
		delete(s.registry[a.A.AccountID].nodes, node)
		reply(w, http.StatusConflict, map[string]any{"error": login.FleetResetApplied, "meshId": in.NewMeshID, "relayPushResults": []any{}})
		return
	}
	if s.LoseFleetResetAnswer.Load() {
		refuse(http.StatusBadGateway, "upstream")
		return
	}
	reply(w, http.StatusOK, map[string]any{"ok": true, "meshId": in.NewMeshID, "nodeId": node, "displacedCount": count,
		"entitlement": s.registerEntitlement, "relayPushResults": []any{map[string]any{"ok": true}}})
}
