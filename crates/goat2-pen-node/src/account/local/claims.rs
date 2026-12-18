//! What an entitlement JWT's claims say, read without verifying it and never logged: the timing and `relayAllowed`
//! claims (`decodeEntitlementTiming` and its judgements, `computeEntitlementRefreshDelay`) and the early-access tier
//! shown in `account.status` (`decodeEntitlementEarlyAccess`).
//!
//! Ports `pen/internal/daemon/entitlement_refresh.go:22-65, 118-124, 201-226` and `account.go:1223-1320`.
//!
//! Owner: lane P2-G (account), part `local`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use goat2_pen_proto::control::answers::AccountEarlyAccess;
use goat2_pen_proto::strictjson::Value;
use zeroize::Zeroizing;

use super::super::client::godec::{Dec, GoJson, unmarshal};
use super::wallsleep::wall_sub;

/// `base64.RawURLEncoding.DecodeString` (Go skips CR and LF and accepts non-zero trailing bits).
fn raw_url_decode(s: &str) -> Option<Vec<u8>> {
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::RequireNone),
    );
    let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    ENGINE.decode(clean).ok()
}

/// The JWT's payload bytes, or none (not three parts, bad base64, empty).
fn jwt_payload(raw: &str) -> Option<Zeroizing<Vec<u8>>> {
    let tok = raw.trim();
    let parts: Vec<&str> = tok.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    raw_url_decode(parts[1])
        .filter(|b| !b.is_empty())
        .map(Zeroizing::new)
}

/// `entitlementTiming`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntitlementTiming {
    pub iat_sec: i64,
    pub exp_sec: i64,
    pub relay_allowed: bool,
    pub has_relay_flag: bool,
    pub ok: bool,
}

#[derive(Default)]
struct TimingClaims {
    iat: i64,
    exp: i64,
    relay_allowed: Option<bool>,
}

impl GoJson for TimingClaims {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["iat", "exp", "relayAllowed"]);
        d.int(&f, "iat", "int64", &mut self.iat);
        d.int(&f, "exp", "int64", &mut self.exp);
        d.opt_bool(&f, "relayAllowed", &mut self.relay_allowed);
    }
}

/// `decodeEntitlementTiming`: the non-secret timing and `relayAllowed` claims of the JWT.
pub fn decode_entitlement_timing(raw_jwt: &str) -> EntitlementTiming {
    let Some(payload) = jwt_payload(raw_jwt) else {
        return EntitlementTiming::default();
    };
    let (claims, r) = unmarshal::<TimingClaims>(&payload);
    if r.is_err() {
        return EntitlementTiming::default();
    }
    EntitlementTiming {
        iat_sec: claims.iat,
        exp_sec: claims.exp,
        relay_allowed: claims.relay_allowed.unwrap_or(false),
        has_relay_flag: claims.relay_allowed.is_some(),
        ok: claims.exp > 0 || claims.relay_allowed.is_some(),
    }
}

/// `entitlementAllowsRelay`.
pub fn entitlement_allows_relay(raw_jwt: &str) -> bool {
    let t = decode_entitlement_timing(raw_jwt);
    t.ok && t.has_relay_flag && t.relay_allowed
}

/// `EntitlementRefusesRelay`: the claims turn relaying off (a token whose claims do not say is not judged).
pub fn entitlement_refuses_relay(raw_jwt: &str) -> bool {
    let t = decode_entitlement_timing(raw_jwt);
    t.has_relay_flag && !t.relay_allowed
}

#[derive(Default)]
struct EarlyClaims {
    tier: String,
    relay_allowed: Option<bool>,
    status: String,
    hosts_used: Option<i64>,
    max_hosts: i64,
    phones_used: Option<i64>,
    max_phones: i64,
    cap_bytes: u64,
    monthly_cap_bytes: u64,
}

