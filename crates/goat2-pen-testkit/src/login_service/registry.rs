//! The mesh registry: register, vouch, forget, fleet reset, entitlement refresh and account deletion (Go `logintest.go`,
//! `fleet_reset.go`).

use std::time::{Duration, SystemTime};

use goat2_pen_proto::identity::{node_id, valid_node_name};
use goat2_pen_proto::login;
use serde_json::json;

use super::state::{Answer, Displaced, Entry, Input, Member, Service, error, millis};

/// How long a forgotten machine cannot be vouched for.
const FORGOTTEN_MS: i64 = 40 * 60 * 1000;
/// `login.FleetResetConfirmPhrase`.
const RESET_PHRASE: &str = "RESET FLEET";

impl Service {
    pub(super) fn register(&self, body: &[u8]) -> Answer {
        let Some(input) = Input::read(body, &["meshId", "proof"], &["assertion"]) else {
            return error(400, "bad request");
        };
        let mesh_id = input.text("meshId");
        let Some(a) = input.assertion.as_ref().filter(|_| !mesh_id.is_empty()) else {
            return error(400, "bad request");
        };
        let message = login::register_message(&a.body, mesh_id);
        let Some(sign) = goat2_pen_proto::identity::decode_key_32(&a.claims.sign_pub)
            .ok()
            .filter(|k| input.proven(k, &message))
        else {
            return error(400, "bad_proof");
        };
        let mut guard = self.lock();
        let s = &mut *guard;
        if a.verify(&self.login_key()).is_err() || a.claims.iss != self.url {
            return error(400, "bad_signature");
        }
        if millis(SystemTime::now()) >= a.claims.exp.saturating_mul(1000) {
            return error(400, "expired");
        }
        let hash = a.hash();
        if s.reset_for.contains(&hash) {
            return error(403, "login_intent_required");
        }
        if s.used.contains(&hash) {
            return error(409, "assertion_used");
        }
        // AssertionBody.CanonicalAccountID
        let account = if a.claims.account_id.is_empty() {
            &a.claims.sub
        } else {
            &a.claims.account_id
        };
        let e = s.registry.entry(account.clone()).or_insert_with(|| Entry {
            mesh_id: mesh_id.to_owned(),
            ..Entry::default()
        });
        if e.mesh_id != mesh_id {
            return (
                409,
                json!({ "error": "mesh_mismatch", "meshId": e.mesh_id }),
            );
        }
        let node = node_id(&sign);
        let name = s.names.get(&hash).cloned().unwrap_or_default();
        e.nodes.insert(node.clone(), member(a, name));
        e.vouched_by.remove(&node);
        s.used.insert(hash);
        (
            200,
            json!({ "ok": true, "nodeId": node, "meshId": mesh_id }),
        )
    }

    pub(super) fn vouch(&self, body: &[u8]) -> Answer {
        const NAMES: [&str; 7] = [
            "accountId",
            "meshId",
            "memberSignPub",
            "memberNoisePub",
            "name",
            "by",
            "proof",
        ];
        let bad = || error(400, "bad_request");
        let Some(input) = Input::read(body, &NAMES, &["ts"]) else {
            return bad();
        };
        let (account, mesh) = (input.text("accountId"), input.text("meshId"));
        let keys = (
            input.key("by"),
            input.key("memberSignPub"),
            input.key("memberNoisePub"),
        );
        let (Some(by), Some(sign), Some(noise)) = keys else {
            return bad();
        };
        let now = millis(SystemTime::now());
        let message = login::vouch_message(account, mesh, &sign, &noise, input.ts);
        if account.is_empty()
            || mesh.is_empty()
            || !input.fresh(now)
            || !input.proven(&by, &message)
        {
            return bad();
        }
        let (by_id, node) = (node_id(&by), node_id(&sign));
        let name = match input.text("name") {
            "" => format!("host-{}", &node[..6]),
            n => n.to_owned(),
        };
        if by_id == node || !valid_node_name(&name) {
            return bad();
        }
        let mut guard = self.lock();
        let s = &mut *guard;
        let elsewhere = s
            .registry
            .iter()
            .any(|(a, e)| a != account && e.nodes.contains_key(&node));
        let deleted = s.deleted.contains(account);
        let Some(e) = s.registry.get_mut(account).filter(|_| !deleted) else {
            return error(403, "account_inactive");
        };
        if !e.nodes.contains_key(&by_id) || e.vouched_by.contains_key(&by_id) {
            return error(403, "voucher_not_eligible");
        }
        if e.mesh_id != mesh {
            return error(409, "mesh_mismatch");
        }
        if s.forgot_at
            .get(&node)
            .is_some_and(|at| now - at < FORGOTTEN_MS)
        {
            return (
                409,
                json!({ "error": "member_forgotten", "retryAfterSec": 2400 }),
            );
        }
        if elsewhere {
            return error(403, "node_owned_by_other_account");
        }
        let already = e.nodes.contains_key(&node);
        if !already {
            let member = Member {
                sign_pub: input.text("memberSignPub").to_owned(),
                noise_pub: input.text("memberNoisePub").to_owned(),
                name,
            };
            e.nodes.insert(node.clone(), member);
            e.vouched_by.insert(node.clone(), by_id);
        }
        (
            200,
            json!({
                "ok": true, "nodeId": node, "meshId": e.mesh_id, "deviceKind": "host", "vouched": true,
                "alreadyRegistered": already, "activeHosts": e.nodes.len(), "maxHosts": 0,
            }),
        )
    }

