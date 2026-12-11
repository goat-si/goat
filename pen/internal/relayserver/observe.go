package relayserver

import (
	"encoding/json"
	"net/http"
	"sync/atomic"
)

// reasonEntitlementRequired is the refusal a token-less socket gets under RequireEntitlement; the observe counters
// count refusals by it.
const reasonEntitlementRequired = "relay entitlement required"

// EntitlementObserveSnapshot contains only cumulative anonymous socket counts.
type EntitlementObserveSnapshot struct {
	AdmittedUplinks uint64 `json:"admittedUplinks"`
	AdmittedClients uint64 `json:"admittedClients"`
	AdmittedTunnels uint64 `json:"admittedTunnels"`
	RefusedUplinks  uint64 `json:"refusedUplinks"`
	RefusedClients  uint64 `json:"refusedClients"`
	RefusedTunnels  uint64 `json:"refusedTunnels"`
}
type entitlementCounters struct {
	admittedUplinks, admittedClients, admittedTunnels atomic.Uint64
	refusedUplinks, refusedClients, refusedTunnels    atomic.Uint64
}

// EntitlementObserve returns a concurrency-safe snapshot of anonymous socket counts.
func (s *Server) EntitlementObserve() EntitlementObserveSnapshot {
	c := &s.entitlementObserve
	return EntitlementObserveSnapshot{c.admittedUplinks.Load(), c.admittedClients.Load(), c.admittedTunnels.Load(), c.refusedUplinks.Load(), c.refusedClients.Load(), c.refusedTunnels.Load()}
}

func (s *Server) countEntitlement(role string, admitted bool) {
	c := &s.entitlementObserve
	switch role {
	case "node":
		if admitted {
			c.admittedUplinks.Add(1)
		} else {
			c.refusedUplinks.Add(1)
		}
	case "client":
		if admitted {
			c.admittedClients.Add(1)
		} else {
			c.refusedClients.Add(1)
		}
	case "tunnel":
		if admitted {
			c.admittedTunnels.Add(1)
		} else {
			c.refusedTunnels.Add(1)
		}
	}
	s.trafficStart()
}

func (s *Server) handleEntitlementObserve(w http.ResponseWriter, r *http.Request) {
	if !s.authorizeAdmin(w, r) {
		return
	}
	if r.Method != http.MethodGet {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(s.EntitlementObserve())
}
