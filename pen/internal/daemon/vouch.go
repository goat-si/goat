package daemon

import (
	"context"
	"errors"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

const meshVouchFileName = "vouches.json"

type meshVouchEntry struct {
	State string `json:"state"`
	At    int64  `json:"at"`
}
type meshVouchFile struct {
	AccountID string                    `json:"accountId"`
	Nodes     map[string]meshVouchEntry `json:"nodes"`
}

// MeshVouchStatus exposes only aggregate registry state, never credentials or member keys.
type MeshVouchStatus struct {
	Vouched      int `json:"vouched"`
	LimitReached int `json:"limitReached"`
	Pending      int `json:"pending"`
}

func (d *Daemon) pokeVouch() {
	select {
	case d.vouchPoke <- struct{}{}:
	default:
	}
}

// clearVouchesLocked is called under acctSave when the account is removed or changed.
func (d *Daemon) clearVouchesLocked() {
	d.vouchMu.Lock()
	defer d.vouchMu.Unlock()
	// A request already on the wire can still commit after sign-out. Retain its
	// journal entry until it can be reconciled under the same account.
	pending := meshVouchFile{AccountID: d.vouchState.AccountID, Nodes: map[string]meshVouchEntry{}}
	for id, entry := range d.vouchState.Nodes {
		if entry.State == "sending" {
			pending.Nodes[id] = entry
		}
	}
	if len(pending.Nodes) == 0 {
		pending.AccountID = ""
	}
	d.vouchState = pending
	d.vouchLoaded = true
	if err := d.st.WriteJSON(meshVouchFileName, d.vouchState, 0o600); err != nil {
		d.opt.Logf("vouches.json: %v", err)
	}
}

func (d *Daemon) meshVouchStatus(account string, v *mesh.View) *MeshVouchStatus {
	if account == "" || v == nil || v.Account == nil {
		return nil
	}
	d.mu.Lock()
	voucher := d.localAcct != nil && !d.localAcct.MeshVouched
	d.mu.Unlock()
	if !voucher {
		return nil // a vouched member never vouches (the registry refuses it), so it has nothing to report
	}
	status := &MeshVouchStatus{}
	d.vouchMu.Lock()
	defer d.vouchMu.Unlock()
	for _, m := range v.Members {
		if m.NodeID == d.nodeID {
			continue
		}
		entry := meshVouchEntry{}
		if d.vouchState.AccountID == account {
			entry = d.vouchState.Nodes[m.NodeID]
		}
		switch entry.State {
		case "vouched":
			status.Vouched++
		case "limit":
			status.LimitReached++
		default:
			status.Pending++
		}
	}
	return status
}

// reconcileVouchesLocked queues compensation before removing uncertain or committed
// registrations from the journal. The caller holds acctSave and vouchMu.
func (d *Daemon) reconcileVouchesLocked(v *mesh.View, issuer string) error {
	if v == nil {
		return nil
	}
	present := make(map[string]bool, len(v.Members))
	for _, m := range v.Members {
		present[m.NodeID] = true
	}
	var forgets []PendingForget
	for id, entry := range d.vouchState.Nodes {
		if !present[id] && (entry.State == "sending" || entry.State == "vouched") {
			forgets = append(forgets, PendingForget{NodeID: id, LoginURL: issuer})
		}
	}
	if len(forgets) > 0 {
		if err := d.forgets.add(forgets); err != nil {
			return err
		}
	}
	for id := range d.vouchState.Nodes {
		if !present[id] {
			delete(d.vouchState.Nodes, id)
		}
	}
	return d.st.WriteJSON(meshVouchFileName, d.vouchState, 0o600)
}

// meshVouchLoop serializes registry writes and bounds retries even during repeated view changes.
func (d *Daemon) meshVouchLoop(ctx context.Context) {
	timer := time.NewTimer(0)
	defer timer.Stop()
	var retryAfter time.Time
	backoff := 10 * time.Second
	var ineligibleToken string
	for {
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-timer.C:
		case <-d.vouchPoke:
		}
		changed := d.vouchViewChanged.Swap(false)
		now := d.now()
		next := 15 * time.Minute
		if now.Before(retryAfter) {
			if changed {
				d.vouchViewChanged.Store(true)
			}
			next = retryAfter.Sub(now)
		} else {
			var failed bool
			next, failed, ineligibleToken = d.vouchMembers(ctx, changed, ineligibleToken)
			if failed {
				retryAfter = now.Add(backoff)
				next = backoff
				backoff = min(backoff*2, 5*time.Minute)
			} else {
				retryAfter = time.Time{}
				backoff = 10 * time.Second
			}
		}
		if next <= 0 {
			next = time.Second
		}
		if !timer.Stop() {
			select {
			case <-timer.C:
			default:
			}
		}
		timer.Reset(next)
	}
}

