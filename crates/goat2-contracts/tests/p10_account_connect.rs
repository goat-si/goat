//! Contract tests for account, entitlement, and connect wire types.

use goat2_contracts::codegen::schema_value;
use goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
use goat2_contracts::{
    AccountAuthStatus, AccountIdentity, AccountProvider, AccountState, ConnectActionResult,
    ConnectInvite, ConnectInviteStatus, ConnectJoinResult, ConnectLoginStart, ConnectRelayMode,
    ConnectRevokeResult, ConnectStatus, EntitlementSnapshot, EntitlementTier,
    MAX_ACCOUNT_IDENTITIES, OwnerProfile,
};
use serde_json::{Value, json};

fn sample_identity() -> AccountIdentity {
    AccountIdentity {
        provider: AccountProvider::Google,
        provider_sub: "google-sub-12345".into(),
        email: Some("owner@example.com".into()),
        display_name: Some("Alex Rivera".into()),
        verified: true,
        linked_at: Some("2026-12-01T10:00:00Z".into()),
    }
}

fn sample_profile() -> OwnerProfile {
    OwnerProfile {
        account_id: "acct_01JABC123".into(),
        display_name: "Alex Rivera".into(),
        email: Some("owner@example.com".into()),
        avatar_url: Some("https://cdn.example.com/avatar.png".into()),
        identities: vec![
            sample_identity(),
            AccountIdentity {
                provider: AccountProvider::Github,
                provider_sub: "gh-98765".into(),
                email: Some("alex@example.org".into()),
                display_name: Some("arivera".into()),
                verified: true,
                linked_at: Some("2026-12-01T10:05:00Z".into()),
            },
            AccountIdentity {
                provider: AccountProvider::Apple,
                provider_sub: "001234.abcdef.0123".into(),
                email: None,
                display_name: None,
                verified: true,
                linked_at: None,
            },
        ],
        created_at: Some("2026-11-01T08:00:00Z".into()),
        updated_at: Some("2026-12-01T10:05:00Z".into()),
    }
}

fn sample_entitlement() -> EntitlementSnapshot {
    EntitlementSnapshot {
        account_id: Some("acct_01JABC123".into()),
        tier: EntitlementTier::Pro,
        relay_allowed: true,
        monthly_cap_bytes: 50 * 1024 * 1024 * 1024,
        monthly_used_bytes: 1_234_567_890,
        month_utc: "2026-12".into(),
        control_rate_bps: 64 * 1024,
        control_burst_bytes: 256 * 1024,
        issued_at: Some("2026-12-01T00:00:00Z".into()),
        expires_at: Some("2026-12-08T00:00:00Z".into()),
        verified: true,
    }
}

fn sample_account_state() -> AccountState {
    AccountState {
        status: AccountAuthStatus::SignedIn,
        account_id: Some("acct_01JABC123".into()),
        profile: Some(sample_profile()),
        mesh_id: Some("mesh-01jabc".into()),
        login_url: Some("https://login.example.com".into()),
        bound_at: Some("2026-12-01T10:10:00Z".into()),
        entitlement: Some(sample_entitlement()),
        anonymous_mode: false,
    }
}

fn sample_invite() -> ConnectInvite {
    ConnectInvite {
        invite_id: "inv_01JXYZ9876".into(),
        mesh_id: Some("mesh-01jabc".into()),
        node_id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        code: "pen1:SECRET_INVITE_CODE_999".into(),
        uri: Some("goat2://connect/join?token=SECRET_INVITE_URI_999".into()),
        created_at: "2026-12-01T12:00:00Z".into(),
        expires_at: "2026-12-01T12:10:00Z".into(),
        single_use: true,
        status: ConnectInviteStatus::Active,
    }
}

fn sample_connect_status() -> ConnectStatus {
    ConnectStatus {
        host_running: true,
        pid: Some(4242),
        owner: Some("service".into()),
        version: Some("0.2.0".into()),
        ws_url: Some("ws://127.0.0.1:41234/ws".into()),
        data_dir: "/Users/test/.goat2".into(),
        reason: None,
        hint: "The token is in host.json (0600, readable only by this user).".into(),
        pen_node_id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        mesh_id: Some("mesh-01jabc".into()),
        relay_mode: ConnectRelayMode::DirectAndRelay,
        linked_machines: 3,
        paired_devices: 1,
        account: sample_account_state(),
    }
}

fn assert_valid_against_schema<T: schemars::JsonSchema>(value: &Value) {
    let schema = schema_value::<T>();
    let validator = jsonschema::validator_for(&schema).expect("valid schema");
    if let Err(err) = validator.validate(value) {
        panic!("schema validation failed: {err}\nvalue: {value}\nschema: {schema}");
    }
}

