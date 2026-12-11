package daemon

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"os"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

const (
	defaultEntitlementRefreshMinBackoff = 10 * time.Second
	defaultEntitlementRefreshMaxBackoff = 5 * time.Minute
	defaultEntitlementRefreshLead       = 5 * time.Minute
	entitlementRefreshRequestTimeout    = 15 * time.Second
)

type entitlementTiming struct {
	iatSec       int64
	expSec       int64
	relayAllowed bool
	hasRelayFlag bool
	ok           bool
}

// decodeEntitlementTiming parses non-secret timing and relayAllowed claims from the JWT payload.
// Never logs or returns raw token bytes.
func decodeEntitlementTiming(rawJWT string) entitlementTiming {
	tok := strings.TrimSpace(rawJWT)
	parts := strings.Split(tok, ".")
	if len(parts) != 3 {
		return entitlementTiming{}
	}
	payloadBytes, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil || len(payloadBytes) == 0 {
		return entitlementTiming{}
	}
	var claims struct {
		Iat          int64 `json:"iat"`
		Exp          int64 `json:"exp"`
		RelayAllowed *bool `json:"relayAllowed"`
	}
	if err := json.Unmarshal(payloadBytes, &claims); err != nil {
		return entitlementTiming{}
	}
	t := entitlementTiming{
		iatSec: claims.Iat,
		expSec: claims.Exp,
		ok:     claims.Exp > 0 || claims.RelayAllowed != nil,
	}
	if claims.RelayAllowed != nil {
		t.relayAllowed = *claims.RelayAllowed
		t.hasRelayFlag = true
	}
	return t
}

func entitlementAllowsRelay(rawJWT string) bool {
	t := decodeEntitlementTiming(rawJWT)
	return t.ok && t.hasRelayFlag && t.relayAllowed
}

// cacheEntitlementCounts only records a response for the still-current account.
func (d *Daemon) cacheEntitlementCounts(accountID string, hosts, phones *int) {
	if accountID == "" || (hosts == nil && phones == nil) {
		return
	}
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	if d.isAccountDeleting() || d.isSignedOutMarker() {
		return
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	if !d.matchesBoundOrLocalAccountLocked(accountID) {
		return
	}
	if d.countAccountID != accountID {
		d.clearEntitlementCountsLocked()
		d.countAccountID = accountID
	}
	if hosts != nil {
		n := *hosts
		d.activeHosts = &n
	}
	if phones != nil {
		n := *phones
		d.activePhones = &n
	}
}

// clearEntitlementCountsLocked forgets the cached counts and that they were asked for (mu held).
func (d *Daemon) clearEntitlementCountsLocked() {
	d.countAccountID, d.activeHosts, d.activePhones, d.countsTried = "", nil, nil, ""
}

// entitlementCountsWanted reports a signed-in account whose host and phone counts are unknown and that the refresh loop
// has not refreshed for yet: a sign-in, register or account-join answer carries no counts, and they live only in
// memory, so without one refresh Settings would not know them until the token's renewal.
func (d *Daemon) entitlementCountsWanted(accountID string) bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	return accountID != "" && d.countAccountID != accountID && d.countsTried != accountID
}

// markEntitlementCountsTried records one refresh attempt for accountID, answered or not, so a login service that
// sends no counts (or refuses) costs one call and the loop goes back to refreshing only before expiry.
func (d *Daemon) markEntitlementCountsTried(accountID string) {
	d.mu.Lock()
	d.countsTried = accountID
	d.mu.Unlock()
}

// EntitlementRefusesRelay reports an entitlement whose claims turn relaying off (relayAllowed: false, as the
// sign-in's fail-closed entitlement before registration has): a relay that checks entitlements refuses every
// socket carrying it, so a dialer sends none instead (issue #4252). A token whose claims do not say is not judged.
func EntitlementRefusesRelay(rawJWT string) bool {
	t := decodeEntitlementTiming(rawJWT)
	return t.hasRelayFlag && !t.relayAllowed
}

func (d *Daemon) pokeEntitlementRefresh() {
	d.entRefreshPokes.Add(1)
	if d.entRefreshCh == nil {
		return
	}
	select {
	case d.entRefreshCh <- struct{}{}:
	default:
	}
}

func (d *Daemon) onUplinkAuthRejected(status int) {
	if d.entAuthRejectedCh == nil {
		return
	}
	d.opt.Logf("uplink rejected with HTTP %d; scheduling entitlement refresh", status)
	select {
	case d.entAuthRejectedCh <- struct{}{}:
	default:
	}
}

func (d *Daemon) entitlementRefreshBackoffs() (time.Duration, time.Duration) {
	lo := d.opt.EntitlementRefreshMinBackoff
	if lo <= 0 {
		lo = defaultEntitlementRefreshMinBackoff
	}
	hi := d.opt.EntitlementRefreshMaxBackoff
	if hi <= 0 {
		hi = defaultEntitlementRefreshMaxBackoff
	}
	if hi < lo {
		hi = lo
	}
	return lo, hi
}

