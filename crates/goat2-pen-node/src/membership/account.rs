//! What the account lane does inside membership operations (Go runs these steps in the daemon's own `replaceMesh`,
//! `leave` and `revoke`): one port, set once with [`super::Membership::set_account_hooks`]. Every method does nothing
//! by default, which is Go's answer on a node with no account state; without the account lane nothing is called.
//!
//! The account lane implements it (`Account::membership_hooks`, `account/membership_hooks.rs`), holding the account
//! weakly so the membership lane never keeps it alive.
//!
//! Owner: lane P2-B (membership). Ports the account steps of `pen/internal/daemon/ops.go` (`revoke` at `:60-63`,
//! `leave` at `:118-137`, `replaceMesh` at `:313-332`) and the deletion guards of `createInviteNotify`
//! (`control.go:733-735`), `serveJoin` (`accept.go:311-314`), `join` (`ops.go:191-193`) and `adopt`
//! (`ops.go:239-241`).

use std::any::Any;

use futures_util::future::BoxFuture;

/// What the account lane hands an invite join for its last step ([`AccountHooks::take_account_join`]).
pub type TakenJoin = Box<dyn Any + Send>;

/// The refusal of a plain invite, a join and an adopt while an account deletion runs (Go's
/// `errors.New("account deletion is in progress")`, `control.go:734`, `ops.go:192`, `ops.go:240`).
pub const ACCOUNT_DELETING: &str = "account deletion is in progress";

/// The account steps of membership operations (see the module docs).
pub trait AccountHooks: Send + Sync {
    /// `isAccountDeleting` (`account.go:100-102`): whether an account deletion runs on this node. While it does, no
    /// plain invite is made, no join is served (4401), and neither `join` nor `adopt` replaces the mesh: the
    /// deletion has cancelled the live invites and must not see the mesh change under it. The default (no account
    /// state) answers false.
    fn deleting(&self) -> bool {
        false
    }

    /// How many account deletions began on this node (the account lane's `Shared::deletions`): a mesh replacement
    /// reads it when it starts, before its deletion check, and hands it to [`AccountHooks::replace_mesh`]. The default
    /// (no account state) answers 0 and never moves.
    fn deletion_epoch(&self) -> u64 {
        0
    }

    /// `replaceMesh`'s account fence (`ops.go:300-332`) around `commit`, the replacement's commit (which retires the
    /// old invite book, removes offers.json and saves and publishes the new mesh, restoring the book when it fails):
    /// Go publishes the new store under `acctSave` and, in the same hold, bumps
    /// `acctGen`, clears the phone account admissions, clears the account room key and revokes every temporary web
    /// session, so no room key commit or phone admission sees the new mesh with the old mesh's room key or generation.
    /// The implementation takes `acctSave` and refuses with [`ACCOUNT_DELETING`], without running `commit`, while an
    /// account deletion runs or when one began since `since` (the [`AccountHooks::deletion_epoch`] the replacement
    /// read when it started): an account deletion marks itself running under `acctSave` and samples the view after
    /// that, so a replacement either committed before the deletion saw the view or changes nothing. Go's
    /// `replaceMesh` reads no deletion state (`ops.go:279-352`; its joins check only on entry, `ops.go:191`,
    /// `codejoin.go:464`). Otherwise it runs `commit`, and only when that succeeded runs those steps before it lets
    /// go, closing in the same hold every browser admitted by an account assertion under the old mesh (Go leaves those
    /// open, `ops.go:312-323`; this port closes them, 4401); then it clears the pending book. Failures of the steps are
    /// logged, never returned (the mesh is already replaced); `commit`'s error is returned as it is. Called with no
    /// membership lock held except the admission lock the replacement runs under; `commit` takes no account lock.
    /// The default runs `commit` alone.
    fn replace_mesh<'a>(
        &'a self,
        since: u64,
        commit: Box<dyn FnOnce() -> Result<(), String> + 'a>,
    ) -> Result<(), String> {
        let _ = since;
        commit()
    }

    /// Another mesh replaces this one in a way that is no invite join (`dropFleetResetForSwap`): called where
    /// [`AccountHooks::take_account_join`] is for one. The default does nothing.
    fn mesh_swapping(&self) {}

    /// Why this node may not leave its mesh now, when it may not. The default (no account state) lets it.
    fn leave_refused(&self) -> Option<String> {
        None
    }

    /// Ends the account join that waits on this node and takes its sign-in (`takeAccountJoin`): called by an invite join
    /// inside [`AccountHooks::replace_mesh`]'s fence, once the new mesh is saved and right before it is published, so the
    /// join's worker never sees the new mesh and calls it a conflict. The default (no account state) has none.
    fn take_account_join(&self) -> Option<TakenJoin> {
        None
    }

    /// The last step of an invite join, after its locks and the outgoing-join mark are gone: finishes the sign-in
    /// [`AccountHooks::take_account_join`] took when it is for the joined mesh's account. Whether the person still has
    /// to sign in on this machine. The default (no account state) answers false.
    fn finish_invite_join(&self, taken: Option<TakenJoin>) -> BoxFuture<'_, bool> {
        drop(taken);
        Box::pin(async { false })
    }

    /// `leave`'s account steps (`ops.go:118-137`), called after the uplinks stopped and before the left marker is
    /// written: the login service's `Forget` of this node when the view is bound to an account, then the push
    /// revocation of this node's devices (this node id and the account's cached push devices), each bounded by 10 s.
    /// Failures are logged; the leave goes on.
    fn leaving(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// `revoke`'s `notifyPushRevokeForDevices(ctx, []string{targetNodeID})` (`ops.go:60-63`), called after the revoke
    /// of the member whose node id is `node_id` was signed and before it is pushed.
    fn revoked<'a>(&'a self, node_id: &'a str) -> BoxFuture<'a, ()> {
        let _ = node_id;
        Box::pin(async {})
    }
}
