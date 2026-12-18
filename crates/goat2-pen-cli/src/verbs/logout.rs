//! `logout`: forget this node at the login service and drop the local login state, the daemon's account and entitlement
//! included; the node stays in its mesh (goat2-pen leave leaves it).
//!
//! With no daemon answering, the sign-out is left as `signout.pending` for the next daemon to honour, asked once more and
//! awaited up to 2 s, as Go. A Go daemon is refused by the implementation check before it gets `account.logout`
//! (exit 1; login.json stays, so the logout can run again).
//!
//! Owner: lane P2-G (account). Ports: `pen/internal/cli/login.go:546-627` (`RunLogout`, `signOutDaemon`, `signOutAnswer`).

use std::io::{self, Write};
use std::time::{Duration, Instant, SystemTime};

use goat2_pen_node::account::client::{Client, Ctx};
use goat2_pen_node::account::{request_sign_out, sign_out_pending};
use goat2_pen_store::Home;
use serde_json::json;

use super::Invocation;
use super::common::{Flags, open_state, sanitize as safe};
use super::login::{LOGIN_FILE, OP_TIMEOUT};
use super::revoke::{CallError, call};

/// `signOutAnswer`: how long logout waits for a daemon its calls did not reach to take the request.
pub(super) const SIGN_OUT_ANSWER: Duration = Duration::from_secs(2);
/// The bound of the login service's `Forget`.
const FORGET_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    if Flags::new("logout").parse(inv.args).is_err() {
        return 2;
    }
    let (mut out, mut err) = (io::stdout(), io::stderr());
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => {
            let _ = writeln!(err, "pen: {e}");
            return 1;
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = writeln!(err, "pen: {e}");
            return 1;
        }
    };
    rt.block_on(run_with(&home, SIGN_OUT_ANSWER, &mut out, &mut err))
}

/// The saved login (Go's `loginState`): url, email and mesh.
struct Saved {
    login_url: String,
    email: String,
    mesh_id: String,
}

/// `st.ReadJSON(loginFile, &ls)`: none when the file does not exist.
fn read_login(home: &Home) -> Result<Option<Saved>, String> {
    let Some(b) = home.read_bytes(LOGIN_FILE).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let v: serde_json::Value =
        serde_json::from_slice(&b).map_err(|e| format!("state: {LOGIN_FILE}: {e}"))?;
    let field = |k: &str| -> Result<String, String> {
        match v.get(k) {
            None | Some(serde_json::Value::Null) => Ok(String::new()),
            Some(serde_json::Value::String(s)) => Ok(s.clone()),
            Some(_) => Err(format!(
                "state: {LOGIN_FILE}: json: cannot unmarshal into Go struct field loginState.{k} of type string"
            )),
        }
    };
    if !v.is_object() && !v.is_null() {
        return Err(format!(
            "state: {LOGIN_FILE}: json: cannot unmarshal into Go value of type cli.loginState"
        ));
    }
    let _ = field("sub")?;
    Ok(Some(Saved {
        login_url: field("loginUrl")?,
        email: field("email")?,
        mesh_id: field("meshId")?,
    }))
}

/// `RunLogout` after the flags parsed, `answer` being `signOutAnswer`: the exit code.
pub(super) async fn run_with(
    home: &Home,
    answer: Duration,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let fail = |err: &mut dyn Write, e: &dyn std::fmt::Display| {
        let _ = writeln!(err, "pen: {e}");
        1
    };
    let saved = match read_login(home) {
        Ok(s) => s,
        Err(e) => return fail(err, &e),
    };
    if let Some(ls) = &saved {
        let id = match home.load_identity() {
            Ok(Some(id)) => id,
            // Go's os.ErrNotExist
            Ok(None) => return fail(err, &"file does not exist"),
            Err(e) => return fail(err, &e),
        };
        let ctx = Ctx::background().with_timeout(FORGET_TIMEOUT);
        if let Err(e) = Client::new(&ls.login_url)
            .forget(&ctx, &id, &id.node_id(), SystemTime::now())
            .await
        {
            return fail(
                err,
                &format!("the login service did not forget this node: {e}"),
            );
        }
    }
    // Before login.json goes, so a logout the daemon refused can be run again.
    let (had_account, pending) = match sign_out_daemon(home, answer).await {
        Ok(x) => x,
        Err(e) => return fail(err, &format!("the daemon did not sign out: {e}")),
    };
    if let Some(ls) = &saved {
        if let Err(e) = home.remove(LOGIN_FILE) {
            return fail(err, &e);
        }
        let _ = writeln!(
            out,
            "signed out of {}; this node stays in mesh {} (goat2-pen leave leaves it)",
            safe(&ls.email),
            ls.mesh_id
        );
    } else if had_account {
        let _ = writeln!(
            out,
            "signed out on this machine; this node stays in its mesh (goat2-pen leave leaves it)"
        );
    } else if !pending {
        let _ = writeln!(out, "not signed in");
    }
    if pending {
        let _ = writeln!(
            out,
            "no pen daemon answered; it signs out as soon as one runs"
        );
    }
    0
}

/// `signOutDaemon`: ends the daemon's own sign-in; with no daemon reached, leaves a request, asks once more and waits
/// up to `answer` for a daemon to take it. `(hadAccount, pending)`.
async fn sign_out_daemon(home: &Home, answer: Duration) -> Result<(bool, bool), String> {
    let call_logout = || match call(home, &json!({"op": "account.logout"}), Some(OP_TIMEOUT)) {
        Ok(r) => Ok(r["hadAccount"].as_bool().unwrap_or(false)),
        Err(e) => Err(e),
    };
    match call_logout() {
        Err(CallError::NotRunning) => {}
        Ok(had) => return Ok((had, false)),
        Err(e) => return Err(e.text()),
    }
    request_sign_out(home)?;
    match call_logout() {
        Err(CallError::NotRunning) => {}
        // that daemon answered; its sign-out removed the request (a failed one keeps it)
        Ok(had) => return Ok((had, false)),
        Err(e) => return Err(e.text()),
    }
    let deadline = Instant::now() + answer;
    while sign_out_pending(home) {
        if Instant::now() >= deadline {
            return Ok((false, true));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // a daemon the socket did not reach signed out through the request
    Ok((false, false))
}

#[cfg(all(test, unix))]
#[path = "logout_tests.rs"]
mod tests;