func (d *Daemon) entitlementRefreshLead() time.Duration {
	if d.opt.EntitlementRefreshLead > 0 {
		return d.opt.EntitlementRefreshLead
	}
	return defaultEntitlementRefreshLead
}

func (d *Daemon) entitlementRefreshTarget() (accountID, loginURL, currentTok string, ready bool) {
	if d.isAccountDeleting() || d.deletionHolds() || d.isSignedOutMarker() {
		return "", "", "", false
	}
	v := d.view()
	if v == nil || v.MeshID == "" {
		return "", "", "", false
	}
	st := d.AccountStatus()
	if !st.Bound && st.AccountID == "" {
		return "", "", "", false
	}
	accountID = strings.TrimSpace(st.AccountID)
	if accountID == "" {
		return "", "", "", false
	}
	loginURL = strings.TrimSpace(st.LoginURL)
	if loginURL == "" {
		loginURL = strings.TrimSpace(os.Getenv(state.Env("LOGIN")))
	}
	if loginURL == "" {
		return "", "", "", false
	}
	if validated, err := validPushGatewayURL(loginURL); err == nil {
		loginURL = validated
	} else {
		return "", "", "", false
	}
	return accountID, loginURL, d.entitlementToken(), true
}

func computeEntitlementRefreshDelay(now time.Time, tok string, defaultLead time.Duration) (delay time.Duration, needsNow bool) {
	timing := decodeEntitlementTiming(tok)
	if !timing.ok {
		return 0, true
	}
	if timing.hasRelayFlag && !timing.relayAllowed {
		return 0, true
	}
	if timing.expSec <= 0 {
		return 0, false
	}
	exp := time.Unix(timing.expSec, 0)
	lead := defaultLead
	if timing.iatSec > 0 && timing.expSec > timing.iatSec {
		ttl := time.Duration(timing.expSec-timing.iatSec) * time.Second
		if half := ttl / 3; half < lead {
			lead = half
		}
	}
	refreshAt := exp.Add(-lead)
	remaining := refreshAt.Sub(now)
	if remaining <= 0 {
		return 0, true
	}
	return remaining, false
}

func (d *Daemon) matchesBoundOrLocalAccountLocked(accountID string) bool {
	if d.localAcct != nil {
		if d.localAcct.AccountID == "" || d.localAcct.AccountID == accountID {
			return true
		}
		return false
	}
	v := d.view()
	if v == nil || v.Account == nil {
		return false
	}
	if v.Account.AccountID != "" {
		return v.Account.AccountID == accountID
	}
	return v.Account.Sub == accountID
}

// applyRefreshedEntitlement atomically installs a freshly minted entitlement token iff the daemon
// is still signed into accountID (via localAcct or mesh-bound account) and not deleting, persisting
// entitlement.token (0600) BEFORE exposing the token in memory so both daemon uplinks and CLI
// pipe/forward subprocesses see consistent state.
func (d *Daemon) applyRefreshedEntitlement(accountID, loginURL, token string) bool {
	token = strings.TrimSpace(token)
	if token == "" || d.isAccountDeleting() || d.isSignedOutMarker() {
		return false
	}
	d.acctSave.Lock()
	d.mu.Lock()
	if d.isSignedOutMarker() || !d.matchesBoundOrLocalAccountLocked(accountID) {
		d.mu.Unlock()
		d.acctSave.Unlock()
		return false
	}
	var prevTok string
	if d.localAcct != nil {
		prevTok = strings.TrimSpace(string(d.localAcct.EntitlementRaw))
	}
	d.mu.Unlock()
	if prevTok == token {
		d.acctSave.Unlock()
		return false
	}
	// Persist durably to 0600 entitlement.token BEFORE exposing the new token in memory so any
	// reader (daemon uplink, CLI pipe/forward subprocess, or AccountStatus) sees consistent state.
	if err := d.persistEntitlementToken([]byte(token)); err != nil {
		d.opt.Logf("%s: %v", entitlementTokenFile, err)
	}
	d.mu.Lock()
	if d.isSignedOutMarker() || !d.matchesBoundOrLocalAccountLocked(accountID) {
		d.mu.Unlock()
		d.acctSave.Unlock()
		return false
	}
	if d.localAcct == nil {
		d.localAcct = &LocalAccountState{
			AccountID:   accountID,
			LoginURL:    loginURL,
			MeshVouched: true,
		}
	} else if d.localAcct.AccountID == "" && d.localAcct.Provider == "" {
		d.localAcct.AccountID = accountID
		d.localAcct.LoginURL = loginURL
		d.localAcct.MeshVouched = true
	}
	zeroSecretBytes(d.localAcct.EntitlementRaw)
	d.localAcct.EntitlementRaw = []byte(token)
	snapshot := *d.localAcct
	snapshot.EntitlementRaw = nil
	d.mu.Unlock()
	if snapshot.MeshVouched {
		if err := d.persistLocalAccountState(&snapshot); err != nil {
			d.opt.Logf("%s: %v", accountStateFile, err)
		}
	}
	d.acctSave.Unlock()
	prevAllows, nextAllows := entitlementAllowsRelay(prevTok), entitlementAllowsRelay(token)
	switch {
	case prevAllows && nextAllows:
		// The routine renewal before expiry: keep every relay's uplink up and move them to the new token one relay
		// at a time, make-before-break (uplink_renew.go). Redialing them all at once took the node offline on every
		// relay at the same moment, every 25 minutes.
		d.reconcileAccountUplinks(false)
		d.renewUplinks()
	case prevAllows || nextAllows:
		// Relaying turned on or off: every uplink follows at once. Waitlist -> waitlist (false -> false) leaves them be.
		d.reconcileAccountUplinks(true)
	}
	return true
}

