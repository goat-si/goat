//! `revoke <member> [--compromised]`: remove a member and push the revoke to the others. Also the helpers the
//! membership verbs share: one request to the daemon over a checked connection (`daemon.Call`), `printResults` and
//! `Resolve` (a member by name, node id or a unique node id prefix).
//!
//! Owner: lane P2-B (membership). Ports: `pen/internal/cli/revoke.go`, `resolve.go` (`Resolve`), `ls.go`
//! (`fingerprintOf`) and `pen/internal/daemon/control.go:1039-1089` (`Call`, `CallWithin`).

use std::time::Duration;

use goat2_pen_node::membership::commands::compromised_next_steps;
use goat2_pen_proto::identity::fingerprint;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::Account;
use goat2_pen_store::Home;
use serde_json::{Value, json};

use super::Invocation;
use super::common::{Dialed, Flags, answer_error, dial_checked, fail, open_state, short};
use crate::pq_flag::quote;

/// `daemon.ErrNotRunning`.
pub(super) const NOT_RUNNING: &str = "the pen daemon is not running (goat2-pen up starts it)";

/// How one request to the daemon failed.
pub(super) enum CallError {
    /// Nothing listens (`ErrNotRunning`).
    NotRunning,
    /// The request did not reach the daemon (`ErrNotSent`).
    NotSent(String),
    /// No answer within the bound.
    Timeout,
    /// An error answer, or the check refused the daemon.
    Failed(String),
}

impl CallError {
    pub(super) fn text(&self) -> String {
        match self {
            CallError::NotRunning => NOT_RUNNING.into(),
            CallError::NotSent(e) => format!("the request did not reach the daemon: {e}"),
            CallError::Timeout => "i/o timeout".into(),
            CallError::Failed(e) => e.clone(),
        }
    }
}

/// `daemon.Call` / `CallWithin`: one request on a checked connection (only a Rust daemon passes the check) and its
/// answer, an `error` answer being the error.
pub(super) fn call(home: &Home, req: &Value, within: Option<Duration>) -> Result<Value, CallError> {
    call_on(dial_checked(home), req, within)
}

/// [call] on a connection the caller opened.
pub(super) fn call_on(
    dialed: Result<Dialed, String>,
    req: &Value,
    within: Option<Duration>,
) -> Result<Value, CallError> {
    let mut c = match dialed {
        Ok(Dialed::Rust(c)) => c,
        Ok(Dialed::NotRunning) => return Err(CallError::NotRunning),
        Err(e) => return Err(CallError::Failed(e)),
    };
    c.send(req.to_string().as_bytes())
        .map_err(CallError::NotSent)?;
    let line = c.next(within).map_err(|e| {
        if e == "deadline" {
            CallError::Timeout
        } else {
            CallError::Failed(e)
        }
    })?;
    if let Some(e) = answer_error(&line) {
        return Err(CallError::Failed(e));
    }
    serde_json::from_slice(&line).map_err(|e| CallError::Failed(e.to_string()))
}

/// `printResults`.
pub(super) fn print_results(rs: &Value) {
    let rs = rs.as_array().map(Vec::as_slice).unwrap_or(&[]);
    if rs.is_empty() {
        println!("no other members to tell");
    }
    for r in rs {
        println!(
            "  {} ({}): {}",
            str_of(r, "name"),
            short(str_of(r, "nodeId")),
            str_of(r, "result")
        );
    }
}

pub(super) fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// `fingerprintOf`: "?" for a key that does not decode.
pub(super) fn fingerprint_of(noise_pub: &str) -> String {
    b64::decode_key(noise_pub).map_or_else(|| "?".into(), |k| fingerprint(&k))
}

/// A member as `ls` lists it (Go's `mesh.Member` fields the verbs read).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Mem {
    pub node_id: String,
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
}

fn mems(v: &Value) -> Vec<Mem> {
    v.as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|m| Mem {
            node_id: str_of(m, "nodeId").into(),
            sign_pub: str_of(m, "signPub").into(),
            noise_pub: str_of(m, "noisePub").into(),
            name: str_of(m, "name").into(),
        })
        .collect()
}

