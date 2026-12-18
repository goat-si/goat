//! The P3-C parity cases for single calls: entitlement and JWT tokens, times, floats, source keys, subprotocols.

use ed25519_dalek::{Signer as _, SigningKey};
use goat2_pen_relay::policy::gojson::b64url_encode;
use hmac::{Hmac, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::p3c_support::{NOW, seed};

pub mod steps;

pub(crate) fn b64(s: &str) -> String {
    b64url_encode(s.as_bytes())
}

/// A compact JWS over the raw header and payload texts: signed with the seed's Ed25519 key, or HS256 under `hs`.
pub(crate) fn jws(header: &str, payload: &str, seed_byte: Option<u8>) -> String {
    let input = format!("{}.{}", b64(header), b64(payload));
    sign_input(&input, seed_byte)
}

pub(crate) fn sign_input(input: &str, seed_byte: Option<u8>) -> String {
    let sig = match seed_byte {
        Some(b) => SigningKey::from_bytes(&seed(b))
            .sign(input.as_bytes())
            .to_bytes()
            .to_vec(),
        None => vec![7u8; 64],
    };
    format!("{input}.{}", b64url_encode(&sig))
}

pub(crate) fn hs256(header: &str, payload: &str, secret: &str) -> String {
    let input = format!("{}.{}", b64(header), b64(payload));
    let mut mac = <Hmac<Sha256>>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(input.as_bytes());
    format!("{input}.{}", b64url_encode(&mac.finalize().into_bytes()))
}

pub(crate) const H1: &str = r#"{"alg":"EdDSA","typ":"JWT","kid":"k1"}"#;

pub(crate) fn ent_server() -> Value {
    json!({"now": NOW, "ent": {}})
}

pub fn ent_cases(cases: &mut Vec<Value>) {
    let n = NOW;
    let ok = format!(
        r#"{{"accountId":"acct-1","relayAllowed":true,"nodeId":"n1","iat":{},"exp":{},"scopes":["client","control"],"tier":"pro"}}"#,
        n - 10,
        n + 3600
    );
    let mut tokens: Vec<(String, String, Value)> = vec![
        ("ok".into(), jws(H1, &ok, Some(1)), ent_server()),
        (
            "sub_only".into(),
            jws(
                H1,
                &format!(r#"{{"sub":"acct-2","relayAllowed":true,"exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "conflict".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a1","sub":"a2","exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "folded".into(),
            jws(
                H1,
                &format!(
                    r#"{{"ACCOUNTID":"a1","RelayAllowed":true,"EXP":{},"ſcopes":["x"],"tieR":"ULTRA"}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "dups".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"x","accountId":"acct-3","exp":1,"exp":{},"scopes":["a","b"],"scopes":[null,"c"]}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "scopes_reuse".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","exp":{},"scopes":["a","b","c"],"scopes":["x"],"scopes":["y",null,null]}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "scopes_cleared".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","exp":{},"scopes":["a","b"],"scopes":[],"scopes":[null,null]}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "nulls".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","exp":{},"scopes":null,"tier":null,"capBytes":null}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "dup_scope".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{},"scopes":["x","x"]}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "bad_scope".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{},"scopes":["a b"]}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "many_scopes".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","exp":{},"scopes":[{}]}}"#,
                    n + 60,
                    (0..65)
                        .map(|i| format!("\"s{i}\""))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "bad_jti".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","jti":"a..b","exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "bad_room".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","room":"-r","exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "room_mismatch".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","room":"r2","exp":{}}}"#, n + 60),
                Some(1),
            ),
            json!({"now": n, "ent": {"room": "r1"}}),
        ),
        (
            "room_ok".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","room":"r1","exp":{}}}"#, n + 60),
                Some(1),
            ),
            json!({"now": n, "ent": {"room": "r1"}}),
        ),
        (
            "bad_vm".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","vm":"v/1","exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "issuer".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","iss":"x","exp":{}}}"#, n + 60),
                Some(1),
            ),
            json!({"now": n, "ent": {"issuer": "goat"}}),
        ),
        (
            "audience".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","aud":"x","exp":{}}}"#, n + 60),
                Some(1),
            ),
            json!({"now": n, "ent": {"aud": "wss://r"}}),
        ),
        (
            "no_exp".into(),
            jws(H1, r#"{"accountId":"a"}"#, Some(1)),
            ent_server(),
        ),
        (
            "expired".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{}}}"#, n - 300),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "in_skew".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{}}}"#, n - 299),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "small_skew".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{}}}"#, n - 2),
                Some(1),
            ),
            json!({"now": n, "ent": {"skewSecs": 1}}),
        ),
        (
            "nbf_future".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","nbf":{},"exp":{}}}"#, n + 301, n + 900),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "iat_future".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","iat":{},"exp":{}}}"#, n + 301, n + 900),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "exp_max".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{}}}"#, i64::MAX),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "cap_big".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","capBytes":4611686018427387905,"exp":{}}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "cap_neg".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","capBytes":-1,"exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "cap_float".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","capBytes":1.5,"exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "rate_neg".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","controlRate":-1,"exp":{}}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "rate_huge".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","controlBurst":1e400,"exp":{}}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "mibs".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","maxRateMiBs":0.5,"tier":"free","exp":{}}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "exp_float".into(),
            jws(
                H1,
                &format!(r#"{{"accountId":"a","exp":{}.0}}"#, n + 60),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "anon_fold".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","relayAllowed":true,"tier":"ANONYMOUſ","exp":{}}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "onboarding".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","nodeId":"n","scopes":["onboarding"],"iat":{},"exp":{}}}"#,
                    n,
                    n + 600
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "proxy".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a","allow_proxy":true,"scopes":["*"],"exp":{}}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "escapes".into(),
            jws(
                H1,
                &format!(
                    r#"{{"accountId":"a\u0031","tier":"\ud83d\ude00","exp":{}}}"#,
                    n + 60
                ),
                Some(1),
            ),
            ent_server(),
        ),
        (
            "payload_null".into(),
            jws(H1, "null", Some(1)),
            ent_server(),
        ),
        ("payload_array".into(), jws(H1, "[]", Some(1)), ent_server()),
        (
            "payload_trailing".into(),
            jws(H1, r#"{"accountId":"a","exp":9999999999} x"#, Some(1)),
            ent_server(),
        ),
        (
            "alg".into(),
            jws(r#"{"alg":"HS256","kid":"k1"}"#, &ok, Some(1)),
            ent_server(),
        ),
        (
            "typ_ok".into(),
            jws(
                r#"{"alg":"EdDSA","typ":"pen-entitlement+JWT","kid":"k1"}"#,
                &ok,
                Some(1),
            ),
            ent_server(),
        ),
        (
            "typ_bad".into(),
            jws(r#"{"alg":"EdDSA","typ":"x\"y","kid":"k1"}"#, &ok, Some(1)),
            ent_server(),
        ),
        (
            "kid_missing".into(),
            jws(r#"{"alg":"EdDSA"}"#, &ok, Some(1)),
            ent_server(),
        ),
        (
            "kid_unknown".into(),
            jws(r#"{"alg":"EdDSA","kid":"kë"}"#, &ok, Some(1)),
            ent_server(),
        ),
        (
            "kid_short".into(),
            jws(r#"{"alg":"EdDSA","kid":"short"}"#, &ok, Some(1)),
            ent_server(),
        ),
        (
            "kid_case".into(),
            jws(r#"{"ALG":"EdDSA","KID":"k1"}"#, &ok, Some(1)),
            ent_server(),
        ),
        ("wrong_key".into(), jws(H1, &ok, Some(2)), ent_server()),
        ("garbage_sig".into(), jws(H1, &ok, None), ent_server()),
        (
            "no_verifier".into(),
            jws(H1, &ok, Some(1)),
            json!({"now": n}),
        ),
    ];
    let good = jws(H1, &ok, Some(1));
    let (hp, sig) = good.rsplit_once('.').unwrap();
    let raw: Vec<(&str, String)> = vec![
        ("empty", String::new()),
        ("one", "a".into()),
        ("two", "a.b".into()),
        ("four", "a.b.c.d".into()),
        ("lead_dot", ".b.c".into()),
        ("empty_payload", "a..c".into()),
        ("empty_sig", format!("{hp}.")),
        (
            "bad_header_b64",
            format!("!!!.{}", &good[good.find('.').unwrap() + 1..]),
        ),
        (
            "header_not_json",
            sign_input(&format!("{}.{}", b64("nope"), b64(&ok)), Some(1)),
        ),
        ("sig_padded", format!("{hp}.{sig}=")),
        ("sig_short", format!("{hp}.{}", &sig[..40])),
        (
            "too_long",
            format!("{}.{}", "a".repeat(8000), "b".repeat(300)),
        ),
        ("newline", {
            let (h, p) = hp.split_once('.').unwrap();
            sign_input(&format!("{h}.{}\n{}", &p[..10], &p[10..]), Some(1))
        }),
    ];
    for (id, t) in raw {
        tokens.push((id.into(), t, ent_server()));
    }
    for (id, token, server) in tokens {
        cases.push(json!({"id": format!("ent_{id}"), "kind": "ent_verify", "token": token, "server": server}));
    }
    let sign: Vec<(&str, String, &str)> = vec![
        ("basic", ok.clone(), "k1"),
        ("floats", r#"{"accountId":"a","controlRate":1e21,"controlBurst":1.5e-7,"maxRateBytesPerSec":33554432,"maxRateMiBs":0.1,"exp":1}"#.into(), "k1"),
        ("flags", r#"{"accountId":"<&>","allow_proxy":true,"allowProxy":true,"browserWorkspace":true,"relayAllowed":false,"exp":0}"#.into(), "k-2"),
        ("kid_empty", ok.clone(), ""),
        ("kid_long", ok.clone(), "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"),
        ("undecodable", r#"{"exp":"x"}"#.into(), "k1"),
        (
            "float_tie",
            r#"{"accountId":"a","controlRate":1000000000000000.25,"maxRateMiBs":1000000000000000.75,"exp":1}"#.into(),
            "k1",
        ),
    ];
    for (id, raw, kid) in sign {
        cases.push(json!({"id": format!("sign_{id}"), "kind": "ent_sign", "raw": raw, "kid": kid, "server": ent_server()}));
    }
}

pub fn jwt_cases(cases: &mut Vec<Value>) {
    let n = NOW;
    let hh = r#"{"alg":"HS256","typ":"JWT"}"#;
    let he = r#"{"alg":"EdDSA"}"#;
    let p = |body: &str| body.replace("NOW", &n.to_string());
    let hs: Vec<(&str, String, i64)> = vec![
        ("ok", hs256(hh, &p(r#"{"jti":" j ","sub":" s ","iat":NOW,"exp":3000000000,"nodeId":"","node_id":" n ","account_id":"a","ownerLineageId":"L"}"#).replace("3000000000", &(n + 60).to_string()), "s3cret"), 0),
        ("no_exp", hs256(hh, r#"{"jti":"j"}"#, "s3cret"), 0),
        ("expired", hs256(hh, &format!(r#"{{"exp":{n}}}"#), "s3cret"), 0),
        ("too_long", hs256(hh, &format!(r#"{{"exp":{}}}"#, n + 24 * 3600 + 1), "s3cret"), 0),
        ("short_life", hs256(hh, &format!(r#"{{"exp":{}}}"#, n + 3601), "s3cret"), 3600),
        ("clamped_life", hs256(hh, &format!(r#"{{"exp":{}}}"#, n + 6 * 24 * 3600), "s3cret"), 30 * 24 * 3600),
        ("nbf_future", hs256(hh, &format!(r#"{{"exp":{},"nbf":{}}}"#, n + 60, n + 1), "s3cret"), 0),
        ("iat_zero", hs256(hh, &format!(r#"{{"exp":{},"iat":0,"nbf":null}}"#, n + 60), "s3cret"), 0),
        ("exp_float", hs256(hh, &format!(r#"{{"exp":{}.5}}"#, n + 60), "s3cret"), 0),
        ("exp_huge", hs256(hh, &format!(r#"{{"exp":{}}}"#, i64::MAX), "s3cret"), 0),
        ("folded", hs256(hh, &format!(r#"{{"EXP":{},"NODEID":"x","Owner_Lineage_ID":"y"}}"#, n + 60), "s3cret"), 0),
        ("wrong_secret", hs256(hh, &format!(r#"{{"exp":{}}}"#, n + 60), "other"), 0),
        ("wrong_alg", hs256(r#"{"alg":"hs256"}"#, &format!(r#"{{"exp":{}}}"#, n + 60), "s3cret"), 0),
        ("typ_bad", hs256(r#"{"alg":"HS256","typ":"jwt+x"}"#, &format!(r#"{{"exp":{}}}"#, n + 60), "s3cret"), 0),
        ("typ_case", hs256(r#"{"alg":"HS256","typ":"jWt"}"#, &format!(r#"{{"exp":{}}}"#, n + 60), "s3cret"), 0),
    ];
    for (id, tok, life) in hs {
        cases.push(json!({"id": format!("jwt_hs_{id}"), "kind": "jwt_verify", "alg": "HS256", "secret": "s3cret",
            "maxLifeSecs": life, "server": {"now": n},
            "headers": [["X-GOAT-Revocation-Authorization", format!("Bearer {tok}")]]}));
    }
    let good = hs256(hh, &format!(r#"{{"exp":{}}}"#, n + 60), "s3cret");
    let hdrs: Vec<(&str, Value)> = vec![
        ("none", json!([])),
        ("blank", json!([["X-GOAT-Revocation-Authorization", "  "]])),
        (
            "scheme_only",
            json!([["X-GOAT-Revocation-Authorization", "Bearer"]]),
        ),
        (
            "lower",
            json!([[
                "X-GOAT-Revocation-Authorization",
                format!("bearer  {good} ")
            ]]),
        ),
        (
            "basic",
            json!([["X-GOAT-Revocation-Authorization", format!("Basic {good}")]]),
        ),
        (
            "two",
            json!([
                ["X-GOAT-Revocation-Authorization", format!("Bearer {good}")],
                ["X-GOAT-Revocation-Authorization", "x"]
            ]),
        ),
        (
            "auth_only",
            json!([["Authorization", format!("Bearer {good}")]]),
        ),
        (
            "four_parts",
            json!([[
                "X-GOAT-Revocation-Authorization",
                format!("Bearer {good}.x")
            ]]),
        ),
        (
            "empty_part",
            json!([["X-GOAT-Revocation-Authorization", "Bearer a..c"]]),
        ),
    ];
    for (id, h) in hdrs {
        cases.push(json!({"id": format!("jwt_hdr_{id}"), "kind": "jwt_verify", "alg": "HS256", "secret": "s3cret",
            "server": {"now": n}, "headers": h}));
    }
    cases.push(json!({"id": "jwt_hs_empty_secret", "kind": "jwt_verify", "alg": "HS256", "secret": "",
        "server": {"now": n}, "headers": [["X-GOAT-Revocation-Authorization", format!("Bearer {good}")]]}));
    let ed: Vec<(&str, String)> = vec![
        (
            "ok",
            jws(
                he,
                &format!(
                    r#"{{"sub":"acct","accountId":"a","exp":{},"owner_lineage_id":"L"}}"#,
                    n + 60
                ),
                Some(3),
            ),
        ),
        (
            "wrong_key",
            jws(he, &format!(r#"{{"exp":{}}}"#, n + 60), Some(1)),
        ),
        (
            "hs_alg",
            hs256(hh, &format!(r#"{{"exp":{}}}"#, n + 60), "s3cret"),
        ),
    ];
    for (id, tok) in ed {
        cases.push(json!({"id": format!("jwt_ed_{id}"), "kind": "jwt_verify", "alg": "EdDSA", "server": {"now": n},
            "headers": [["X-GOAT-Revocation-Authorization", format!("Bearer {tok}")]]}));
    }
    let claims = json!({"jti": "j1", "sub": "acct", "nodeId": "n1", "accountId": "a<1>", "owner": "L", "iat": n, "exp": n + 60, "nbf": n - 1});
    cases.push(json!({"id": "jwt_sign_hs", "kind": "jwt_sign", "alg": "HS256", "secret": "k", "claims": claims, "server": {"now": n}}));
    cases.push(json!({"id": "jwt_sign_hs_empty", "kind": "jwt_sign", "alg": "HS256", "secret": "", "claims": claims, "server": {"now": n}}));
    cases.push(json!({"id": "jwt_sign_ed", "kind": "jwt_sign", "alg": "EdDSA", "claims": claims, "server": {"now": n}}));
    cases.push(json!({"id": "jwt_sign_min", "kind": "jwt_sign", "alg": "EdDSA", "claims": {}, "server": {"now": n}}));
    let ctl: Vec<(&str, Value)> = vec![
        ("none", json!([])),
        ("auth", json!([["Authorization", "Bearer adm"]])),
        ("auth_blank", json!([["Authorization", " "]])),
        (
            "rev_wins",
            json!([
                ["Authorization", "Bearer adm"],
                ["X-GOAT-Revocation-Authorization", "Bearer rev"]
            ]),
        ),
        (
            "rev_blank",
            json!([
                ["Authorization", "Bearer adm"],
                ["X-GOAT-Revocation-Authorization", ""]
            ]),
        ),
        (
            "rev_basic",
            json!([["X-GOAT-Revocation-Authorization", "Basic x"]]),
        ),
        ("tab", json!([["Authorization", "Bearer\tadm"]])),
    ];
    for (id, h) in ctl {
        cases.push(json!({"id": format!("ctl_{id}"), "kind": "control_bearer", "headers": h, "server": {"now": n}}));
    }
}

pub fn misc_cases(cases: &mut Vec<Value>) {
    let times = [
        r#""2026-01-01T00:00:00Z""#,
        r#""2026-01-01T00:00:00.123456789123Z""#,
        r#""2026-01-01T01:00:00+01:00""#,
        r#""2026-01-01T00:00:00-23:59""#,
        r#""2026-01-01T00:00:00\u005a""#,
        "null",
        "123",
        r#""0001-01-01T00:00:00Z""#,
        r#""0001-01-01T01:00:00+01:00""#,
        r#""0000-01-01T00:00:00+01:00""#,
        r#""9999-12-31T23:59:59-01:00""#,
        r#""2023-02-29T00:00:00Z""#,
        r#""2024-02-29T00:00:00Z""#,
        r#""1970-01-01T0:00:00Z""#,
        r#""1970-01-01T00:00:00,5Z""#,
        r#""1970-01-01T00:00:00+24:00""#,
        r#""1970-01-01t00:00:00Z""#,
        r#""1970-01-01T00:00:00.Z""#,
        r#""1970-01-01T00:00:60Z""#,
        r#""x""#,
        r#""""#,
        "{}",
        r#""1600-01-01T00:00:00Z""#,
    ];
    for (k, t) in times.iter().enumerate() {
        cases.push(
            json!({"id": format!("time_{k}"), "kind": "time", "raw": t, "server": {"now": NOW}}),
        );
    }
    cases.push(json!({"id": "floats", "kind": "float", "server": {"now": NOW}, "floats": [
        0.0, -0.0, 1.0, 0.1, 1e21, 1e20, 999999999999999999999.0, 1e-6, 1e-7, 123456789.125, 33554432.0, 5e-324,
        1.7976931348623157e308, 2.5e-10, -1.5e-9, 8192.0, 1e100, 1e15 + 0.25, 1e15 + 0.75, 0.3,
        2.675, 2f64.powi(53) + 2.0, 1.0000000000000002, 4.35, 0.000001, 123456789012345680000.0
    ]}));
    let trust = json!({"now": NOW, "trust": ["10.0.0.0/8", "2001:db8::/32"], "trustCF": false});
    let trust_cf = json!({"now": NOW, "trust": ["10.0.0.0/8"], "trustCF": true});
    let src: Vec<(&str, Value, &str, Value)> = vec![
        (
            "v4",
            json!({"now": NOW}),
            "1.2.3.4:5",
            json!([["X-Forwarded-For", "9.9.9.9"]]),
        ),
        (
            "v6",
            json!({"now": NOW}),
            "[2001:db8:1:2:3:4:5:6]:5",
            json!([]),
        ),
        (
            "mapped",
            json!({"now": NOW}),
            "[::ffff:1.2.3.4]:5",
            json!([]),
        ),
        (
            "xff",
            trust.clone(),
            "10.0.0.1:1",
            json!([
                ["X-Forwarded-For", "6.6.6.6, 7.7.7.7"],
                ["X-Forwarded-For", "10.1.1.1"]
            ]),
        ),
        (
            "xff_all_trusted",
            trust.clone(),
            "10.0.0.1:1",
            json!([["X-Forwarded-For", "10.2.2.2, junk, 10.3.3.3"]]),
        ),
        (
            "xff_v6",
            trust.clone(),
            "[2001:db8::1]:1",
            json!([["X-Forwarded-For", "2001:db9:a:b:c::1"]]),
        ),
        (
            "xff_zone",
            trust.clone(),
            "10.0.0.1:1",
            json!([["X-Forwarded-For", "fe80::1%eth0"]]),
        ),
        (
            "xff_mapped",
            trust.clone(),
            "10.0.0.1:1",
            json!([["X-Forwarded-For", "::ffff:10.9.9.9, ::ffff:8.8.4.4"]]),
        ),
        (
            "xff_leading_zero",
            trust.clone(),
            "10.0.0.1:1",
            json!([["X-Forwarded-For", "01.2.3.4"]]),
        ),
        ("xff_none", trust.clone(), "10.0.0.1:1", json!([])),
        (
            "cf",
            trust_cf.clone(),
            "10.0.0.1:1",
            json!([
                ["CF-Connecting-IP", " 8.8.8.8 "],
                ["X-Forwarded-For", "7.7.7.7"]
            ]),
        ),
        (
            "cf_bad",
            trust_cf.clone(),
            "10.0.0.1:1",
            json!([["CF-Connecting-IP", "nope"], ["X-Forwarded-For", "7.7.7.7"]]),
        ),
        (
            "cf_untrusted_peer",
            trust_cf,
            "11.0.0.1:1",
            json!([["CF-Connecting-IP", "8.8.8.8"]]),
        ),
    ];
    for (id, server, remote, h) in src {
        cases.push(json!({"id": format!("src_{id}"), "kind": "source_key", "server": server, "remote": remote, "headers": h}));
    }
    let sp: Vec<(&str, Value, &str)> = vec![
        (
            "both",
            json!([["Sec-WebSocket-Protocol", "pen-v2, pen-ticket.abc"]]),
            "",
        ),
        (
            "dup",
            json!([
                ["Sec-WebSocket-Protocol", "pen-ticket.a"],
                ["Sec-WebSocket-Protocol", "pen-v2,pen-ticket.b"]
            ]),
            "",
        ),
        (
            "empty_ticket",
            json!([["Sec-WebSocket-Protocol", "pen-ticket."]]),
            "",
        ),
        (
            "long_ticket",
            json!([[
                "Sec-WebSocket-Protocol",
                format!("pen-ticket.{}", "x".repeat(257))
            ]]),
            "",
        ),
        (
            "blank_parts",
            json!([["Sec-WebSocket-Protocol", " , ,pen-v2"]]),
            "channel=control",
        ),
        ("query_token", json!([]), "Token=x"),
        ("query_dotted_i", json!([]), "T%C4%B0CKET=1"),
        ("query_bad_escape", json!([]), "token=%zz&a=1"),
        ("query_semicolon", json!([]), "a=1;token=2"),
        ("query_plus", json!([]), "+access_token+=1"),
        ("query_over_limit", json!([]), "token=x&&&&LIMIT"),
        ("query_at_limit", json!([]), "token=x&&&LIMIT"),
    ];
    for (id, h, q) in sp {
        let q = q
            .replace("&&&&LIMIT", &"&".repeat(10_000))
            .replace("&&&LIMIT", &"&".repeat(9_999));
        cases.push(json!({"id": format!("sp_{id}"), "kind": "subproto", "headers": h, "query": q, "server": {"now": NOW}}));
    }
}
