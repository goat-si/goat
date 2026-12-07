use super::native_subagent_limit;
use goat2_contracts::ThreadKind;

/// v1 goatclaw maxLanes as nativeSubagentLimit (goatSessionConfig.ts:10-26 @ 916b5ccc1b2), as
/// v1 with goatclaw on: a person's thread its child budget, a worker v1's worker profile (3,
/// permissionProfiles.ts:43), a bot thread (v1 bot session 0) and an unknown kind none.
#[test]
fn the_limit_follows_v1s_profiles() {
    assert_eq!(native_subagent_limit(&ThreadKind::User, 4), 4);
    assert_eq!(native_subagent_limit(&ThreadKind::Worker, 4), 3);
    assert_eq!(native_subagent_limit(&ThreadKind::Bot, 4), 0);
    assert_eq!(
        native_subagent_limit(&ThreadKind::Unknown("team".into()), 4),
        0
    );
}
