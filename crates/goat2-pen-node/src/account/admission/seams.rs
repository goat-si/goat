//! Every call this part makes into another part of the account lane, one function each, named after the Go function
//! it stands for. Parts built in parallel are not on this part's base: a seam whose behaviour lives there returns
//! [`not_connected`] until the lead connects it after the merge (the integrator hand-off in the P2-G devlog lists each
//! with its target). A seam whose Go body is pure and needs nothing from another part carries that body.
//!
//! Owner: lane P2-G (account), part `admission`.

use goat2_pen_proto::control::Request;
use goat2_pen_proto::mesh::record::Account as MeshAccount;

use super::forgets::ForgetError;
use crate::account::Account;

/// The error of a seam whose part is not connected yet.
pub(crate) fn not_connected(part: &str) -> String {
    format!("account part {part} is not connected yet")
}

/// `func (d *Daemon) syncLocalAccountFromBinding(acct *mesh.Account)` (`pen/internal/daemon/account.go:832-890`, part
/// `local`): this node's local account state follows a binding it signed or merged. Go returns nothing; the caller
/// logs this seam's error.
pub(crate) fn sync_local_account_from_binding(
    _acct: &Account,
    _binding: &MeshAccount,
) -> Result<(), String> {
    Err(not_connected("local"))
}

/// `func (d *Daemon) AccountLogoutContext(ctx context.Context) (AccountLogoutResult, error)`
/// (`pen/internal/daemon/account.go:1798-1807`, part `local`): the sign-out `account-unbind` ends with; only its error
/// is used.
pub(crate) async fn account_logout_context(_acct: &Account) -> Result<(), String> {
    Err(not_connected("local"))
}

/// `func rejectRemoteSelfLockout(req Request) error` (`pen/internal/daemon/lockout.go:5-13`, part `local`): a remote
/// caller may not sign this node out, unbind it or switch its account. Go's body is pure, so it is carried here.
pub(crate) fn reject_remote_self_lockout(req: &Request) -> Result<(), String> {
    if req.caller == "remote" {
        return Err("remote_self_lockout_blocked".into());
    }
    Ok(())
}

/// `func (c *Client) Forget(ctx context.Context, id *ident.Identity, nodeID string, now time.Time) error` on
/// `login.New(loginURL)` (`pen/internal/login/client.go:699-711`, part `local`'s `account::client::LoginClient`): a
/// non-200 answer is [`ForgetError::Http`] with its status and body.
pub(crate) async fn login_forget(
    _acct: &Account,
    _login_url: &str,
    _node_id: &str,
    _now_ms: i64,
) -> Result<(), ForgetError> {
    Err(ForgetError::Other(not_connected("local")))
}