fn ambiguous(arg: &str, ms: &[&Mem]) -> String {
    let c: Vec<String> = ms
        .iter()
        .map(|m| format!("{} ({})", m.name, short(&m.node_id)))
        .collect();
    format!(
        "{} matches {}; use a longer nodeId",
        quote(arg),
        c.join(", ")
    )
}

/// `Resolve`: one member by name, node id or a unique node id prefix of at least 4 characters; a leading ssh alias
/// prefix (`alias`) is ignored.
pub(super) fn resolve<'a>(members: &'a [Mem], arg: &str, alias: &str) -> Result<&'a Mem, String> {
    let q = arg.strip_prefix(alias).unwrap_or(arg).to_lowercase();
    if q.is_empty() {
        return Err(format!("no node named {}", quote(arg)));
    }
    if let Some(m) = members.iter().find(|m| m.node_id == q) {
        return Ok(m);
    }
    let pick = |name: &str| -> Option<Result<&'a Mem, String>> {
        let by: Vec<&Mem> = members.iter().filter(|m| m.name == name).collect();
        match by.len() {
            0 => None,
            1 => Some(Ok(by[0])),
            _ => Some(Err(ambiguous(arg, &by))),
        }
    };
    if let Some(r) = pick(&q) {
        return r;
    }
    // a name that itself starts with the alias: the alias reading wins, the literal name comes next
    let full = arg.to_lowercase();
    if full != q
        && let Some(r) = pick(&full)
    {
        return r;
    }
    if q.chars().count() < 4 {
        return Err(format!(
            "no node named {} (a nodeId prefix needs at least 4 characters)",
            quote(arg)
        ));
    }
    let by: Vec<&Mem> = members
        .iter()
        .filter(|m| m.node_id.starts_with(&q))
        .collect();
    match by.len() {
        1 => Ok(by[0]),
        0 => Err(format!("no node named {}", quote(arg))),
        _ => Err(ambiguous(arg, &by)),
    }
}

/// The node id of the member `arg` names, among the current and the revoked ones (`ls --until-revoked`).
pub(super) fn node_id_of(home: &Home, arg: &str) -> Result<String, String> {
    let ls = call(home, &json!({"op": "ls"}), None).map_err(|e| e.text())?;
    let mut all = mems(&ls["members"]);
    all.extend(mems(&ls["revoked"]));
    resolve(&all, arg, &alias(home)).map(|m| m.node_id.clone())
}

/// `normalFingerprint`.
fn normal_fingerprint(s: &str) -> String {
    s.split_whitespace().collect::<String>().to_uppercase()
}

fn describe(m: &Mem, state: &str) -> String {
    format!(
        "{}, node id {}, fingerprint {}, {state}",
        m.name,
        m.node_id,
        fingerprint_of(&m.noise_pub)
    )
}

fn state_of(current: &[Mem], m: &Mem) -> &'static str {
    if current.iter().any(|x| x.sign_pub == m.sign_pub) {
        "current member"
    } else {
        "left or revoked"
    }
}

/// `resolveCompromised`: among current members and the machines that left or were revoked; every way `arg` can name
/// a machine counts, and more than one match is refused with the command that names each alone.
fn resolve_compromised(
    current: &[Mem],
    revoked: &[Mem],
    arg: &str,
    alias: &str,
) -> Result<Mem, String> {
    let q = arg.strip_prefix(alias).unwrap_or(arg).to_lowercase();
    let full = arg.to_lowercase();
    let fp = normal_fingerprint(arg);
    let hex_start = fp.len() >= 8 && fp.chars().all(|c| "0123456789ABCDEF".contains(c));
    let found: Vec<&Mem> = current
        .iter()
        .chain(revoked)
        .filter(|m| {
            m.name == q
                || m.name == full
                || (q.len() >= 4 && m.node_id.starts_with(&q))
                || (hex_start && normal_fingerprint(&fingerprint_of(&m.noise_pub)).starts_with(&fp))
        })
        .collect();
    match found.as_slice() {
        [one] => return Ok((*one).clone()),
        [] => {
            return Err(format!(
                "no machine is named {} or has a node id (4 characters or more) or fingerprint (8 digits or more) starting with it",
                quote(arg)
            ));
        }
        _ => {}
    }
    let mut lines: Vec<String> = found
        .iter()
        .map(|m| format!("  {}", describe(m, state_of(current, m))))
        .collect();
    lines.push("name the stolen one by its fingerprint:".into());
    for m in &found {
        lines.push(format!(
            "  goat2-pen revoke --compromised {}",
            normal_fingerprint(&fingerprint_of(&m.noise_pub))
        ));
    }
    Err(format!(
        "{} machines match {} by name, node id or fingerprint:\n{}",
        found.len(),
        quote(arg),
        lines.join("\n")
    ))
}

