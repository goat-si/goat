//! `relay add|rm <url>`: with no daemon, the list is edited under the state lock (an edit that changes nothing writes
//! nothing, and removing the last relay sets `relaysOff` so `up --default-relays` keeps it); with a Rust daemon the
//! new list goes to op `relays` and the running node switches to it.
//!
//! Owner: lane P2-C (links). Ports `pen/internal/cli/relaycmd.go:58-157` (`runRelayEdit`).

use goat2_pen_node::links::valid_relays;
use goat2_pen_store::config::Config;

use super::super::common::{Dialed, answer_error, dial_checked};
use super::Io;

/// The edited list and whether the relay was already there.
fn edit(verb: &str, u: &str, c: &Config) -> Result<(Vec<String>, bool), String> {
    let mut list = c.relay_list();
    if verb == "add" {
        if list.iter().any(|x| x == u) {
            return Ok((list, true));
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
fn offline(home: &goat2_pen_store::Home, verb: &str, u: &str) -> Result<Edited, String> {
    let _g = home.lock().map_err(|e| e.to_string())?;
    let mut c = home.load_config().map_err(|e| e.to_string())?;
    let r = edit(verb, u, &c);
    if let Ok((list, false)) = &r {
        c.set_relays(list);
        if list.is_empty() {
            // removed on purpose: goat2-pen up --default-relays leaves it so
            c.relays_off = true;
        }
        home.save_config(&c).map_err(|e| e.to_string())?;
    }
    Ok(r)
}

pub(super) fn run(verb: &str, args: &[String], io: &mut Io<'_>) -> i32 {
    if args.len() != 1 {
        let _ = writeln!(io.err, "usage: goat2-pen relay {verb} <url>");
        return 2;
    }
    let u = args[0].trim_end_matches('/');
    let home = match (io.open)() {
        Ok(h) => h,
        Err(e) => return io.fail(e),
    };
    let cfg = match home.load_config() {
        Ok(c) => c,
        Err(e) => return io.fail(e),
    };
    let edited = match dial_checked(&home) {
        Ok(Dialed::NotRunning) => match offline(&home, verb, u) {
            Ok(r) => r,
            Err(e) => return io.fail(e),
        },
        Err(e) => return io.fail(e),
        Ok(Dialed::Rust(mut conn)) => {
            let r = edit(verb, u, &cfg);
            if let Ok((list, false)) = &r {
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
                let _ = writeln!(io.out, "the running node now uses:");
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
