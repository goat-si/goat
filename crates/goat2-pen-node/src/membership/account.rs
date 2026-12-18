//! What the account lane does inside membership operations (Go runs these steps in the daemon's own `replaceMesh`,
//! `leave` and `revoke`): one port, set once with [`super::Membership::set_account_hooks`]. Every method does nothing
//! by default, which is Go's answer on a node with no account state; without the account lane nothing is called.
//!
//! The account lane implements it (`Account::membership_hooks`, `account/membership_hooks.rs`), holding the account
//! weakly so the membership lane never keeps it alive.
//!
//! Owner: lane P2-B (membership). Ports the account steps of `pen/internal/daemon/ops.go` (`revoke` at `:60-63`,
//! `leave` at `:118-137`, `replaceMesh` at `:313-332`).

use futures_util::future::BoxFuture;

/// The account steps of membership operations (see the module docs).
pub trait AccountHooks: Send + Sync {
    /// `replaceMesh`'s account fence (`ops.go:300-332`) around `commit`, the replacement's commit of the new mesh
    /// (which saves and publishes it): Go publishes the new store under `acctSave` and, in the same hold, bumps
    /// `acctGen`, clears the phone account admissions, clears the account room key and revokes every temporary web
    /// session, so no room key commit or phone admission sees the new mesh with the old mesh's room key or generation.
    /// The implementation takes `acctSave`, runs `commit`, and only when it succeeded runs those steps before it lets
    /// go; then it closes the temporary web clients and clears the pending book. Failures of the steps are logged,
    /// never returned (the mesh is already replaced); `commit`'s error is returned as it is. Called with no
    /// membership lock held except the admission lock the replacement runs under. The default runs `commit` alone.
    fn replace_mesh<'a>(
        &'a self,
        commit: Box<dyn FnOnce() -> Result<(), String> + 'a>,
    ) -> Result<(), String> {
        commit()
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
