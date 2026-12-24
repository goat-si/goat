//! The fleet reset proof against `pen/protocol/vectors/fleet-reset.json`, which the Go client reads too. The vector was
//! written by a program of its own from the contract's text.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer as _, SigningKey};
use goat2_pen_proto::login::fleet_reset_message;
use serde_json::Value;

const VECTOR: &str = include_str!("../../../pen/protocol/vectors/fleet-reset.json");

#[test]
fn the_message_and_proof_match_the_vector() {
    let v: Value = serde_json::from_str(VECTOR).unwrap();
    let raw = |x: &Value| URL_SAFE_NO_PAD.decode(x.as_str().unwrap()).unwrap();
    let key = SigningKey::from_bytes(&raw(&v["seed"]).try_into().unwrap());
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    for c in cases {
        let m = fleet_reset_message(
            &raw(&v["assertionBody"]),
            v["accountId"].as_str().unwrap(),
            c["oldMeshId"].as_str().unwrap(),
            c["newMeshId"].as_str().unwrap(),
            v["ts"].as_u64().unwrap(),
        );
        assert_eq!(m, raw(&c["message"]), "old mesh {}", c["oldMeshId"]);
        assert_eq!(key.sign(&m).to_bytes().to_vec(), raw(&c["proof"]));
    }
}
