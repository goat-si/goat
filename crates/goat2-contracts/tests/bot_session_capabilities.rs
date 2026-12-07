use goat2_contracts::bot::BotSessionCapabilities;
use goat2_contracts::bot::{BotProfile, BotTrustOrigin};
use serde_json::json;

#[test]
fn legacy_isolated_profile_round_trips_without_new_fields() {
    let value = json!({
        "botId": "bot-member-1", "name": "Reviewer", "purpose": "Reviews changes",
        "face": { "shape": "circle", "color": "blue", "goat": false },
        "role": "member", "sessionThreadId": "thr-1",
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-5" },
        "excludeSharedMemory": true
    });
    let profile: BotProfile = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(profile.trust_origin, BotTrustOrigin::LocalOwner);
    assert_eq!(profile.capabilities, None);
    assert_eq!(serde_json::to_value(profile).unwrap(), value);
    let mut unknown = value;
    unknown["trustOrigin"] = json!("future_external_origin");
    let profile: BotProfile = serde_json::from_value(unknown).unwrap();
    assert_eq!(profile.trust_origin, BotTrustOrigin::Unknown);
}

fn caps(bits: u8) -> BotSessionCapabilities {
    BotSessionCapabilities {
        personal_memory: bits & 1 != 0,
        history: bits & 2 != 0,
        context_awareness: bits & 4 != 0,
        personal_skills: bits & 8 != 0,
        personal_vaults: bits & 16 != 0,
        chats: bits & 32 != 0,
    }
}

#[test]
fn intersection_is_a_monotonic_meet() {
    for a in 0..64 {
        for b in 0..64 {
            let (a, b) = (caps(a), caps(b));
            let intersection = a.intersect(b);
            assert!(intersection.is_subset_of(a));
            assert!(intersection.is_subset_of(b));
            assert_eq!(intersection, b.intersect(a));
            assert_eq!(a.intersect(a), a);
            assert_eq!(a.is_subset_of(b), intersection == a);
        }
    }
}

#[test]
fn thread_start_round_trips_requested_capability_ceiling() {
    let value = json!({"task":"work", "capabilities": {
        "personalMemory":false, "history":false, "contextAwareness":false,
        "personalSkills":false, "personalVaults":false, "chats":true
    }});
    let input: goat2_contracts::ThreadStartMcpInput =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        input.capabilities,
        Some(BotSessionCapabilities::INCOGNITO_CAPABILITIES)
    );
    let encoded = serde_json::to_value(input).unwrap();
    assert_eq!(encoded["capabilities"], value["capabilities"]);
    let invalid = json!({"task":"work", "capabilities":null});
    assert!(serde_json::from_value::<goat2_contracts::ThreadStartMcpInput>(invalid).is_err());
}
