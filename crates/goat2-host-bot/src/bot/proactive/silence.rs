//! The quieter of two machines' settings. A Hub move goes through here, so it cannot turn proactive
//! activity on, raise its level, unmute a source or add a channel on the machine the bot moves to.

#[cfg(test)]
use goat2_contracts::ProactiveSourcesSettings;
use goat2_contracts::{ProactiveBotSettings, ProactiveLevel, ProactiveSourceKind};

/// `ProactiveBotSettings::normalized` drops mutes past this many without saying so.
pub(super) const MAX_MUTES: usize = 200;

fn rank(level: &ProactiveLevel) -> u8 {
    match level {
        ProactiveLevel::Off => 0,
        ProactiveLevel::BriefingsOnly => 1,
        ProactiveLevel::Balanced => 2,
        ProactiveLevel::Proactive => 3,
    }
}

pub(super) fn add_mute(list: &mut Vec<String>, id: &str) -> Result<(), String> {
    if list.iter().any(|m| m == id) {
        return Ok(());
    }
    if list.len() >= MAX_MUTES {
        return Err(format!(
            "the mute list is full ({MAX_MUTES} entries); remove one first"
        ));
    }
    list.push(id.to_owned());
    Ok(())
}

/// Whether `after` does nothing that `before` did not. Every field is named, so a new setting does
/// not compile until someone decides which direction is quieter.
#[cfg(test)]
fn is_no_louder(before: &ProactiveBotSettings, after: &ProactiveBotSettings) -> bool {
    let ProactiveBotSettings {
        enabled,
        delivery_mode,
        proactivity_level,
        morning_briefing_enabled,
        morning_briefing_time,
        morning_briefing_weekdays,
        timezone,
        contextual_nudges_enabled,
        paused,
        paused_until_ms,
        sources,
        muted_repos,
        muted_channels,
        muted_projects,
        daily_token_budget,
        nudge_cooldown_minutes,
    } = after;
    let keeps = |old: &[String], new: &[String]| old.iter().all(|m| new.contains(m));
    *enabled <= before.enabled
        && rank(proactivity_level) <= rank(&before.proactivity_level)
        && *morning_briefing_enabled <= before.morning_briefing_enabled
        && *contextual_nudges_enabled <= before.contextual_nudges_enabled
        && *paused >= before.paused
        && *paused_until_ms >= before.paused_until_ms
        && keeps(&before.muted_repos, muted_repos)
        && keeps(&before.muted_channels, muted_channels)
        && keeps(&before.muted_projects, muted_projects)
        && *delivery_mode == before.delivery_mode
        && *morning_briefing_time == before.morning_briefing_time
        && *morning_briefing_weekdays == before.morning_briefing_weekdays
        && *timezone == before.timezone
        && no_new_reading(&before.sources, sources)
        && *daily_token_budget == before.daily_token_budget
        && *nudge_cooldown_minutes == before.nudge_cooldown_minutes
}

/// Whether `after` reads nothing that `before` did not, and forgets no removal or choice.
#[cfg(test)]
fn no_new_reading(before: &ProactiveSourcesSettings, after: &ProactiveSourcesSettings) -> bool {
    let ProactiveSourcesSettings {
        threads_enabled,
        github_enabled,
        slack_enabled,
        slack_channel_ids,
        discord_enabled,
        discord_channel_ids,
        channels,
        removed_channels,
        channels_chosen,
        watches,
    } = after;
    *threads_enabled <= before.threads_enabled
        && *github_enabled <= before.github_enabled
        && *slack_enabled <= before.slack_enabled
        && *discord_enabled <= before.discord_enabled
        && (slack_channel_ids.iter()).all(|id| before.slack_channel_ids.contains(id))
        && (discord_channel_ids.iter()).all(|id| before.discord_channel_ids.contains(id))
        && channels.iter().all(|c| before.channels.contains(c))
        && (before.removed_channels.iter()).all(|key| removed_channels.contains(key))
        && (before.channels_chosen.iter()).all(|source| channels_chosen.contains(source))
        && watches.iter().all(|rule| before.watches.contains(rule))
}

