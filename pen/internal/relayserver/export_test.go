package relayserver

// OwnerLineageSocks reports how many live sockets accountID holds under lineageID. Test-only: a kick sends the close
// frame before the socket's handler releases it, so tests wait on this before dialing a lineage the kick made room for.
func (s *Server) OwnerLineageSocks(accountID, lineageID string) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	n := 0
	for k := range s.ownerAccountSocks[accountID] {
		if k.ownerLineageID == lineageID {
			n++
		}
	}
	return n
}
