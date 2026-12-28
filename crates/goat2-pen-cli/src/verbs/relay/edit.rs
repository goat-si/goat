//! `relay add [--standby] <url>`, `relay rm <url>`: with no daemon, the list is edited under the state lock (an edit that changes nothing writes
//! nothing, and removing the last relay sets `relaysOff` so `up --default-relays` keeps it); with a Rust daemon the
//! new list goes to op `relays` and the running node switches to it. `--standby` records the relay's role in
//! `relay-roles.json` before that, and adding a relay without it makes the relay a primary; the node reads the roles again
//! with the list.
//!
//! Owner: lane P2-C (links). Ports `pen/internal/cli/relaycmd.go:58-157` (`runRelayEdit`).

use goat2_pen_node::links::valid_relays;
use goat2_pen_node::standby::{forget_relay_role, relay_roles, set_relay_role};
use goat2_pen_proto::relay_roles::RelayRole;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;

use super::super::common::{Dialed, answer_error, dial_checked};
use super::Io;

/// One edit of the list.
struct Change<'a> {
    url: &'a str,
    /// The role to add the relay with; none removes it.
    role: Option<RelayRole>,
}

/// The edited list and whether the relay was already there (with the same role).
fn edit(home: &Home, ch: &Change<'_>, c: &Config) -> Edited {
    let u = ch.url;
    let mut list = c.relay_list();
    if let Some(role) = ch.role {
        if list.iter().any(|x| x == u) {
            let same = relay_roles(home)?.role(u) == role;
            return Ok((list, same));
        }
        list.push(u.to_owned());
    } else {
        if !list.iter().any(|x| x == u) {
            return Err(format!("{u} is not one of this node's relays"));
        }
        list.retain(|x| x != u);
    }
    if !list.is_empty() {
        valid_relays(&list)?;
    }
    Ok((list, false))
}

type Edited = Result<(Vec<String>, bool), String>;

/// The offline edit under the state lock; the outer error is the store's, the inner one the edit's.
fn offline(home: &Home, ch: &Change<'_>) -> Result<Edited, String> {
    let _g = home.lock().map_err(|e| e.to_string())?;
    let mut c = home.load_config().map_err(|e| e.to_string())?;
    let r = edit(home, ch, &c);
    if let Ok((list, false)) = &r {
        save_role(home, ch)?;
        c.set_relays(list);
        if list.is_empty() {
            // removed on purpose: goat2-pen up --default-relays leaves it so
            c.relays_off = true;
        }
        home.save_config(&c).map_err(|e| e.to_string())?;
    }
    Ok(r)
}

/// Records what the edit makes of the relay's role; the caller holds the state lock.
fn save_role(home: &Home, ch: &Change<'_>) -> Result<(), String> {
    match ch.role {
        Some(role) => set_relay_role(home, ch.url, role).map(|_| ()),
        None => forget_relay_role(home, ch.url),
    }
}

pub(super) fn run(verb: &str, args: &[String], io: &mut Io<'_>) -> i32 {
    let add = verb == "add";
    let (args, role) = match args.split_first() {
        Some((f, rest)) if add && f == "--standby" => (rest, RelayRole::Standby),
        _ => (args, RelayRole::Primary),
    };
    if args.len() != 1 {
        let flag = if add { "[--standby] " } else { "" };
        let _ = writeln!(io.err, "usage: goat2-pen relay {verb} {flag}<url>");
        return 2;
    }
    let u = args[0].trim_end_matches('/');
    let change = Change {
        url: u,
        role: add.then_some(role),
    };
    let home = match (io.open)() {
        Ok(h) => h,
        Err(e) => return io.fail(e),
    };
    let cfg = match home.load_config() {
        Ok(c) => c,
        Err(e) => return io.fail(e),
    };
    let edited = match dial_checked(&home) {
        Ok(Dialed::NotRunning) => match offline(&home, &change) {
            Ok(r) => r,
            Err(e) => return io.fail(e),
        },
        Err(e) => return io.fail(e),
        Ok(Dialed::Rust(mut conn)) => {
            let r = edit(&home, &change, &cfg);
            // An add is sent even when nothing changes here: an earlier one may have recorded its role and not reached the
            // node, for which a list and roles it already has change nothing.
            if let Ok((list, already)) = &r {
                let saved = home
                    .lock()
                    .map_err(|e| e.to_string())
                    .and_then(|_g| save_role(&home, &change));
                if let Err(e) = saved {
                    return io.fail(e);
                }
                let req = serde_json::json!({"op": "relays", "relays": list});
                if let Err(e) = conn.send(req.to_string().as_bytes()) {
                    return io.fail(e);
                }
                match conn.next(None) {
                    Ok(line) => {
                        if let Some(e) = answer_error(&line) {
                            return io.fail(e);
                        }
                        // Go's Client.Next decodes the answer into a Status: anything else is an error
                        if let Err(e) = serde_json::from_slice::<
                            serde_json::Map<String, serde_json::Value>,
                        >(&line)
                        {
                            return io.fail(e);
                        }
                    }
                    Err(e) => return io.fail(e),
                }
                if !already {
                    let _ = writeln!(io.out, "the running node now uses:");
                }
            }
            r
        }
    };
    let (list, already) = match edited {
        Ok(x) => x,
        Err(e) => return io.fail(e),
    };
    if already {
        let _ = writeln!(io.out, "{u} is already a relay");
        return 0;
    }
    if list.is_empty() {
        let _ = writeln!(io.out, "none (direct / Tailscale mode)");
        return 0;
    }
    for r in list {
        let _ = writeln!(io.out, "{r}");
    }
    0
}
