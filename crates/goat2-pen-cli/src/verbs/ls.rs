//! `ls [--json] [--watch [--until-revoked <member>]]`: list members. The daemon answers over a checked connection (a Go daemon is refused);
//! with no daemon, the view is read from disk (`uplink` `daemon not running`). `--json` prints Go's
//! `json.MarshalIndent(ls, "", "  ")` of the answer, `--watch` one line per view change, until `--until-revoked`'s
//! member is revoked.

use goat2_pen_node::control::MemberJson;
use goat2_pen_node::control::status::account_of;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::reply::{LsMember, LsReply, LsRevoked};
use goat2_pen_proto::identity::fingerprint;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::VIA_GOOGLE;
use goat2_pen_proto::mesh::set::{MAX_ORDINARY, MAX_RECORDS};
use goat2_pen_store::Home;
use serde_json::Value;

use super::Invocation;
use super::common::{
    Dialed, Flags, answer_error, dial_checked, fail, local_view, open_state, sanitize, short,
    shown_email,
};

/// `daemon.ErrNotRunning`.
const NOT_RUNNING: &str = "the pen daemon is not running (goat2-pen up starts it)";

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("ls")
        .bool("json", false, "print JSON")
        .bool("watch", false, "print a line on every view change")
        .string(
            "until-revoked",
            "",
            "with --watch: exit 0 once this member is revoked",
        );
    if f.parse(inv.args).is_err() {
        return 2;
    }
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let (json, watch) = (f.get_bool("json"), f.get_bool("watch"));
    let mut conn = match dial_checked(&home) {
        Ok(Dialed::Rust(c)) => Some(c),
        Ok(Dialed::NotRunning) if !watch => None,
        Ok(Dialed::NotRunning) => return fail(NOT_RUNNING),
        Err(e) => return fail(e),
    };
    if watch {
        let Some(mut c) = conn.take() else {
            return fail(NOT_RUNNING);
        };
        let until = match f.get_str("until-revoked").as_str() {
            "" => None,
            arg => match super::revoke::node_id_of(&home, arg) {
                Ok(id) => Some(id),
                Err(e) => return fail(e),
            },
        };
        if let Err(e) = c.send(b"{\"op\":\"watch\"}") {
            return fail(e);
        }
        loop {
            let Ok(line) = c.next(None) else {
                return fail("the daemon closed the watch");
            };
            if let Some(e) = answer_error(&line) {
                return fail(e);
            }
            let Ok(w) = serde_json::from_slice::<Value>(&line) else {
                return fail("the daemon closed the watch");
            };
            if json {
                println!("{}", String::from_utf8_lossy(&line));
            } else {
                let at = w["at"].as_i64().unwrap_or(0);
                let t = chrono::DateTime::from_timestamp_millis(at)
                    .map(|t| {
                        t.with_timezone(&chrono::Local)
                            .format("%H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                println!(
                    "{t} members: {}; revoked: {}",
                    ref_names(&w["members"]),
                    ref_names(&w["revoked"])
                );
            }
            let mut revoked = w["revoked"].as_array().into_iter().flatten();
            if until.is_some() && revoked.any(|m| m["nodeId"].as_str() == until.as_deref()) {
                return 0;
            }
        }
    }
    let raw = match conn {
        Some(mut c) => {
            if let Err(e) = c.send(b"{\"op\":\"ls\"}") {
                return fail(e);
            }
            match c.next(None) {
                Ok(line) => {
                    if let Some(e) = answer_error(&line) {
                        return fail(e);
                    }
                    line
                }
                Err(e) => return fail(e),
            }
        }
        None => match offline_ls(&home) {
            Ok(b) => b,
            Err(e) => return fail(e),
        },
    };
    if json {
        println!("{}", String::from_utf8_lossy(&indent(&raw)));
        return 0;
    }
    let Ok(ls) = serde_json::from_slice::<Value>(&raw) else {
        return fail("invalid answer from the daemon");
    };
    let alias = format!("{}-pen-", goat2_pen_store::dirs::product(home.channel()));
    print!(
        "{}",
        print_members(&ls, &home.dir().display().to_string(), &alias)
    );
    0
}

fn ref_names(rs: &Value) -> String {
    let names: Vec<String> = rs
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let id = r["nodeId"].as_str().unwrap_or("");
            format!(
                "{}({})",
                or_dash(r["name"].as_str().unwrap_or("")),
                short(id)
            )
        })
        .collect();
    if names.is_empty() {
        "-".into()
    } else {
        names.join(", ")
    }
}