impl GoJson for EarlyClaims {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "tier",
                "relayAllowed",
                "status",
                "hostsUsed",
                "maxHosts",
                "phonesUsed",
                "maxPhones",
                "capBytes",
                "monthlyCapBytes",
            ],
        );
        d.string(&f, "tier", &mut self.tier);
        d.opt_bool(&f, "relayAllowed", &mut self.relay_allowed);
        d.string(&f, "status", &mut self.status);
        d.opt_int(&f, "hostsUsed", &mut self.hosts_used);
        d.int(&f, "maxHosts", "int", &mut self.max_hosts);
        d.opt_int(&f, "phonesUsed", &mut self.phones_used);
        d.int(&f, "maxPhones", "int", &mut self.max_phones);
        d.uint(&f, "capBytes", &mut self.cap_bytes);
        d.uint(&f, "monthlyCapBytes", &mut self.monthly_cap_bytes);
    }
}

/// `strings.ToLower`: Unicode simple lower-casing, one rune for one rune.
pub(crate) fn go_to_lower(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\u{130}' {
                return 'i';
            }
            let mut low = c.to_lowercase();
            match (low.next(), low.next()) {
                (Some(l), None) => l,
                _ => c,
            }
        })
        .collect()
}

/// `decodeEntitlementEarlyAccess`: the tier and relay quota the JWT's claims carry, with the tier defaults; never the
/// token.
pub fn decode_entitlement_early_access(raw_jwt: &str) -> Option<AccountEarlyAccess> {
    if raw_jwt.trim().is_empty() {
        return None;
    }
    let payload = jwt_payload(raw_jwt)?;
    let (c, r) = unmarshal::<EarlyClaims>(&payload);
    r.ok()?;
    if c.tier.is_empty()
        && c.relay_allowed.is_none()
        && c.cap_bytes == 0
        && c.monthly_cap_bytes == 0
    {
        return None;
    }
    let mut tier = go_to_lower(c.tier.trim());
    let mut relay_allowed = match c.relay_allowed {
        Some(b) => b,
        None => tier != "waitlist",
    };
    if tier.is_empty() {
        tier = if relay_allowed { "free" } else { "waitlist" }.to_owned();
    }
    let mut status = c.status.trim().to_owned();
    if !relay_allowed || tier == "waitlist" {
        status = "waitlist".into();
        relay_allowed = false;
    } else if status.is_empty() || status == "early_access" || status == "earlyAccess" {
        status = "earlyAccess".into();
    }
    let (mut max_hosts, mut max_phones) = (c.max_hosts, c.max_phones);
    let mut cap = if c.monthly_cap_bytes == 0 {
        c.cap_bytes
    } else {
        c.monthly_cap_bytes
    };
    if relay_allowed {
        let (hosts, phones, bytes) = match tier.as_str() {
            "ultra" => (100, 0, 0),
            "pro" => (15, 5, 1_073_741_824_000),
            "free" => (3, 2, 214_748_364_800),
            _ => (0, 0, 0),
        };
        if max_hosts == 0 {
            max_hosts = hosts;
        }
        if max_phones == 0 {
            max_phones = phones;
        }
        if cap == 0 {
            cap = bytes;
        }
    }
    Some(AccountEarlyAccess {
        status,
        relay_allowed,
        tier,
        hosts_used: c.hosts_used,
        max_hosts,
        phones_used: c.phones_used,
        max_phones,
        allow_proxy: false,
        monthly_cap_bytes: cap,
    })
}

fn unix_secs(t: SystemTime) -> i128 {
    wall_sub(t, UNIX_EPOCH)
}

