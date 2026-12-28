//! `join <token> [--name N] [--no-service]`: join the mesh an invite token names, then list the members. A running daemon
//! joins; with none this verb joins by itself, saves the mesh and the token's relays, and starts the node in the
//! background as `up` does ([up::start]).
//!
//! One order differs from Go: a start that would be refused (a Go daemon on the node, or another program's service with
//! --no-service) is refused before anything is written and before the invite, which admits one machine once, is used.
//!
//! Owner: lane P2-B (membership). Ports: `pen/internal/cli/join.go`.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::socket::NetEnv;
use goat2_pen_node::account::LEFT_MARKER;
use goat2_pen_node::membership::already_in_mesh;
use goat2_pen_node::wiring::{JoinFrom, join_by_token};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::offers::OFFERS_FILE;
use serde_json::json;

use super::Invocation;
use super::common::{Flags, default_name, fail, open_state, tag, valid_name};
use super::login::process_pq;
use super::revoke::{CallError, call};
use super::up;
use crate::pq_flag::quote;

/// How long a join without a daemon may take (Go's context of `RunJoin`).
const JOIN_TIMEOUT: Duration = Duration::from_secs(2 * 60);

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("join")
        .string("name", "", "this node's name")
        .string("owner", "", "not allowed when joining an existing mesh")
        .bool(
            "no-service",
            false,
            "never install a systemd or launchd service",
        );
    let Ok(pos) = f.parse(inv.args) else {
        return 2;
    };
    if f.passed("owner") {
        return fail("--owner cannot be used when joining an existing mesh");
    }
    if pos.len() != 1 {
        eprintln!("usage: goat2-pen join <token> [--name N]");
        return 2;
    }
    let tok = match InviteToken::parse(tag(inv.channel), &pos[0]) {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    if let Err(e) = join(
        inv,
        &home,
        &tok,
        f.get_str("name"),
        f.get_bool("no-service"),
    ) {
        return match e {
            Failed::Join(e) => fail(e),
            Failed::Start(code) => code,
        };
    }
    // the members as a fresh ls prints them (Go prints its own ls answer)
    super::ls::run(&Invocation {
        channel: inv.channel,
        verb: "ls",
        args: &[],
        require_pq: false,
    })
}

enum Failed {
    Join(String),
    /// The start printed why and ended with this code.
    Start(i32),
}

impl From<String> for Failed {
    fn from(e: String) -> Self {
        Failed::Join(e)
    }
}

fn join(
    inv: &Invocation<'_>,
    home: &Home,
    tok: &InviteToken,
    name: String,
    no_service: bool,
) -> Result<(), Failed> {
    up::may_start(home, no_service)?;
    // Starting a node here again: the left marker goes in the state-lock hold that makes the identity, so a resumed
    // goat2-pen leave cannot delete the new node's files.
    let (id, _) = home
        .ensure_identity_clearing(LEFT_MARKER)
        .map_err(|e| e.to_string())?;
    let cfg = home.load_config().map_err(|e| e.to_string())?;
    let name = [name, cfg.name, default_name()]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or_default();
    if !valid_name(&name) {
        return Err(format!("invalid name {}", quote(&name)).into());
    }
    let req = json!({"op": "join", "token": tok.encode(tag(inv.channel)).as_str(), "name": name});
    match call(home, &req, None) {
        Ok(_) => return Ok(()),
        Err(CallError::NotRunning) => {}
        Err(e) => return Err(e.text().into()),
    }
    join_offline(inv, home, Arc::new(id), tok, &name)?;
    let s = up::Start::after(inv, home, no_service);
    match up::start(home, &s, &mut std::io::sink(), &mut std::io::stderr()) {
        0 => Ok(()),
        code => Err(Failed::Start(code)),
    }
}

/// `joinOffline`: joins without a running daemon and saves the mesh and the token's relays.
fn join_offline(
    inv: &Invocation<'_>,
    home: &Home,
    id: Arc<PenIdentity>,
    tok: &InviteToken,
    name: &str,
) -> Result<(), String> {
    if let Some(cur) = MeshFile::load(home).map_err(|e| e.to_string())? {
        let n = cur.set.compute_view().members.len();
        if n > 1 {
            return Err(already_in_mesh(n));
        }
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let from = JoinFrom {
        channel: home.channel(),
        env: &NetEnv::system(),
        pq: process_pq(inv),
        standby: &super::pipe::home_standby(home),
    };
    let joined = rt.block_on(join_by_token(&from, id, tok, name, JOIN_TIMEOUT));
    rt.shutdown_background();
    let mut mesh = MeshFile::new(joined?);
    mesh.adopt();
    mesh.save(home).map_err(|e| e.to_string())?;
    // the solo mesh's invites; one that stays names a mesh this node left and admits nobody
    let _ = home.remove(OFFERS_FILE);
    home.update_config(|c| {
        *c = Config {
            name: name.to_owned(),
            download_relay: std::mem::take(&mut c.download_relay),
            ..Config::default()
        };
        c.set_relays(&tok.relays);
    })
    .map_err(|e| e.to_string())
}