fn fingerprint_of(noise_pub: &str) -> String {
    b64::decode_key(noise_pub).map_or_else(|| "?".into(), |k| fingerprint(&k))
}

/// `offlineLs`: the answer from the view on disk.
fn offline_ls(home: &Home) -> Result<Vec<u8>, String> {
    let v = local_view(home)?;
    let me = home
        .load_identity()
        .ok()
        .flatten()
        .map(|id| id.node_id())
        .unwrap_or_default();
    let members = v
        .sorted_members()
        .into_iter()
        .map(|m| LsMember {
            fingerprint: fingerprint_of(&m.noise_pub),
            is_self: m.node_id == me,
            admitted_by_name: v
                .members
                .get(&m.admitted_by)
                .map(|a| a.name.clone())
                .unwrap_or_default(),
            member: MemberJson(m),
            ..LsMember::default()
        })
        .collect();
    let ls = LsReply {
        self_id: me,
        mesh_id: v.mesh_id.clone(),
        uplink: "daemon not running".into(),
        members,
        revoked: v
            .sorted_revoked()
            .into_iter()
            .map(|m| LsRevoked {
                member: MemberJson(m),
                traffic_24h: None,
            })
            .collect(),
        account: v.account.as_ref().map(account_of),
        locked: v.locked,
        ..LsReply::default()
    };
    let mut b = encoder_line(&ls);
    b.pop();
    Ok(b)
}

/// `json.Indent(dst, src, "", "  ")` of compact JSON (what `MarshalIndent` writes for the value it decoded).
fn indent(src: &[u8]) -> Vec<u8> {
    let src = src.strip_suffix(b"\n").unwrap_or(src);
    let mut out = Vec::with_capacity(src.len() * 2);
    let (mut depth, mut in_str, mut esc, mut pending_open) = (0usize, false, false, false);
    let newline = |out: &mut Vec<u8>, depth: usize| {
        out.push(b'\n');
        for _ in 0..depth {
            out.extend_from_slice(b"  ");
        }
    };
    for &c in src {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        if pending_open && c != b'}' && c != b']' {
            depth += 1;
            newline(&mut out, depth);
        }
        let was_open = std::mem::take(&mut pending_open);
        match c {
            b'"' => {
                in_str = true;
                out.push(c);
            }
            b'{' | b'[' => {
                out.push(c);
                pending_open = true;
            }
            b'}' | b']' => {
                if !was_open {
                    depth = depth.saturating_sub(1);
                    newline(&mut out, depth);
                }
                out.push(c);
            }
            b',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            b':' => out.extend_from_slice(b": "),
            _ => out.push(c),
        }
    }
    out
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() { "-" } else { s }
}

/// Go's `Duration.Round(time.Second).String()` for a whole number of seconds.
fn go_seconds(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}h{m}m{s}s")
    } else if m > 0 {
        format!("{m}m{s}s")
    } else {
        format!("{s}s")
    }
}

fn ago(ms: i64) -> String {
    if ms == 0 {
        return "never".into();
    }
    let d = chrono::Utc::now().timestamp_millis() - ms;
    let secs = (d + 500).div_euclid(1000);
    if secs < 1 {
        return "just now".into();
    }
    format!("{} ago", go_seconds(secs))
}

/// `humanBytes`: SI units with three significant digits.
fn human_bytes(n: u64) -> String {
    if n < 1000 {
        return format!("{n} B");
    }
    let mut f = n as f64;
    for unit in ["kB", "MB", "GB", "TB", "PB"] {
        f /= 1000.0;
        if f < 999.5 || unit == "PB" {
            return if f < 9.995 {
                format!("{f:.2} {unit}")
            } else if f < 99.95 {
                format!("{f:.1} {unit}")
            } else {
                format!("{f:.0} {unit}")
            };
        }
    }
    String::new()
}

fn in_out(t: &Value) -> String {
    if t.is_null() {
        return "-".into();
    }
    format!(
        "{} / {}",
        human_bytes(t["in"].as_u64().unwrap_or(0)),
        human_bytes(t["out"].as_u64().unwrap_or(0))
    )
}

