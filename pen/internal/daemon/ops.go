package daemon

import (
	"context"
	"errors"
	"fmt"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"os"
	"slices"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

func (d *Daemon) selfKey() string { return ident.B64.EncodeToString(d.id.SignPub) }

// setOwner signs a new owner record with name (Pen 2 meshes only) and pushes it. The current record's account
// binding and avatar are kept, read under the same store lock as the append (mesh.RenameOwner); the same name again
// signs nothing.
func (d *Daemon) setOwner(name string) error {
	if !mesh.ValidOwnerName(name) {
		return errors.New("invalid owner name: 1 to 64 characters, not blank, no control characters")
	}
	rec, err := d.mesh().RenameOwner(d.id, name, d.now().UnixMilli())
	if err != nil {
		if errors.Is(err, mesh.ErrOwnerRequiresV2) {
			return errors.New("this mesh has no owner name: it was made by an older Pen")
		}
		return err
	}
	if rec == nil {
		return nil
	}
	d.viewChanged()
	d.spawn(func() { d.pushAll(d.runCtx) })
	return nil
}

// revoke signs a revoke of subject (a member's signPub) and pushes it. A key already revoked can
// still be revoked as compromised: a machine found stolen after it left must lose the keys it
// admitted and the records it signed.
func (d *Daemon) revoke(ctx context.Context, subject string, compromised bool) ([]PushResult, error) {
	v := d.view()
	var targetNodeID string
	if m, ok := v.Members[subject]; ok {
		targetNodeID = m.NodeID
	} else if m, was := v.Revoked[subject]; !was || !compromised {
		return nil, errors.New("not a current member (a revoked one can only be revoked again with --compromised)")
	} else {
		targetNodeID = m.NodeID
	}
	if subject == d.selfKey() {
		return nil, errors.New("to remove this node, use goat2-pen leave")
	}
	if _, err := d.mesh().Append(d.id, mesh.TypeRevoke, d.now().UnixMilli(), mesh.Fields{Subjects: []string{subject}, Compromised: compromised}); err != nil {
		return nil, err
	}
	d.viewChanged()
	if targetNodeID != "" {
		d.notifyPushRevokeForDevices(ctx, []string{targetNodeID})
	}
	return d.pushAll(ctx), nil
}

// leave revokes this node's own key, pushes the revoke to the members it had, and deletes its keys.
// The caller stops the daemon after replying.
func (d *Daemon) leave(ctx context.Context) ([]PushResult, error) {
	// A leave that wrote the left marker but could not delete every file only deletes what is left.
	if _, err := os.Stat(d.st.Path(LeftMarker)); err == nil {
		return nil, FinishLeave(d.st)
	}
	v := d.view()
	before := v.SortedMembers()
	// A retried leave finds its own revoke already signed and only pushes it again.
	if _, revoked := v.Revoked[d.selfKey()]; !revoked {
		if _, err := d.mesh().Append(d.id, mesh.TypeRevoke, d.now().UnixMilli(), mesh.Fields{Subjects: []string{d.selfKey()}}); err != nil {
			return nil, err
		}
		d.viewChanged()
	}
	res := d.pushTo(ctx, before)
	taken := 0
	for i := range res {
		// A member that refuses this key already holds a revoke of it (another push carried it).
		if res[i].Result == "refused" {
			res[i].Result = "taken"
		}
		if res[i].Result == "taken" {
			taken++
		}
	}
	if len(res) > 0 && taken == 0 {
		// Deleting the keys now would leave the mesh counting this node as a member for good.
		return res, errors.New("no member took the leave; this node keeps running and pushes it when an uplink returns, or run goat2-pen leave again")
	}
	d.stopUplinks("left")
	d.stopMDNS()
	// The registry stops offering this node; the daemon stops right after, so this runs in line.
	if b, ok := binding(d.view()); ok {
		fctx, cancel := context.WithTimeout(ctx, 10*time.Second)
		if err := login.New(b.LoginURL).Forget(fctx, d.id, d.nodeID, d.now()); err != nil {
			d.opt.Logf("login forget on leave: %v", err)
		}
		cancel()
	}
	if d.opt.OnPushRevoke != nil {
		devs := []string{d.nodeID}
		d.mu.Lock()
		if d.localAcct != nil {
			for _, id := range d.localAcct.PushDeviceIDs {
				if !slices.Contains(devs, id) {
					devs = append(devs, id)
				}
			}
		}
		d.mu.Unlock()
		pctx, pcancel := context.WithTimeout(ctx, 10*time.Second)
		d.notifyPushRevokeForDevices(pctx, devs)
		pcancel()
	}
	unlock, err := d.st.Lock()
	if err != nil {
		return res, err
	}
	defer unlock()
	// Written before the keys go, so a service manager restarting goat2-pen up --foreground finds it.
	if err := d.st.WriteAtomic(LeftMarker, nil, 0o600); err != nil {
		return res, err
	}
	return res, removeNodeFiles(d.st)
}

// FinishLeave deletes, under the state lock, what a leave that wrote the left marker could not: the
// node's keys, its mesh and its invites. goat2-pen leave runs it when it finds the marker and no daemon. It
// looks at the marker again under the lock and deletes nothing without it (ErrNotLeaving): goat2-pen up,
// goat2-pen join and goat2-pen login clear the marker and make a new identity in one hold of the same lock.
func FinishLeave(st *state.Store) error {
	unlock, err := st.Lock()
	if err != nil {
		return err
	}
	defer unlock()
	if _, err := os.Stat(st.Path(LeftMarker)); errors.Is(err, os.ErrNotExist) {
		return ErrNotLeaving
	} else if err != nil {
		return err
	}
	return removeNodeFiles(st)
}

// ErrNotLeaving means the left marker is gone: a node was started again here, and nothing is deleted.
var ErrNotLeaving = errors.New("this node is not leaving its mesh")

// FinishLeaveOrEmpty decides a resumed goat2-pen leave in one hold of the state lock: with the left marker it
// finishes the deletion (left is true); with no marker and no identity nothing of a node is here; with an
// identity and no marker a node was started here meanwhile (ErrNotLeaving).
func FinishLeaveOrEmpty(st *state.Store) (left bool, err error) {
	unlock, err := st.Lock()
	if err != nil {
		return false, err
	}
	defer unlock()
	if _, err := os.Stat(st.Path(LeftMarker)); err == nil {
		return true, removeNodeFiles(st)
	} else if !errors.Is(err, os.ErrNotExist) {
		return false, err
	}
	if _, err := st.LoadIdentity(); errors.Is(err, os.ErrNotExist) {
		return false, nil
	} else if err != nil {
		return false, err
	}
	return false, ErrNotLeaving
}

// removeNodeFiles deletes the node's files; the caller holds the state lock. An error names the file:
// the leave is done in the mesh, but this machine still holds it.
func removeNodeFiles(st *state.Store) error {
	for _, f := range []string{"identity.json", "mesh.json", "offers.json", addrsFile} {
		if err := os.Remove(st.Path(f)); err != nil && !errors.Is(err, os.ErrNotExist) {
			return fmt.Errorf("this node left its mesh, but %s could not be deleted (%v); run goat2-pen leave again", st.Path(f), err)
		}
	}
	return nil
}

// join replaces a solo mesh with the one tok invites to. A sign-in that was still trying to join the account's mesh ends
// with it; when that sign-in is for the account of the joined mesh it is finished here, and needsSignIn is false.
func (d *Daemon) join(ctx context.Context, token, name string) (needsSignIn bool, err error) {
	gen, held, err := d.joinInvite(ctx, token, name)
	defer held.zero()
	if err != nil {
		return false, err
	}
	// The locks and the outgoing-join mark are gone here: what follows talks to the login service.
	v := d.view()
	// The account may have another fleet by now (a reset), while this mesh still carries its binding: the service would not
	// register this machine here.
	if held != nil && !held.isReset() && (held.tok.Mesh == nil || held.tok.Mesh.MeshID == v.MeshID) {
		if b, ok := binding(v); ok && held.tok.Assertion.Check(b, d.now()) == nil {
			fctx, cancel := context.WithCancel(ctx)
			defer cancel()
			if d.ownAccountJoin(gen, cancel) {
				err := d.finalizeJoinedAccount(fctx, gen, login.New(held.loginURL), held.tok, held.prov, held.loginURL, d.mesh())
				if err == nil {
					return false, nil
				}
				d.opt.Logf("invite join: the waiting sign-in could not be finished: %v", err)
			}
		}
	}
	// Signed in to the joined mesh's account already: nothing is left to do.
	st := d.AccountStatus()
	return !(st.SignedIn && v.Account != nil && st.AccountID == boundAccountIDFromView(v)), nil
}

// ownAccountJoin lets a step that goes on after takeAccountJoin be cancelled like a join worker. False when generation gen
// is over.
func (d *Daemon) ownAccountJoin(gen uint64, cancel context.CancelFunc) bool {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	if d.acctJoin.gen != gen {
		return false
	}
	d.acctJoin.cancel = cancel
	return true
}

// joinInvite is join up to the adopted mesh. It hands over the sign-in the account join held (the caller zeroes it, also on
// an error) and the join generation that ended that account join.
func (d *Daemon) joinInvite(ctx context.Context, token, name string) (gen uint64, held *heldSignIn, _ error) {
	if d.isAccountDeleting() {
		return 0, nil, errors.New("account deletion is in progress")
	}
	tok, err := mesh.ParseToken(token)
	if err != nil {
		return 0, nil, err
	}
	v := d.view()
	if len(v.Members) > 1 {
		return 0, nil, fmt.Errorf("this node is already in a mesh with %d members; goat2-pen leave first", len(v.Members))
	}
	if name == "" {
		name = v.Members[d.selfKey()].Name
	}
	if !ident.ValidName(name) {
		return 0, nil, fmt.Errorf("invalid name %q", name)
	}
	end, err := d.beginOutgoingJoin(ctx)
	if err != nil {
		return 0, nil, err
	}
	defer end()
	// After the barrier nothing commits into this mesh until end: it is still the one-member mesh checked above, or the
	// join stops here before its card goes out.
	now := d.view()
	if len(now.Members) > 1 || now.MeshID != v.MeshID {
		return 0, nil, fmt.Errorf("this node is already in a mesh with %d members; goat2-pen leave first", len(now.Members))
	}
	startMesh := now.MeshID
	store, err := Join(ctx, d.st, d.id, tok, name)
	if err != nil {
		return 0, nil, err
	}
	// The adoption is local and short, under admitMu; admitMu is never held while waiting on a peer here.
	d.admitMu.Lock()
	defer d.admitMu.Unlock()
	if now := d.view(); now.MeshID != startMesh || len(now.Members) > 1 {
		// Another join or adoption changed this node's mesh while this one ran: replacing it would orphan that one.
		return 0, nil, errors.New("this node's mesh changed while it was joining; the invite's mesh was not adopted")
	}
	// Ended in the same step that publishes the mesh: the account join's worker never sees the new one and calls it a
	// conflict, and a mesh that could not be saved leaves it running.
	err = d.replaceMeshWith(store, tok.Relays, name, func() { gen, held = d.takeAccountJoin() })
	return gen, held, err
}

// JoinedFile is where goat2-pen login leaves a mesh it joined for a running daemon to adopt.
const JoinedFile = "joined.json"

// adopt replaces a solo mesh with the set goat2-pen login joined (joined.json).
func (d *Daemon) adopt(ctx context.Context) error {
	if d.isAccountDeleting() {
		return errors.New("account deletion is in progress")
	}
	if d.joiningOut.Load() != 0 {
		return errors.New("this node is joining another mesh; adopt after that ends")
	}
	store, err := mesh.LoadFile(d.st, JoinedFile)
	if errors.Is(err, os.ErrNotExist) {
		return errors.New("no joined mesh to adopt")
	}
	if err != nil {
		return err
	}
	store.SetSelf(d.selfKey())
	self, ok := store.View().Members[d.selfKey()]
	if !ok {
		return errors.New("the joined mesh does not make this node a member")
	}
	if cur := d.view(); cur.MeshID != store.MeshID && len(cur.Members) > 1 {
		return fmt.Errorf("this node is already in a mesh with %d members; goat2-pen leave first", len(cur.Members))
	}
	if d.joiningOut.Load() != 0 {
		return errors.New("this node is joining another mesh; adopt after that ends")
	}
	d.admitMu.Lock()
	defer d.admitMu.Unlock()
	if d.joiningOut.Load() != 0 {
		return errors.New("this node is joining another mesh; adopt after that ends")
	}
	if cur := d.view(); cur.MeshID != store.MeshID && len(cur.Members) > 1 {
		return fmt.Errorf("this node is already in a mesh with %d members; goat2-pen leave first", len(cur.Members))
	}
	if err := d.replaceMesh(store, nil, self.Name); err != nil {
		return err
	}
	os.Remove(d.st.Path(JoinedFile))
	d.spawn(func() { d.pushAll(d.runCtx) })
	return nil
}

// replaceMesh makes store this node's mesh; relays (when set) replace the relay list.
func (d *Daemon) replaceMesh(store *mesh.Store, relays []string, name string) error {
	return d.replaceMeshWith(store, relays, name, nil)
}

// replaceMeshWith is replaceMesh with onSwap (when set) run under acctSave right before the saved mesh is published.
func (d *Daemon) replaceMeshWith(store *mesh.Store, relays []string, name string, onSwap func()) error {
	store.Adopt()
	if err := store.Save(); err != nil {
		return err
	}
	// mesh.json now refuses a save of the old set (another mesh), and the old set stops writing,
	// so a save of it that was already running cannot be the last write.
	if old := d.mesh(); old != nil && old != store {
		old.Retire()
	}
	// The old mesh's invites go; new ones persist in offers.json as before. The old book is retired
	// first, so a prune or invite still holding it cannot write them back.
	if old := d.inviteBook(); old != nil {
		old.Retire()
	}
	if err := os.Remove(d.st.Path("offers.json")); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	invites, err := mesh.LoadInvites(d.st)
	if err != nil {
		return err
	}
	// Atomically fence mesh store replacement with phone admissions, acctGen, temporary web sessions,
	// and the E2EE room key under acctSave BEFORE publishing the new store so a concurrent room key
	// commit (commitRoomKey) or serveAccountPhone can never observe the new mesh paired with an old
	// mesh's room key or epoch.
	// Lock order: admitMu -> acctSave -> meshMu -> mu, and acctSave -> tempWeb.mu / roomKeys.mu.
	d.acctSave.Lock()
	if onSwap != nil {
		onSwap()
		d.removeFleetResetPending() // it is about the mesh that goes
	} else {
		d.dropFleetResetForSwap()
	}
	d.meshMu.Lock()
	d.store = store
	d.invites = invites
	d.meshMu.Unlock()
	d.bumpAcctGenLocked()
	d.phoneAdmits.clearAll()
	if err := d.roomKeys.clear(); err != nil {
		d.opt.Logf("replaceMesh clear account room key: %v", err)
	}
	if d.tempWeb != nil {
		if _, err := d.tempWeb.revokeAll(d.now()); err != nil {
			d.opt.Logf("replaceMesh revoke temp web sessions: %v", err)
		}
	}
	d.acctSave.Unlock()
	d.closeTempWebClients(nil)
	if d.pending != nil {
		if _, err := d.pending.clearAll(); err != nil {
			d.opt.Logf("replaceMesh clear pending: %v", err)
		}
	}
	d.relaysMu.Lock() // orders the change with relay recovery's learners (relayrecovery.go)
	d.cfgMu.Lock()
	changed := relays != nil && !slices.Equal(d.cfg.RelayList(), relays)
	if changed {
		d.cfg.SetRelays(relays)
	}
	d.cfg.Name = name
	d.cfgMu.Unlock()
	if changed {
		d.forgetLearnedRelays()
	}
	d.relaysMu.Unlock()
	if err := d.saveConfig(); err != nil {
		return err
	}
	if changed {
		d.startUplinks()
	}
	d.viewChanged()
	d.refreshMDNS()
	// This node's addresses belong in the new mesh too: publish them now, not at the next hourly check.
	d.spawn(func() { d.checkAddrs(d.runCtx) })
	return nil
}

// rename signs a name record for this node.
func (d *Daemon) rename(ctx context.Context, name string) error {
	if !ident.ValidName(name) {
		return fmt.Errorf("invalid name %q", name)
	}
	if d.view().Members[d.selfKey()].Name == name {
		return nil
	}
	if _, err := d.mesh().Append(d.id, mesh.TypeName, d.now().UnixMilli(), mesh.Fields{Subject: d.selfKey(), Name: name}); err != nil {
		return err
	}
	d.cfgMu.Lock()
	d.cfg.Name = name
	d.cfgMu.Unlock()
	if err := d.saveConfig(); err != nil {
		return err
	}
	d.viewChanged()
	d.spawn(func() { d.pushAll(d.runCtx) })
	return nil
}

// saveConfig writes the daemon's current config, keeping the download relay goat2-pen relay download
// may have set on disk since the daemon loaded it. One save at a time runs from its snapshot to
// its write, so an older snapshot never replaces a newer one.
func (d *Daemon) saveConfig() error {
	d.cfgSave.Lock()
	defer d.cfgSave.Unlock()
	d.cfgMu.Lock()
	cfg := d.cfg
	d.cfgMu.Unlock()
	return d.st.UpdateConfig(func(disk *state.Config) {
		dl := disk.DownloadRelay
		*disk = cfg
		if dl != "" {
			disk.DownloadRelay = dl
		}
	})
}