/// The quieter of two machines' settings, for a bot that moves here with a person's stop.
pub(crate) fn quieter_of(
    here: &ProactiveBotSettings,
    moved: &ProactiveBotSettings,
) -> ProactiveBotSettings {
    let mut next = here.clone();
    next.enabled &= moved.enabled;
    if rank(&moved.proactivity_level) < rank(&next.proactivity_level) {
        next.proactivity_level = moved.proactivity_level;
    }
    next.morning_briefing_enabled &= moved.morning_briefing_enabled;
    next.contextual_nudges_enabled &= moved.contextual_nudges_enabled;
    next.paused |= moved.paused;
    next.paused_until_ms = next.paused_until_ms.max(moved.paused_until_ms);
    // What was removed or chosen on the other machine counts here too.
    let sources = &mut next.sources;
    for source in ProactiveSourceKind::CHANNEL_SOURCES {
        let gone = |id: &String| {
            source
                .channel_key(id)
                .is_some_and(|key| moved.sources.removed_channels.contains(&key))
        };
        match source {
            ProactiveSourceKind::Discord => sources.discord_channel_ids.retain(|id| !gone(id)),
            _ => sources.slack_channel_ids.retain(|id| !gone(id)),
        }
        // "Stop reading Slack" holds here too. Off by default on a machine that never read it does not.
        if moved.sources.turned_off(source) {
            match source {
                ProactiveSourceKind::Discord => sources.discord_enabled = false,
                _ => sources.slack_enabled = false,
            }
        }
    }
    (sources.removed_channels).extend(moved.sources.removed_channels.iter().cloned());
    (sources.channels_chosen).extend(moved.sources.channels_chosen.iter().copied());
    sources.settle_channels();
    for (list, from) in [
        (&mut next.muted_repos, &moved.muted_repos),
        (&mut next.muted_channels, &moved.muted_channels),
        (&mut next.muted_projects, &moved.muted_projects),
    ] {
        for id in from {
            if add_mute(list, id).is_err() {
                // Not every mute fits, so the safe reading of "quieter" is off.
                next.enabled = false;
                break;
            }
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts() -> Vec<ProactiveBotSettings> {
        let mut all = Vec::new();
        for enabled in [true, false] {
            for level in [
                ProactiveLevel::Off,
                ProactiveLevel::BriefingsOnly,
                ProactiveLevel::Balanced,
                ProactiveLevel::Proactive,
            ] {
                for paused in [true, false] {
                    for until in [None, Some(500), Some(5_000)] {
                        for morning in [true, false] {
                            all.push(ProactiveBotSettings {
                                enabled,
                                proactivity_level: level,
                                paused,
                                paused_until_ms: until,
                                morning_briefing_enabled: morning,
                                contextual_nudges_enabled: morning,
                                muted_repos: vec!["acme/web".into()],
                                // Below the minimum: normalizing would raise it.
                                daily_token_budget: 10,
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }
        all
    }

    #[test]
    fn proactive_move_never_makes_any_setting_louder() {
        for before in starts() {
            for moved in starts() {
                let after = quieter_of(&before, &moved);
                assert!(is_no_louder(&before, &after));
                assert!(after.enabled <= moved.enabled && after.paused >= moved.paused);
            }
        }
    }

    #[test]
    fn proactive_louder_check_names_every_field() {
        let quiet = ProactiveBotSettings {
            enabled: false,
            proactivity_level: ProactiveLevel::Off,
            morning_briefing_enabled: false,
            contextual_nudges_enabled: false,
            paused: true,
            paused_until_ms: Some(9),
            muted_repos: vec!["a/b".into()],
            muted_channels: vec!["slack:C1".into()],
            muted_projects: vec!["p".into()],
            sources: ProactiveSourcesSettings {
                removed_channels: vec!["slack:C9".into()],
                channels_chosen: vec![ProactiveSourceKind::Slack],
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(is_no_louder(&quiet, &quiet));
        type Louder = fn(&mut ProactiveBotSettings);
        let louder: [Louder; 15] = [
            |s| s.enabled = true,
            |s| s.proactivity_level = ProactiveLevel::BriefingsOnly,
            |s| s.morning_briefing_enabled = true,
            |s| s.contextual_nudges_enabled = true,
            |s| s.paused = false,
            |s| s.paused_until_ms = Some(8),
            |s| s.paused_until_ms = None,
            |s| s.muted_repos.clear(),
            |s| s.muted_channels.clear(),
            |s| s.muted_projects.clear(),
            |s| s.sources.slack_enabled = true,
            |s| s.sources.slack_channel_ids.push("C2".into()),
            |s| s.sources.removed_channels.clear(),
            |s| s.sources.channels_chosen.clear(),
            |s| s.daily_token_budget += 1,
        ];
        for (n, change) in louder.iter().enumerate() {
            let mut after = quiet.clone();
            change(&mut after);
            assert!(!is_no_louder(&quiet, &after), "case {n}");
        }
    }

    /// A channel removed on one machine is not read again because the bot moved to another one.
    #[test]
    fn proactive_move_carries_removed_channels_and_choices() {
        let here = ProactiveBotSettings {
            sources: ProactiveSourcesSettings {
                slack_enabled: true,
                slack_channel_ids: vec!["C1".into(), "C2".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        let moved = ProactiveBotSettings {
            sources: ProactiveSourcesSettings {
                removed_channels: vec!["slack:C1".into(), "discord:7".into()],
                channels_chosen: vec![ProactiveSourceKind::Discord],
                // Listed there only: another machine's channels are not taken over.
                slack_channel_ids: vec!["C3".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        let after = quieter_of(&here, &moved);
        assert!(is_no_louder(&here, &after));
        assert_eq!(after.sources.slack_channel_ids, ["C2"]);
        assert_eq!(after.sources.removed_channels, ["slack:C1", "discord:7"]);
        assert_eq!(
            after.sources.channels_chosen,
            [ProactiveSourceKind::Discord]
        );
    }

    #[test]
    fn proactive_move_carries_a_source_that_was_turned_off() {
        let reads = ProactiveBotSettings {
            sources: ProactiveSourcesSettings {
                slack_enabled: true,
                slack_channel_ids: vec!["C1".into()],
                discord_enabled: true,
                discord_channel_ids: vec!["7".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        // "Stop reading Slack" on the other machine. Discord was never touched there.
        let mut moved = ProactiveBotSettings::default();
        moved.sources.note_turned_off(ProactiveSourceKind::Slack);
        let after = quieter_of(&reads, &moved);
        assert!(!after.sources.slack_enabled && after.sources.discord_enabled);
        assert_eq!(after.sources.slack_channel_ids, ["C1"]);
        // It holds on the way back as well.
        assert!(!quieter_of(&reads, &after).sources.slack_enabled);
    }

    #[test]
    fn proactive_move_there_and_back_keeps_reading() {
        let home = ProactiveBotSettings {
            sources: ProactiveSourcesSettings {
                slack_enabled: true,
                slack_channel_ids: vec!["C1".into()],
                channels_chosen: vec![ProactiveSourceKind::Slack],
                ..Default::default()
            },
            ..Default::default()
        };
        // The other machine never read Slack: its switch is off because that is the default.
        let away = quieter_of(&ProactiveBotSettings::default(), &home);
        assert_eq!(away.sources.channels_chosen, [ProactiveSourceKind::Slack]);
        assert_eq!(quieter_of(&home, &away), home);
    }

    #[test]
    fn proactive_move_with_more_mutes_than_fit_is_off() {
        let full = ProactiveBotSettings {
            muted_repos: (0..MAX_MUTES).map(|n| format!("a/r{n}")).collect(),
            ..Default::default()
        };
        let moved = ProactiveBotSettings {
            muted_repos: vec!["a/new".into()],
            ..Default::default()
        };
        assert!(!quieter_of(&full, &moved).enabled);
    }
}