/// `computeEntitlementRefreshDelay`: how long until the refresh is due (`exp` minus a lead of
/// `min(default_lead, ttl/3)`), or that it is due now (no usable claims, relaying refused, or the time passed).
pub fn compute_entitlement_refresh_delay(
    now: SystemTime,
    tok: &str,
    default_lead: Duration,
) -> (Duration, bool) {
    let t = decode_entitlement_timing(tok);
    if !t.ok || (t.has_relay_flag && !t.relay_allowed) {
        return (Duration::ZERO, true);
    }
    if t.exp_sec <= 0 {
        return (Duration::ZERO, false);
    }
    const SEC: i128 = 1_000_000_000;
    let mut lead = default_lead.as_nanos() as i128;
    if t.iat_sec > 0 && t.exp_sec > t.iat_sec {
        let ttl = i128::from(t.exp_sec - t.iat_sec) * SEC;
        let third = ttl / 3;
        if third < lead {
            lead = third;
        }
    }
    let refresh_at = i128::from(t.exp_sec) * SEC - lead;
    let remaining = refresh_at - unix_secs(now);
    if remaining <= 0 {
        return (Duration::ZERO, true);
    }
    (
        Duration::from_nanos(u64::try_from(remaining).unwrap_or(u64::MAX)),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    fn jwt(claims: &str) -> String {
        format!(
            "eyJhbGciOiJFZERTQSJ9.{}.sig",
            URL_SAFE_NO_PAD.encode(claims)
        )
    }

    #[test]
    fn timing_and_relay_judgement() {
        let t = decode_entitlement_timing(&jwt(r#"{"iat":100,"exp":1900,"relayAllowed":true}"#));
        assert_eq!(
            (
                t.iat_sec,
                t.exp_sec,
                t.relay_allowed,
                t.has_relay_flag,
                t.ok
            ),
            (100, 1900, true, true, true)
        );
        assert!(entitlement_allows_relay(&jwt(r#"{"relayAllowed":true}"#)));
        assert!(!entitlement_allows_relay(&jwt(r#"{"exp":5}"#)));
        assert!(entitlement_refuses_relay(&jwt(r#"{"relayAllowed":false}"#)));
        assert!(!entitlement_refuses_relay(&jwt(r#"{"exp":5}"#)));
        assert!(!entitlement_refuses_relay("opaque"));
        // A type error anywhere drops every claim, as Go's Unmarshal error does.
        assert_eq!(
            decode_entitlement_timing(&jwt(r#"{"exp":"x","relayAllowed":false}"#)),
            EntitlementTiming::default()
        );
        assert_eq!(
            decode_entitlement_timing("a.b"),
            EntitlementTiming::default()
        );
        assert_eq!(
            decode_entitlement_timing("a.!!.c"),
            EntitlementTiming::default()
        );
    }

    /// The refresh delay table (entitlement_refresh.go:201-226).
    #[test]
    fn refresh_delay_table() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let lead = Duration::from_secs(300);
        let at = |s: u64| UNIX_EPOCH + Duration::from_secs(s);
        let _ = at;
        let cases: &[(&str, Duration, bool)] = &[
            // no claims: now
            (r#"{}"#, Duration::ZERO, true),
            // relaying refused: now
            (
                r#"{"relayAllowed":false,"exp":2000000}"#,
                Duration::ZERO,
                true,
            ),
            // relay allowed, no exp: wait for a poke
            (r#"{"relayAllowed":true}"#, Duration::ZERO, false),
            // 30 min token issued now: lead 5 min (a third would be 10 min)
            (
                r#"{"iat":1000000,"exp":1001800}"#,
                Duration::from_secs(1500),
                false,
            ),
            // 6 min token: lead is a third, 2 min
            (
                r#"{"iat":1000000,"exp":1000360}"#,
                Duration::from_secs(240),
                false,
            ),
            // no iat: the default lead
            (r#"{"exp":1000600}"#, Duration::from_secs(300), false),
            // inside the lead: now
            (r#"{"iat":999000,"exp":1000200}"#, Duration::ZERO, true),
            // expired: now
            (
                r#"{"exp":999999,"relayAllowed":true}"#,
                Duration::ZERO,
                true,
            ),
            // iat after exp: default lead
            (
                r#"{"iat":2000000,"exp":1000400}"#,
                Duration::from_secs(100),
                false,
            ),
        ];
        for (claims, delay, needs) in cases {
            assert_eq!(
                compute_entitlement_refresh_delay(now, &jwt(claims), lead),
                (*delay, *needs),
                "{claims}"
            );
        }
        assert_eq!(
            compute_entitlement_refresh_delay(now, "", lead),
            (Duration::ZERO, true)
        );
    }

    /// account_test.go:1016-1044.
    #[test]
    fn early_access_decodes_tiers_without_the_token() {
        let ea = decode_entitlement_early_access("eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoidWx0cmEiLCJyZWxheUFsbG93ZWQiOnRydWUsImNhcEJ5dGVzIjowLCJhbGxvd1Byb3h5Ijp0cnVlfQ.secret_sig_never_expose").unwrap();
        assert_eq!(
            (
                ea.tier.as_str(),
                ea.relay_allowed,
                ea.status.as_str(),
                ea.allow_proxy,
                ea.monthly_cap_bytes,
                ea.max_hosts
            ),
            ("ultra", true, "earlyAccess", false, 0, 100)
        );
        let pro = decode_entitlement_early_access(
            "eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoicHJvIiwicmVsYXlBbGxvd2VkIjp0cnVlfQ.sig",
        )
        .unwrap();
        assert_eq!(
            (pro.max_hosts, pro.max_phones, pro.monthly_cap_bytes),
            (15, 5, 1_073_741_824_000)
        );
        let free = decode_entitlement_early_access(
            "eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoiZnJlZSIsInJlbGF5QWxsb3dlZCI6dHJ1ZX0.sig",
        )
        .unwrap();
        assert_eq!(
            (free.max_hosts, free.max_phones, free.monthly_cap_bytes),
            (3, 2, 214_748_364_800)
        );
        let wl = decode_entitlement_early_access(
            "eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoid2FpdGxpc3QiLCJyZWxheUFsbG93ZWQiOmZhbHNlfQ.sig",
        )
        .unwrap();
        assert_eq!(
            (wl.status.as_str(), wl.tier.as_str(), wl.relay_allowed),
            ("waitlist", "waitlist", false)
        );
        let raw =
            String::from_utf8(goat2_pen_proto::control::goencode::marshal(&ea).unwrap()).unwrap();
        assert_eq!(
            raw,
            r#"{"status":"earlyAccess","relayAllowed":true,"tier":"ultra","maxHosts":100,"allowProxy":false}"#
        );
        assert!(decode_entitlement_early_access(&jwt(r#"{"exp":5}"#)).is_none());
        let counted = decode_entitlement_early_access(&jwt(
            r#"{"tier":" PRO ","hostsUsed":2,"monthlyCapBytes":7,"capBytes":9}"#,
        ))
        .unwrap();
        assert_eq!(
            (
                counted.tier.as_str(),
                counted.hosts_used,
                counted.monthly_cap_bytes
            ),
            ("pro", Some(2), 7)
        );
        let none_tier = decode_entitlement_early_access(&jwt(r#"{"capBytes":9}"#)).unwrap();
        assert_eq!(
            (none_tier.tier.as_str(), none_tier.status.as_str()),
            ("free", "earlyAccess")
        );
    }

    /// Go's answers (tests/p2g_local_oracle.json, written by the Go daemon through tests/p2g_local_oracle.rs).
    #[test]
    fn go_oracle_tables() {
        let f: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/p2g_local_oracle.json")).unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let delays = f["delays"].as_array().unwrap();
        assert!(delays.len() >= 14);
        for d in delays {
            let c = d["claims"].as_str().unwrap();
            let tok = if c == "<empty token>" {
                String::new()
            } else {
                jwt(c)
            };
            let (delay, needs) =
                compute_entitlement_refresh_delay(now, &tok, Duration::from_secs(300));
            assert_eq!(
                delay.as_nanos() as i64,
                d["delayNs"].as_i64().unwrap(),
                "{c}"
            );
            assert_eq!(needs, d["needsNow"].as_bool().unwrap(), "{c}");
        }
        let claims = f["claims"].as_array().unwrap();
        assert!(claims.len() >= 16);
        for x in claims {
            let c = x["claims"].as_str().unwrap();
            let t = decode_entitlement_timing(&jwt(c));
            assert_eq!(t.iat_sec, x["iat"].as_i64().unwrap(), "{c}");
            assert_eq!(t.exp_sec, x["exp"].as_i64().unwrap(), "{c}");
            assert_eq!(t.relay_allowed, x["relayAllowed"].as_bool().unwrap(), "{c}");
            assert_eq!(
                t.has_relay_flag,
                x["hasRelayFlag"].as_bool().unwrap(),
                "{c}"
            );
            assert_eq!(t.ok, x["ok"].as_bool().unwrap(), "{c}");
            assert_eq!(
                entitlement_allows_relay(&jwt(c)),
                x["allows"].as_bool().unwrap(),
                "{c}"
            );
            assert_eq!(
                entitlement_refuses_relay(&jwt(c)),
                x["refuses"].as_bool().unwrap(),
                "{c}"
            );
            let early = goat2_pen_proto::control::goencode::marshal(
                &decode_entitlement_early_access(&jwt(c)),
            )
            .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&early).unwrap(),
                x["early"],
                "{c}"
            );
        }
    }
}