#[test]
fn round_trip_camel_case_wire_shapes_and_schema_validity() {
    let profile = sample_profile();
    let profile_json = serde_json::to_value(&profile).unwrap();
    assert_eq!(profile_json["accountId"], "acct_01JABC123");
    assert_eq!(profile_json["displayName"], "Alex Rivera");
    assert_eq!(profile_json["identities"][0]["provider"], "google");
    assert_eq!(profile_json["identities"][1]["provider"], "github");
    assert_eq!(profile_json["identities"][2]["provider"], "apple");
    assert_valid_against_schema::<OwnerProfile>(&profile_json);
    assert_eq!(
        serde_json::from_value::<OwnerProfile>(profile_json).unwrap(),
        profile
    );

    let entitlement = sample_entitlement();
    let entitlement_json = serde_json::to_value(&entitlement).unwrap();
    assert_eq!(entitlement_json["tier"], "pro");
    assert_eq!(entitlement_json["relayAllowed"], true);
    assert_eq!(entitlement_json["monthUtc"], "2026-12");
    assert_valid_against_schema::<EntitlementSnapshot>(&entitlement_json);
    assert_eq!(
        serde_json::from_value::<EntitlementSnapshot>(entitlement_json).unwrap(),
        entitlement
    );

    let account = sample_account_state();
    let account_json = serde_json::to_value(&account).unwrap();
    assert_eq!(account_json["status"], "signedIn");
    assert_eq!(account_json["anonymousMode"], false);
    assert_valid_against_schema::<AccountState>(&account_json);
    assert_eq!(
        serde_json::from_value::<AccountState>(account_json).unwrap(),
        account
    );

    let anon = AccountState::anonymous();
    let anon_json = serde_json::to_value(&anon).unwrap();
    assert_eq!(anon_json["status"], "anonymous");
    assert_eq!(anon_json["anonymousMode"], true);
    assert!(anon_json.get("accountId").is_none());
    assert_valid_against_schema::<AccountState>(&anon_json);
    assert_eq!(
        serde_json::from_value::<AccountState>(anon_json).unwrap(),
        anon
    );

    let invite = sample_invite();
    let invite_json = serde_json::to_value(&invite).unwrap();
    assert_eq!(invite_json["inviteId"], "inv_01JXYZ9876");
    assert_eq!(invite_json["singleUse"], true);
    assert_eq!(invite_json["status"], "active");
    assert_valid_against_schema::<ConnectInvite>(&invite_json);
    assert_eq!(
        serde_json::from_value::<ConnectInvite>(invite_json).unwrap(),
        invite
    );

    let status = sample_connect_status();
    let status_json = serde_json::to_value(&status).unwrap();
    assert_eq!(status_json["hostRunning"], true);
    assert_eq!(status_json["relayMode"], "directAndRelay");
    assert_eq!(status_json["linkedMachines"], 3);
    assert_eq!(status_json["pairedDevices"], 1);
    assert_valid_against_schema::<ConnectStatus>(&status_json);
    assert_eq!(
        serde_json::from_value::<ConnectStatus>(status_json).unwrap(),
        status
    );

    let join_res = ConnectJoinResult {
        joined: true,
        mesh_id: Some("mesh-01jabc".into()),
        node_id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        name: Some("Studio Mac".into()),
        member_count: 2,
    };
    let join_json = serde_json::to_value(&join_res).unwrap();
    assert_eq!(
        serde_json::from_value::<ConnectJoinResult>(join_json).unwrap(),
        join_res
    );

    let login_res = ConnectLoginStart {
        provider: AccountProvider::Github,
        login_url: "https://login.example.com".into(),
        verification_uri: Some("https://login.example.com/device".into()),
        user_code: Some("ABCD-1234".into()),
        expires_at: Some("2026-12-01T12:15:00Z".into()),
        account: anon,
    };
    let login_json = serde_json::to_value(&login_res).unwrap();
    assert_eq!(
        serde_json::from_value::<ConnectLoginStart>(login_json).unwrap(),
        login_res
    );

    let revoke_res = ConnectRevokeResult {
        target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        revoked: true,
        target_kind: "member".into(),
        message: "Revoked member".into(),
    };
    let revoke_json = serde_json::to_value(&revoke_res).unwrap();
    assert_eq!(
        serde_json::from_value::<ConnectRevokeResult>(revoke_json).unwrap(),
        revoke_res
    );

    let action_res = ConnectActionResult {
        action: "unbind".into(),
        ok: true,
        message: "Mesh unbound from account".into(),
        mesh_id: Some("mesh-01jabc".into()),
        target_id: None,
        account: None,
    };
    let action_json = serde_json::to_value(&action_res).unwrap();
    assert_eq!(
        serde_json::from_value::<ConnectActionResult>(action_json).unwrap(),
        action_res
    );
}

