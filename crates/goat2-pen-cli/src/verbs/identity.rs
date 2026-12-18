//! `identity [--json]`: make this node's keys without joining and print them, so a program can have an invite bound
//! to them before `join` runs (`join` keeps them). Over `goat2-pen-store`'s identity; refused while a `leave` has
//! not finished (the `left` marker).
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/identity.go`.

use goat2_pen_store::StoreError;
use goat2_pen_store::dirs::LEFT_MARKER;

use super::Invocation;
use super::common::{Flags, fail, open_state};

/// `IdentityReply` as `json.Encoder` writes it.
#[derive(serde::Serialize)]
struct IdentityReply {
    #[serde(rename = "nodeId")]
    node_id: String,
    #[serde(rename = "signPub")]
    sign_pub: String,
    #[serde(rename = "noisePub")]
    noise_pub: String,
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("identity").bool(
        "json",
        false,
        "print {nodeId, signPub, noisePub} as one JSON line",
    );
    let Ok(pos) = f.parse(inv.args) else {
        return 2;
    };
    if !pos.is_empty() {
        eprintln!("usage: goat2-pen identity [--json]");
        return 2;
    }
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let id = match home.ensure_identity_unless(LEFT_MARKER) {
        Ok((id, _)) => id,
        Err(StoreError::Refused(m)) if m == "state: marker present" => {
            return fail(
                "a goat2-pen leave has not finished on this machine; run goat2-pen leave again first",
            );
        }
        Err(e) => return fail(e),
    };
    let r = IdentityReply {
        node_id: id.node_id(),
        sign_pub: id.sign_pub_b64(),
        noise_pub: id.noise_pub_b64(),
    };
    if f.get_bool("json") {
        print!(
            "{}",
            String::from_utf8_lossy(&goat2_pen_proto::control::goencode::encoder_line(&r))
        );
        return 0;
    }
    print!(
        "nodeId   {}\nsignPub  {}\nnoisePub {}\n",
        r.node_id, r.sign_pub, r.noise_pub
    );
    0
}