    pub(super) fn forget(&self, body: &[u8]) -> Answer {
        let Some(input) = Input::read(body, &["nodeId", "by", "proof"], &["ts"]) else {
            return error(400, "bad request");
        };
        let node = input.text("nodeId");
        let now = millis(SystemTime::now());
        let message = login::forget_message(node, input.ts);
        let Some(by) = input
            .key("by")
            .filter(|by| input.fresh(now) && input.proven(by, &message))
        else {
            return error(400, "bad proof or stale ts");
        };
        let by_id = node_id(&by);
        let mut guard = self.lock();
        let s = &mut *guard;
        let known = s.registry.values().any(|e| e.nodes.contains_key(&by_id));
        for e in s.registry.values_mut() {
            if !e.nodes.contains_key(node) {
                continue;
            }
            if !e.nodes.contains_key(&by_id) && by_id != node {
                return error(403, "signer is not under this account");
            }
            e.nodes.remove(node);
            e.vouched_by.remove(node);
            s.forgot_at.insert(node.to_owned(), now);
        }
        if known {
            s.forgot_at.insert(node.to_owned(), now);
        }
        (200, json!({ "ok": true }))
    }

    /// The command's service mints no entitlement: a registered machine is told that none is available.
    pub(super) fn refresh_entitlement(&self, authorization: &str, body: &[u8]) -> Answer {
        if !authorization.trim().is_empty() {
            return error(401, "unexpected_bearer_on_pop_refresh");
        }
        let Some(input) = Input::read(body, &["accountId", "by", "proof"], &["ts"])
            .filter(|i| !i.text("accountId").is_empty())
        else {
            return error(400, "bad_request");
        };
        let account = input.text("accountId");
        let message = login::entitlement_refresh_message(account, input.ts);
        let now = millis(SystemTime::now());
        let Some(by) = input
            .key("by")
            .filter(|by| input.fresh(now) && input.proven(by, &message))
        else {
            return error(400, "bad_proof_or_stale_ts");
        };
        let by_id = node_id(&by);
        let s = self.lock();
        let registered = s
            .registry
            .get(account)
            .is_some_and(|e| e.nodes.contains_key(&by_id));
        if registered {
            return error(403, "entitlement_unavailable");
        }
        match s.displaced.get(&by_id) {
            Some(d) => (
                403,
                json!({ "error": "fleet_reset_displaced", "displacedAtMs": d.at_ms, "actorNodeName": d.actor }),
            ),
            None => error(403, "node_not_registered"),
        }
    }

    pub(super) fn delete_account(&self, body: &[u8]) -> Answer {
        let Some(input) = Input::read(body, &["accountId", "by", "proof"], &["ts"])
            .filter(|i| !i.text("accountId").is_empty())
        else {
            return error(400, "bad request");
        };
        let account = input.text("accountId");
        let message = login::delete_account_message(account, input.ts);
        let now = millis(SystemTime::now());
        let Some(by) = input
            .key("by")
            .filter(|by| input.fresh(now) && input.proven(by, &message))
        else {
            return error(400, "bad proof or stale ts");
        };
        let mut guard = self.lock();
        let s = &mut *guard;
        let deleted = s.deleted.contains(account);
        let Some(e) = s.registry.get(account).filter(|_| !deleted) else {
            return error(404, "not_found");
        };
        if !e.nodes.contains_key(&node_id(&by)) {
            return (
                403,
                json!({ "error": "forbidden", "message": "signer is not authorized for this account" }),
            );
        }
        s.registry.remove(account);
        s.deleted.insert(account.to_owned());
        (200, json!({ "deleted": true, "accountId": account }))
    }

    /// The command's service holds no invite code and knows no bearer: a proven request of a registered machine reaches
    /// the code check and finds none.
    pub(super) fn redeem_early_access(&self, bearer: &str, body: &[u8]) -> Answer {
        let Some(input) = Input::read(body, &["code", "accountId", "by", "proof"], &["ts"]) else {
            return error(400, "bad_request");
        };
        let code = login::normalize_early_access_code(input.text("code"));
        if !valid_early_access_code(&code) {
            return error(400, "invalid_code_format");
        }
        if !bearer.is_empty() {
            return error(401, "invalid_bearer");
        }
        let account = input.text("accountId");
        let given = ["accountId", "by", "proof"].map(|n| !input.text(n).is_empty());
        if given.contains(&false) || input.ts == 0 {
            return error(401, "unauthorized");
        }
        let message = login::redeem_early_access_message(account, &code, input.ts);
        let now = millis(SystemTime::now());
        let Some(by) = input
            .key("by")
            .filter(|by| input.fresh(now) && input.proven(by, &message))
        else {
            return error(400, "bad_proof_or_stale_ts");
        };
        let by_id = node_id(&by);
        let s = self.lock();
        match s
            .registry
            .iter()
            .find(|(_, e)| e.nodes.contains_key(&by_id))
        {
            Some((owner, _)) if owner == account => error(404, "invalid_code"),
            _ => error(403, "forbidden"),
        }
    }