#[test]
fn rejects_unknown_fields_and_invalid_bounds_without_echoing_secrets() {
    // Unknown fields denied on every struct.
    let mut extra_profile = serde_json::to_value(sample_profile()).unwrap();
    extra_profile["unexpected"] = json!(true);
    assert!(serde_json::from_value::<OwnerProfile>(extra_profile).is_err());

    let mut extra_account = serde_json::to_value(sample_account_state()).unwrap();
    extra_account["extraField"] = json!("nope");
    assert!(serde_json::from_value::<AccountState>(extra_account).is_err());

    let mut extra_status = serde_json::to_value(sample_connect_status()).unwrap();
    extra_status["token"] = json!("should-never-exist");
    assert!(serde_json::from_value::<ConnectStatus>(extra_status).is_err());

    let mut extra_invite = serde_json::to_value(sample_invite()).unwrap();
    extra_invite["unknown"] = json!(1);
    assert!(serde_json::from_value::<ConnectInvite>(extra_invite).is_err());

    // Control characters and bad timestamps rejected without echoing values.
    let mut bad_invite = serde_json::to_value(sample_invite()).unwrap();
    bad_invite["code"] = json!("SECRET_CANARY_TOKEN with space");
    let err = serde_json::from_value::<ConnectInvite>(bad_invite)
        .unwrap_err()
        .to_string();
    assert!(
        !err.contains("SECRET_CANARY_TOKEN"),
        "error echoed secret: {err}"
    );

    let mut bad_name = serde_json::to_value(sample_profile()).unwrap();
    bad_name["displayName"] = json!("Alex\nINJECTED");
    let err = serde_json::from_value::<OwnerProfile>(bad_name)
        .unwrap_err()
        .to_string();
    assert!(
        !err.contains("INJECTED"),
        "error echoed rejected value: {err}"
    );

    let mut bad_ts = serde_json::to_value(sample_invite()).unwrap();
    bad_ts["expiresAt"] = json!("2026-13-40T99:99:99Z");
    assert!(serde_json::from_value::<ConnectInvite>(bad_ts).is_err());

    let mut bad_month = serde_json::to_value(sample_entitlement()).unwrap();
    bad_month["monthUtc"] = json!("2026-13");
    assert!(serde_json::from_value::<EntitlementSnapshot>(bad_month).is_err());

    let mut bad_url = serde_json::to_value(sample_profile()).unwrap();
    bad_url["avatarUrl"] = json!("javascript:alert(1)");
    assert!(serde_json::from_value::<OwnerProfile>(bad_url).is_err());

    let mut bad_ws = serde_json::to_value(sample_connect_status()).unwrap();
    bad_ws["wsUrl"] = json!("http://127.0.0.1:41234/ws");
    assert!(serde_json::from_value::<ConnectStatus>(bad_ws).is_err());

    // Safe u64 integer cap enforced in both directions on EntitlementSnapshot.
    let mut over_cap = sample_entitlement();
    over_cap.monthly_cap_bytes = MAX_SAFE_WIRE_INTEGER + 1;
    assert!(serde_json::to_value(&over_cap).is_err());

    let mut over_cap_json = serde_json::to_value(sample_entitlement()).unwrap();
    over_cap_json["monthlyUsedBytes"] = json!(MAX_SAFE_WIRE_INTEGER + 1);
    assert!(serde_json::from_value::<EntitlementSnapshot>(over_cap_json).is_err());

    // Oversized display name / too many identities rejected.
    let mut oversized_name = sample_profile();
    oversized_name.display_name = "a".repeat(129);
    assert!(serde_json::to_value(&oversized_name).is_err());

    let mut too_many = sample_profile();
    too_many.identities = vec![sample_identity(); MAX_ACCOUNT_IDENTITIES + 1];
    assert!(serde_json::to_value(&too_many).is_err());
}

#[test]
fn connect_invite_debug_redacts_secret_code_and_uri() {
    let invite = sample_invite();
    let debug = format!("{invite:?}");
    assert!(!debug.contains("SECRET_INVITE_CODE_999"), "{debug}");
    assert!(!debug.contains("SECRET_INVITE_URI_999"), "{debug}");
    assert!(debug.contains("<redacted>"), "{debug}");
}
