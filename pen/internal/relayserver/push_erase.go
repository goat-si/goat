package relayserver

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
)

// RevocationReasonAccountDeleted is the reason goat-cloud sends when a person deletes their account. Deletion is final,
// so it also erases the account's push registrations; every other reason keeps them.
const RevocationReasonAccountDeleted = "account_deleted"

// ErrPushErase is returned when a deleted account's push registrations are gone from memory but the store's files could
// not be rewritten without them. The background sweep keeps retrying.
var ErrPushErase = errors.New("relayserver: push registrations are not erased from the store yet")

// eraseAccount permanently deletes every push registration of account, in memory and in the store's files. The caller
// has already revoked the account's entitlements; erasures then makes a register whose entitlement was checked before
// that check it again. Each registration leaves the usual replay tombstone when there is room for one.
func (p *PushService) eraseAccount(account string) error {
	p.journalMu.Lock()
	defer p.journalMu.Unlock()
	p.erasures.Add(1)

	now := p.now()
	until := now.Add(pushTombstoneTTL)
	var dels []pushJournalEntry
	p.mu.Lock()
	closed := p.closed
	for _, d := range p.byAccount[account] {
		p.dropLocked(d)
		if p.tombRoomLocked(d.key, now) {
			p.tombs[d.key] = pushTomb{lastTs: d.lastTs, until: until}
		}
		dels = append(dels, pushJournalEntry{
			Op: "del", AccountID: d.key.account, DeviceID: d.key.device, LastTsMs: d.lastTs, UntilMs: until.UnixMilli(),
		})
	}
	p.mu.Unlock()

	if p.c.StorePath == "" {
		return nil
	}
	if closed {
		return ErrPushErase
	}
	// With nothing written to the journal since the last rewrite the files hold exactly what memory did. Otherwise they may
	// hold a token of this account that memory does not: an earlier unregister, prune or failed erase, or a register that
	// was refused and could not be cut from the journal again (journalBroken).
	if len(dels) == 0 && p.journaled == 0 && !p.journalBroken && !p.eraseUnsaved.Load() {
		return nil
	}
	if len(dels) > 0 {
		// Covers a crash after the snapshot is replaced and before the journal is emptied. When it fails (it is counted)
		// only that short window stays open: the rewrite below still removes the registrations.
		_ = p.appendJournalIOLocked(dels...)
	}
	if err := p.compactStoreIOLocked(); err != nil {
		p.saveFailures.Add(1)
		p.eraseUnsaved.Store(true)
		return ErrPushErase
	}
	return nil
}

// retryErase rewrites the store's files again after an erase that could not.
func (p *PushService) retryErase() {
	if !p.eraseUnsaved.Load() {
		return
	}
	p.journalMu.Lock()
	defer p.journalMu.Unlock()
	if p.eraseUnsaved.Load() && p.compactStoreIOLocked() != nil {
		p.saveFailures.Add(1)
	}
}

// removeStaleSnapshots deletes the temporary snapshots a crash left beside the store: they hold push tokens that no
// later erase would reach.
func (p *PushService) removeStaleSnapshots() error {
	dir := filepath.Dir(p.c.StorePath)
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil // opening the store reports a directory that cannot be used
	}
	for _, e := range entries {
		if e.Type().IsRegular() && strings.HasPrefix(e.Name(), "."+filepath.Base(p.c.StorePath)+".tmp-") {
			if err := os.Remove(filepath.Join(dir, e.Name())); err != nil && !errors.Is(err, os.ErrNotExist) {
				return err
			}
		}
	}
	return nil
}