fn via(m: &Value) -> String {
    if m["via"].as_str() == Some(VIA_GOOGLE) {
        return match m["email"].as_str().unwrap_or("") {
            "" => "account".into(),
            email => format!("google {}", sanitize(email)),
        };
    }
    if m["admittedBy"].as_str().unwrap_or("").is_empty() {
        return "-".into();
    }
    "invite".into()
}

/// `text/tabwriter` with minwidth 2, tabwidth 4, padding 2, blanks: every row has the same cells.
fn tabulate(rows: &[Vec<String>]) -> String {
    let cols = rows
        .iter()
        .map(|r| r.len().saturating_sub(1))
        .max()
        .unwrap_or(0);
    let widths: Vec<usize> = (0..cols)
        .map(|j| {
            rows.iter()
                .filter(|r| j + 1 < r.len())
                .map(|r| r[j].chars().count() + 2)
                .max()
                .unwrap_or(0)
                .max(2)
        })
        .collect();
    let mut out = String::new();
    for r in rows {
        for (j, cell) in r.iter().enumerate() {
            out.push_str(cell);
            if j + 1 < r.len() {
                out.push_str(&" ".repeat(widths[j] - cell.chars().count()));
            }
        }
        out.push('\n');
    }
    out
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// `printMembers` with `printAccount`, `printTraffic` and `printNotAMember`.
fn print_members(ls: &Value, state_dir: &str, alias: &str) -> String {
    let mut w = String::new();
    if ls["account"].is_null() {
        w.push_str("account  none (machines join by invite)\n");
    } else {
        let a = &ls["account"];
        w.push_str(&format!(
            "account  Google sub {} via {}, login key {}\n",
            sanitize(str_of(a, "sub")),
            sanitize(str_of(a, "loginUrl")),
            str_of(&a["loginKey"], "kid")
        ));
    }
    if ls["locked"].as_bool() == Some(true) {
        w.push_str(&format!(
            "lock     on: new machines wait for goat2-pen approve ({} pending here)\n",
            ls["pending"].as_i64().unwrap_or(0)
        ));
    }
    if !str_of(ls, "saveError").is_empty() {
        w.push_str(&format!("state    cannot be written ({}): records other members send are not kept and their syncs fail; free disk space or fix the folder's permissions\n", sanitize(str_of(ls, "saveError"))));
    }
    if !str_of(ls, "hostKeysError").is_empty() {
        w.push_str(&format!(
            "ssh      {}\n",
            sanitize(str_of(ls, "hostKeysError"))
        ));
    }
    let records = ls["records"].as_u64().unwrap_or(0) as usize;
    if records >= MAX_ORDINARY {
        w.push_str(&format!("mesh     full: {records} records (new members, names, locks and bindings stop at {MAX_ORDINARY}, revokes at {MAX_RECORDS}); move to a new mesh\n"));
    }
    for u in ls["unforgotten"].as_array().into_iter().flatten() {
        w.push_str(&format!("login    still offers removed {} ({}) to new machines; this machine is not registered with {}, so run goat2-pen login here: once registered it removes the machine there\n", or_dash(str_of(u, "name")), short(str_of(u, "nodeId")), str_of(u, "loginUrl")));
    }
    let members: Vec<&Value> = ls["members"].as_array().into_iter().flatten().collect();
    let revoked: Vec<&Value> = ls["revoked"].as_array().into_iter().flatten().collect();
    let mut rows = vec![
        "NAME\tNODE\tFINGERPRINT\tPATH\tLAST SEEN\tVIA\tADMITTED BY\t24H IN/OUT"
            .split('\t')
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    ];
    for m in &members {
        let last = m["lastSeen"].as_i64().unwrap_or(0);
        let mut name = str_of(m, "name").to_owned();
        let seen = if m["self"].as_bool() == Some(true) {
            name.push_str(" (this node)");
            format!("uplink {}", str_of(ls, "uplink"))
        } else if m["online"].as_bool() == Some(true) {
            format!("online, {}", ago(last))
        } else if last == 0 {
            "not seen yet".into()
        } else {
            format!("offline, last seen {}", ago(last))
        };
        let by = if str_of(m, "admittedBy").is_empty() {
            "(founder)".to_owned()
        } else {
            str_of(m, "admittedByName").to_owned()
        };
        rows.push(vec![
            name,
            short(str_of(m, "nodeId")).into(),
            str_of(m, "fingerprint").into(),
            "relay".into(),
            seen,
            via(m),
            by,
            in_out(&m["traffic24h"]),
        ]);
    }
    for m in &revoked {
        rows.push(vec![
            or_dash(str_of(m, "name")).into(),
            short(str_of(m, "nodeId")).into(),
            fingerprint_of(str_of(m, "noisePub")),
            "-".into(),
            "revoked".into(),
            via(m),
            "-".into(),
            in_out(&m["traffic24h"]),
        ]);
    }
    w.push_str(&tabulate(&rows));
    for r in ls["relays24h"].as_array().into_iter().flatten() {
        let url = str_of(r, "url");
        let url = if url.is_empty() {
            "other relays".to_owned()
        } else {
            sanitize(url)
        };
        w.push_str(&format!(
            "relay    {url}: {} in, {} out in 24 h\n",
            human_bytes(r["in"].as_u64().unwrap_or(0)),
            human_bytes(r["out"].as_u64().unwrap_or(0))
        ));
    }
    let since = ls["trafficSince"].as_i64().unwrap_or(0);
    if since != 0 && chrono::Utc::now().timestamp_millis() - since < 23 * 3600 * 1000 {
        let t = chrono::DateTime::from_timestamp_millis(since)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        w.push_str(&format!("traffic  counted since {t}, when the daemon started; goat2-pen pipe, goat2-pen forward and sessions this machine accepted\n"));
    }
    let me = str_of(ls, "self");
    if !members
        .iter()
        .any(|m| m["self"].as_bool() == Some(true) || str_of(m, "nodeId") == me)
    {
        let why = if revoked.iter().any(|m| str_of(m, "nodeId") == me) {
            "it was revoked"
        } else {
            "the admit that added it never took effect (the machine that admitted it was revoked first)"
        };
        w.push_str(&format!("this machine is not a member of mesh {}: {why}. To use it again: goat2-pen down, remove {state_dir}, then join with an invite or goat2-pen login through a current member.\n", str_of(ls, "meshId")));
    }
    let bare: Vec<String> = members
        .iter()
        .filter(|m| {
            m["self"].as_bool() != Some(true) && m["hostKeys"].as_array().is_none_or(Vec::is_empty)
        })
        .map(|m| sanitize(str_of(m, "name")))
        .collect();
    if !bare.is_empty() {
        w.push_str(&format!("no ssh host keys from {}: ssh {alias}<name> refuses them until they publish some (goat2-pen ls there says why, unless no SSH server runs there)\n", bare.join(", ")));
    }
    let week = 7 * 24 * 3600 * 1000;
    for m in &members {
        let since = m["since"].as_i64().unwrap_or(0);
        if m["via"].as_str() == Some(VIA_GOOGLE)
            && chrono::Utc::now().timestamp_millis() - since < week
        {
            let account = match str_of(m, "email") {
                "" => shown_email(""),
                email => format!("Google {}", sanitize(email)),
            };
            w.push_str(&format!(
                "{} joined via {account}, fingerprint {} ({})\n",
                str_of(m, "name"),
                str_of(m, "fingerprint"),
                ago(since)
            ));
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_matches_go() {
        assert_eq!(
            String::from_utf8(indent(
                b"{\"a\":[],\"b\":{},\"c\":[1,{\"d\":\"x,:{\"}],\"e\":null}\n"
            ))
            .unwrap(),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    1,\n    {\n      \"d\": \"x,:{\"\n    }\n  ],\n  \"e\": null\n}"
        );
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1234), "1.23 kB");
        assert_eq!(human_bytes(999_500), "1.00 MB");
        assert_eq!(go_seconds(3723), "1h2m3s");
        assert_eq!(go_seconds(60), "1m0s");
    }

    #[test]
    fn tabwriter_pads_all_but_the_last_cell() {
        let rows = vec![
            vec!["NAME".to_owned(), "X".into(), "tail".into()],
            vec!["a".to_owned(), "long".into(), "t".into()],
        ];
        assert_eq!(tabulate(&rows), "NAME  X     tail\na     long  t\n");
    }
}