    pub(super) fn fleet_reset(&self, body: &[u8]) -> Answer {
        const NAMES: [&str; 6] = [
            "oldMeshId",
            "newMeshId",
            "name",
            "proof",
            "confirmPhrase",
            "recoveryCode",
        ];
        let input = Input::read(body, &NAMES, &["ts", "assertion"]).filter(|i| {
            self.options.fleet_reset
                && !i.text("newMeshId").is_empty()
                && i.text("confirmPhrase") == RESET_PHRASE
        });
        let Some(input) = input else {
            return error(400, "bad_request");
        };
        let Some(a) = input.assertion.as_ref() else {
            return error(400, "bad_request");
        };
        let (old_mesh, new_mesh) = (input.text("oldMeshId"), input.text("newMeshId"));
        if old_mesh == new_mesh {
            return error(400, "same_mesh");
        }
        let account = a.claims.account_id.as_str();
        let at = SystemTime::now();
        let message = login::fleet_reset_message(&a.body, account, old_mesh, new_mesh, input.ts);
        let sign = goat2_pen_proto::identity::decode_key_32(&a.claims.sign_pub)
            .ok()
            .filter(|_| a.verify(&self.login_key()).is_ok() && input.fresh(millis(at)))
            .filter(|k| input.proven(k, &message));
        let Some(sign) = sign else {
            return error(400, "bad_proof");
        };
        self.wait_at_gate();
        let mut guard = self.lock();
        let s = &mut *guard;
        let hash = a.hash();
        let (wanted, given) = (
            self.options.recovery_code.as_str(),
            input.text("recoveryCode"),
        );
        let registered = s.registry.get(account).map_or("", |e| e.mesh_id.as_str());
        if !s.reset_for.contains(&hash) {
            return error(403, "reset_intent_required");
        }
        if !wanted.is_empty() && given.is_empty() {
            return error(403, "recovery_code_required");
        }
        if wanted != given {
            return error(403, "invalid_recovery_code");
        }
        if registered != old_mesh {
            return error(409, "mesh_mismatch");
        }
        if !s.used.insert(hash) {
            return error(409, "assertion_used");
        }
        s.reset_at.insert(account.to_owned(), at);
        s.fleet_resets += 1;
        let node = node_id(&sign);
        let name = input.text("name");
        let old = s.registry.remove(account).unwrap_or_default();
        let mut count = 0;
        for id in old.nodes.into_keys().filter(|id| *id != node) {
            count += 1;
            let displaced = Displaced {
                at_ms: millis(at),
                actor: name.to_owned(),
            };
            s.displaced.insert(id, displaced);
        }
        s.displaced.remove(&node);
        let entry = Entry {
            mesh_id: new_mesh.to_owned(),
            nodes: [(node.clone(), member(a, name.to_owned()))].into(),
            ..Entry::default()
        };
        s.registry.insert(account.to_owned(), entry);
        if self.options.lose_first_reset_answer && s.fleet_resets == 1 {
            return error(502, "upstream");
        }
        (
            200,
            json!({
                "ok": true, "meshId": new_mesh, "nodeId": node, "displacedCount": count, "entitlement": "",
                "relayPushResults": [{ "ok": true }],
            }),
        )
    }

    /// The command's `OnFleetReset`: `asked` is written and `go` awaited, for 30 seconds at most.
    fn wait_at_gate(&self) {
        let Some(gate) = &self.options.reset_gate else {
            return;
        };
        std::fs::write(gate.join("asked"), "").expect("the reset gate's folder");
        for _ in 0..3000 {
            if gate.join("go").exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn member(a: &login::Assertion, name: String) -> Member {
    Member {
        sign_pub: a.claims.sign_pub.clone(),
        noise_pub: a.claims.noise_pub.clone(),
        name,
    }
}

/// `login.ValidEarlyAccessCode` of a normalized code: `GOAT-XXXX-XXXX`.
fn valid_early_access_code(code: &str) -> bool {
    let groups: Vec<&str> = code.split('-').collect();
    let group = |g: &str| g.len() == 4 && g.bytes().all(|b| b.is_ascii_alphanumeric());
    groups.len() == 3 && groups[0] == "GOAT" && group(groups[1]) && group(groups[2])
}
