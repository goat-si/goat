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

// CrashPushService stands for the process that runs p dying: the operating system closes its open files, and nothing
// is flushed, compacted or saved. Windows only lets another service replace those files once they are closed, as they
// are after a real crash; elsewhere closing them changes nothing on disk.
func CrashPushService(p *PushService) { p.closeFiles() }
