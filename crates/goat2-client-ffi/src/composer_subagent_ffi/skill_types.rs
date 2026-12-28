//! UniFFI exports of the skill menus and of what was picked in them.

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::composer_subagent as core;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMentionUsage {
    pub id: String,
    pub picked_at_ms: Vec<i64>,
}

impl From<FfiMentionUsage> for core::MentionUsage {
    fn from(v: FfiMentionUsage) -> Self {
        Self {
            id: v.id,
            picked_at_ms: v.picked_at_ms,
        }
    }
}

impl From<core::MentionUsage> for FfiMentionUsage {
    fn from(v: core::MentionUsage) -> Self {
        Self {
            id: v.id,
            picked_at_ms: v.picked_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSkillRankInput {
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub aliases: Vec<String>,
    pub path: String,
    pub scope: Option<String>,
    pub source: Option<String>,
    pub harness_id: Option<String>,
    pub also_in: Vec<String>,
    pub also_in_harnesses: Vec<String>,
    pub plugin_name: Option<String>,
    pub provider_driver: Option<String>,
    pub enabled: Option<bool>,
    pub user_invocable: Option<bool>,
}

impl From<FfiSkillRankInput> for core::SkillRankInput {
    fn from(v: FfiSkillRankInput) -> Self {
        Self {
            name: v.name,
            display_name: v.display_name,
            description: v.description,
            aliases: v.aliases,
            path: v.path,
            scope: v.scope,
            source: v.source,
            harness_id: v.harness_id,
            also_in: v.also_in,
            also_in_harnesses: v.also_in_harnesses,
            plugin_name: v.plugin_name,
            provider_driver: v.provider_driver,
            enabled: v.enabled,
            user_invocable: v.user_invocable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSkillRankContext {
    pub provider_driver: Option<String>,
    pub usage: Vec<FfiMentionUsage>,
    pub now_ms: i64,
}

impl From<FfiSkillRankContext> for core::SkillRankContext {
    fn from(v: FfiSkillRankContext) -> Self {
        Self {
            provider_driver: v.provider_driver,
            usage: v.usage.into_iter().map(Into::into).collect(),
            now_ms: v.now_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSkillZone {
    Available,
    Other,
}

impl From<core::SkillZone> for FfiSkillZone {
    fn from(v: core::SkillZone) -> Self {
        match v {
            core::SkillZone::Available => Self::Available,
            core::SkillZone::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSkillSourceKind {
    Workspace,
    Goat,
    Agents,
    Harness,
    BuiltIn,
}

impl From<core::SkillSourceKind> for FfiSkillSourceKind {
    fn from(v: core::SkillSourceKind) -> Self {
        match v {
            core::SkillSourceKind::Workspace => Self::Workspace,
            core::SkillSourceKind::Goat => Self::Goat,
            core::SkillSourceKind::Agents => Self::Agents,
            core::SkillSourceKind::Harness => Self::Harness,
            core::SkillSourceKind::BuiltIn => Self::BuiltIn,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiRankedSkill {
    pub index: u32,
    pub id: String,
    pub zone: FfiSkillZone,
    pub source: FfiSkillSourceKind,
    pub harness_id: Option<String>,
    pub badge: Option<String>,
    pub also_in_count: u32,
    pub score: f64,
}

impl From<core::RankedSkill> for FfiRankedSkill {
    fn from(v: core::RankedSkill) -> Self {
        Self {
            index: v.index,
            id: v.id,
            zone: v.zone.into(),
            source: v.source.into(),
            harness_id: v.harness_id,
            badge: v.badge,
            also_in_count: v.also_in_count,
            score: v.score,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct FfiSlashMenuRanking {
    pub commands: Vec<u32>,
    pub skills: Vec<FfiRankedSkill>,
}

impl From<core::SlashMenuRanking> for FfiSlashMenuRanking {
    fn from(v: core::SlashMenuRanking) -> Self {
        Self {
            commands: v.commands,
            skills: v.skills.into_iter().map(Into::into).collect(),
        }
    }
}

#[uniffi::export]
pub fn composer_rank_skill_menu(
    query: String,
    skills: Vec<FfiSkillRankInput>,
    context: FfiSkillRankContext,
) -> Vec<FfiRankedSkill> {
    catch_unwind(AssertUnwindSafe(|| {
        let skills: Vec<core::SkillRankInput> = skills.into_iter().map(Into::into).collect();
        core::rank_skill_menu(&query, &skills, &context.into())
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_rank_recent_mentions(usage: Vec<FfiMentionUsage>, now_ms: i64) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let usage: Vec<core::MentionUsage> = usage.into_iter().map(Into::into).collect();
        core::rank_recent_mentions(&usage, now_ms)
    }))
    .unwrap_or_default()
}

/// The picks to keep after one more. A failure keeps them as they were.
#[uniffi::export]
pub fn composer_record_mention_pick(
    usage: Vec<FfiMentionUsage>,
    id: String,
    now_ms: i64,
) -> Vec<FfiMentionUsage> {
    catch_unwind(AssertUnwindSafe(|| {
        let usage: Vec<core::MentionUsage> = usage.iter().cloned().map(Into::into).collect();
        core::record_mention_pick(&usage, &id, now_ms)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or(usage)
}