// entitlementRefreshLoop proactively refreshes short-lived Ed25519 relay entitlement JWTs before
// expiry (exp - 5m / 1/3 TTL) and heals pre-register (relayAllowed: false) or HTTP 401/403-rejected
// tokens using Ed25519 PoP against POST /v1/entitlement/refresh with bounded backoff.
func (d *Daemon) entitlementRefreshLoop(ctx context.Context) {
	minBackoff, maxBackoff := d.entitlementRefreshBackoffs()
	backoff := minBackoff
	var lastAttempt time.Time

	for {
		accountID, loginURL, currentTok, ready := d.entitlementRefreshTarget()
		if !ready {
			backoff = minBackoff
			select {
			case <-ctx.Done():
				return
			case <-d.entRefreshCh:
			case <-d.entAuthRejectedCh:
			}
			continue
		}

		delay, needsNow := computeEntitlementRefreshDelay(d.now(), currentTok, d.entitlementRefreshLead())
		if !needsNow && d.entitlementCountsWanted(accountID) {
			needsNow = true
		}
		if !needsNow {
			if delay <= 0 {
				// Token has no exp claim and allows relay: wait until state change or 401/403 rejection.
				select {
				case <-ctx.Done():
					return
				case <-d.entRefreshCh:
					continue
				case <-d.entAuthRejectedCh:
					// Force an immediate bounded refresh after relay 401/403.
				}
			} else {
				timer := time.NewTimer(delay)
				select {
				case <-ctx.Done():
					timer.Stop()
					return
				case <-d.entRefreshCh:
					timer.Stop()
					continue
				case <-d.entAuthRejectedCh:
					timer.Stop()
					// Fall through to bounded refresh attempt.
				case <-timer.C:
				}
			}
		}

		// Bound refresh frequency so repeated 403s or server outages never hammer auth.trygoat.ai.
		if !lastAttempt.IsZero() {
			if wait := backoff - d.now().Sub(lastAttempt); wait > 0 {
				timer := time.NewTimer(wait)
				select {
				case <-ctx.Done():
					timer.Stop()
					return
				case <-d.entRefreshCh:
					timer.Stop()
					// Account changed (e.g. fresh login): re-evaluate immediately.
					backoff = minBackoff
					lastAttempt = time.Time{}
					continue
				case <-timer.C:
				}
			}
		}

		accountID, loginURL, _, ready = d.entitlementRefreshTarget()
		if !ready {
			continue
		}
		lastAttempt = d.now()
		d.markEntitlementCountsTried(accountID)
		rctx, cancel := context.WithTimeout(ctx, entitlementRefreshRequestTimeout)
		cl := login.New(loginURL)
		res, err := cl.RefreshEntitlement(rctx, d.id, accountID, d.now())
		cancel()
		if d.opt.OnEntitlementRefresh != nil {
			d.opt.OnEntitlementRefresh(err)
		}
		if err != nil {
			d.opt.Logf("entitlement refresh failed (retry in %v): %v", backoff, err)
			backoff = min(backoff*2, maxBackoff)
			continue
		}

		if !entitlementAllowsRelay(res.Entitlement) {
			// Real waitlist / relay-disabled account: back off exponentially instead of spinning at minBackoff.
			backoff = min(backoff*2, maxBackoff)
		} else {
			backoff = minBackoff
		}
		d.cacheEntitlementCounts(accountID, res.ActiveHosts, res.ActivePhones)
		if d.applyRefreshedEntitlement(accountID, loginURL, res.Entitlement) {
			d.opt.Logf("entitlement refreshed via /v1/entitlement/refresh")
		}
		d.pokeVouch()
	}
}