func (d *Daemon) vouchMembers(ctx context.Context, changed bool, ineligible string) (time.Duration, bool, string) {
	const interval = 15 * time.Minute
	// One pass at a time, whoever calls. A concurrent pass would see this pass's in-flight member as removed,
	// queue its forget and drop its "sending" entry; that forget can reach the registry before the in-flight
	// request commits, and with the entry gone (a sign-out then also clears the journal's account) nothing
	// forgets the committed registration.
	d.vouchRun.Lock()
	defer d.vouchRun.Unlock()
	if d.isAccountDeleting() || d.deletionHolds() || d.isSignedOutMarker() {
		return interval, false, ""
	}
	v := d.view()
	if v == nil || v.Account == nil {
		return interval, false, ""
	}
	d.mu.Lock()
	var account, issuer, token string
	if d.localAcct != nil && !d.localAcct.MeshVouched {
		account, issuer, token = d.localAcct.AccountID, d.localAcct.LoginURL, string(d.localAcct.EntitlementRaw)
	}
	d.mu.Unlock()
	boundID := v.Account.AccountID
	if boundID == "" {
		boundID = v.Account.Sub
	}
	if account == "" || issuer == "" || account != boundID || issuer != v.Account.LoginURL || !entitlementAllowsRelay(token) {
		return interval, false, ""
	}
	issuer, err := validPushGatewayURL(issuer)
	if err != nil {
		return interval, false, ""
	}
	digest := tokenDigest(token)
	key := account + ":" + string(digest[:])
	d.acctSave.Lock()
	d.mu.Lock()
	current := d.localAcct != nil && d.localAcct.AccountID == account && d.localAcct.LoginURL == v.Account.LoginURL && string(d.localAcct.EntitlementRaw) == token
	d.mu.Unlock()
	if !current || d.isSignedOutMarker() || d.isAccountDeleting() {
		d.acctSave.Unlock()
		return interval, false, ""
	}
	d.vouchMu.Lock()
	if !d.vouchLoaded {
		if _, err := d.st.ReadJSON(meshVouchFileName, &d.vouchState); err != nil {
			d.vouchMu.Unlock()
			d.acctSave.Unlock()
			d.opt.Logf("vouches.json: %v", err)
			return interval, true, ""
		}
		d.vouchLoaded = true
	}
	if d.vouchState.AccountID != account {
		d.vouchState = meshVouchFile{AccountID: account, Nodes: map[string]meshVouchEntry{}}
	}
	if d.vouchState.Nodes == nil {
		d.vouchState.Nodes = map[string]meshVouchEntry{}
	}
	if err := d.reconcileVouchesLocked(d.view(), v.Account.LoginURL); err != nil {
		d.vouchMu.Unlock()
		d.acctSave.Unlock()
		d.opt.Logf("vouch reconciliation: %v", err)
		return interval, true, ""
	}
	d.vouchMu.Unlock()
	d.acctSave.Unlock()
	if ineligible == key {
		return interval, false, ineligible
	}
	next := interval
	for _, m := range v.Members {
		if m.NodeID == d.nodeID {
			continue
		}
		d.vouchMu.Lock()
		entry := d.vouchState.Nodes[m.NodeID]
		d.vouchMu.Unlock()
		var wait time.Duration
		switch entry.State {
		case "vouched":
			wait = 6 * time.Hour
		case "limit":
			wait = 10 * time.Minute
			if changed {
				wait = 0
			}
		case "forgotten":
			wait = 10 * time.Minute
		case "foreign", "refused":
			wait = 6 * time.Hour
		}
		if wait > 0 {
			remaining := time.UnixMilli(entry.At).Add(wait).Sub(d.now())
			if remaining > 0 {
				next = min(next, remaining)
				continue
			}
		}
		sign, e1 := ident.DecodeKey(m.SignPub)
		noise, e2 := ident.DecodeKey(m.NoisePub)
		if e1 != nil || e2 != nil || ident.NodeID(sign) != m.NodeID {
			d.opt.Logf("vouch: invalid member keys")
			return next, true, ""
		}
		// Persist before the request: even a lost reply may have committed remotely.
		d.acctSave.Lock()
		d.mu.Lock()
		current := d.localAcct != nil && d.localAcct.AccountID == account && d.localAcct.LoginURL == v.Account.LoginURL && string(d.localAcct.EntitlementRaw) == token
		d.mu.Unlock()
		if !current || d.isSignedOutMarker() || d.isAccountDeleting() {
			d.acctSave.Unlock()
			return next, false, ""
		}
		latest := d.view()
		if latest == nil {
			d.acctSave.Unlock()
			return next, true, ""
		}
		if _, ok := latest.MemberByNodeID(m.NodeID); !ok {
			d.acctSave.Unlock()
			continue
		}
		d.vouchMu.Lock()
		d.vouchState.Nodes[m.NodeID] = meshVouchEntry{State: "sending", At: d.now().UnixMilli()}
		err = d.st.WriteJSON(meshVouchFileName, d.vouchState, 0o600)
		d.vouchMu.Unlock()
		d.acctSave.Unlock()
		if err != nil {
			d.opt.Logf("vouches.json: %v", err)
			return next, true, ""
		}
		rctx, cancel := context.WithTimeout(ctx, 15*time.Second)
		result, attemptErr := login.New(issuer).Vouch(rctx, d.id, account, v.MeshID, sign, noise, m.Name, d.now())
		cancel()
		if attemptErr == nil && d.afterVouch != nil {
			d.afterVouch(m.NodeID)
		}
		d.acctSave.Lock()
		d.vouchMu.Lock()
		if d.vouchState.AccountID == account {
			err = d.reconcileVouchesLocked(d.view(), v.Account.LoginURL)
		}
		d.vouchMu.Unlock()
		if err != nil {
			d.acctSave.Unlock()
			d.opt.Logf("vouch reconciliation: %v", err)
			return next, true, ""
		}
		d.mu.Lock()
		current = d.localAcct != nil && d.localAcct.AccountID == account && d.localAcct.LoginURL == v.Account.LoginURL && string(d.localAcct.EntitlementRaw) == token
		d.mu.Unlock()
		if !current || d.isSignedOutMarker() || d.isAccountDeleting() {
			d.acctSave.Unlock()
			return next, false, ""
		}
		latest = d.view()
		if latest == nil {
			d.acctSave.Unlock()
			return next, true, ""
		}
		if _, ok := latest.MemberByNodeID(m.NodeID); !ok {
			d.acctSave.Unlock()
			continue
		}
		state := "vouched"
		if attemptErr != nil {
			var limit *login.DeviceLimitError
			var denial *login.VouchError
			switch {
			case errors.As(attemptErr, &limit):
				state = "limit"
			case errors.As(attemptErr, &denial) && denial.Code == "member_forgotten":
				state = "forgotten"
			case errors.As(attemptErr, &denial) && denial.Code == "voucher_not_eligible":
				d.acctSave.Unlock()
				return interval, false, key
			case errors.As(attemptErr, &denial) && denial.Code == "node_owned_by_other_account":
				state = "foreign"
			case errors.As(attemptErr, &denial) && denial.Status == 403:
				state = "refused"
			default:
				d.acctSave.Unlock()
				d.opt.Logf("vouch failed: %v", attemptErr)
				return next, true, ""
			}
		} else if result.NodeID != m.NodeID || result.MeshID != v.MeshID {
			d.acctSave.Unlock()
			d.opt.Logf("vouch: registry returned mismatched member or mesh")
			return next, true, ""
		}
		d.vouchMu.Lock()
		d.vouchState.Nodes[m.NodeID] = meshVouchEntry{State: state, At: d.now().UnixMilli()}
		err = d.st.WriteJSON(meshVouchFileName, d.vouchState, 0o600)
		d.vouchMu.Unlock()
		d.acctSave.Unlock()
		if err != nil {
			d.opt.Logf("vouches.json: %v", err)
			return next, true, ""
		}
		if state == "limit" || state == "forgotten" {
			next = min(next, 10*time.Minute)
		}
	}
	return next, false, ""
}