/// The ssh alias prefix `Resolve` ignores (`state.SSHAlias`).
pub(super) fn alias(home: &Home) -> String {
    format!("{}-pen-", goat2_pen_store::dirs::product(home.channel()))
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("revoke").bool(
        "compromised",
        false,
        "also revoke every key this member admitted",
    );
    let Ok(pos) = f.parse(inv.args) else {
        return 2;
    };
    if pos.len() != 1 {
        eprintln!("usage: goat2-pen revoke <member> [--compromised]");
        return 2;
    }
    let compromised = f.get_bool("compromised");
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let ls = match call(&home, &json!({"op": "ls"}), None) {
        Ok(v) => v,
        Err(e) => return fail(e.text()),
    };
    let (current, revoked) = (mems(&ls["members"]), mems(&ls["revoked"]));
    let alias = alias(&home);
    let m = if compromised {
        resolve_compromised(&current, &revoked, &pos[0], &alias)
    } else {
        resolve(&current, &pos[0], &alias).cloned()
    };
    let m = match m {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    if compromised {
        println!(
            "revoking as compromised: {}",
            describe(&m, state_of(&current, &m))
        );
    }
    let req = if compromised {
        json!({"op": "revoke", "subject": m.sign_pub, "compromised": true})
    } else {
        json!({"op": "revoke", "subject": m.sign_pub})
    };
    let res = match call(&home, &req, None) {
        Ok(v) => v,
        Err(e) => return fail(e.text()),
    };
    println!("revoked {} ({}); pushed to:", m.name, short(&m.node_id));
    print_results(&res["results"]);
    let acct = ls
        .get("account")
        .filter(|a| a.is_object())
        .map(|a| Account {
            login_url: str_of(a, "loginUrl").into(),
            ..Account::default()
        });
    let next = compromised_next_steps(&m.name, acct.as_ref());
    if compromised && !next.is_empty() {
        println!("{next}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(name: &str, id: &str) -> Mem {
        Mem {
            node_id: id.into(),
            name: name.into(),
            ..Mem::default()
        }
    }

    #[test]
    fn resolve_as_go_does() {
        let ms = [
            m("alpha", "abcd1234"),
            m("beta", "abce9999"),
            m("beta", "zzzz0000"),
        ];
        let a = "goat2-pen-";
        assert_eq!(resolve(&ms, "alpha", a).unwrap().node_id, "abcd1234");
        assert_eq!(
            resolve(&ms, "goat2-pen-ALPHA", a).unwrap().node_id,
            "abcd1234"
        );
        assert_eq!(resolve(&ms, "abcd", a).unwrap().name, "alpha");
        assert_eq!(
            resolve(&ms, "abc", a).unwrap_err(),
            "no node named \"abc\" (a nodeId prefix needs at least 4 characters)"
        );
        assert!(
            resolve(&ms, "beta", a)
                .unwrap_err()
                .contains("use a longer nodeId")
        );
        assert_eq!(resolve(&ms, "zzzz0000", a).unwrap().name, "beta");
        assert_eq!(resolve(&ms, "", a).unwrap_err(), "no node named \"\"");
    }
}
