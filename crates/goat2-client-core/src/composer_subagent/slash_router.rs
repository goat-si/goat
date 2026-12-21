//! R-20D (Part 2): Unicode/Hangul composer search scoring, typed `/slash` menu builder,
//! and typed `/slash` send-intercept router.

use std::collections::HashSet;

use super::composer_triggers::{
    ComposerSlashActionKind, ComposerSlashContext, ComposerSlashMenuItem, ComposerSlashRoute,
    ComposerSurface, SlashSkillInput,
};

// ============================================================================
// Scoring (Unicode fold + Hangul choseong + exact/prefix/boundary/acronym/fuzzy)
// ============================================================================

const HANGUL_CHOSEONG: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];

fn is_hangul_choseong_char(ch: char) -> bool {
    HANGUL_CHOSEONG.contains(&ch)
}

fn is_hangul_choseong_query(token: &str) -> bool {
    let mut has_any = false;
    for ch in token.chars() {
        if ch.is_whitespace() {
            continue;
        }
        has_any = true;
        if !is_hangul_choseong_char(ch) {
            return false;
        }
    }
    has_any
}

fn extract_hangul_choseong(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        if (0xAC00..=0xD7A3).contains(&code) {
            let idx = ((code - 0xAC00) / 588) as usize;
            out.push(HANGUL_CHOSEONG[idx]);
        } else {
            out.push(ch);
        }
    }
    out
}

fn fold_ascii_diacritic(ch: char) -> Option<char> {
    let folded = match ch {
        'À'..='Å' | 'à'..='å' => 'a',
        'Ç' | 'ç' => 'c',
        'È'..='Ë' | 'è'..='ë' => 'e',
        'Ì'..='Ï' | 'ì'..='ï' => 'i',
        'Ñ' | 'ñ' => 'n',
        'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' => 'o',
        'Ù'..='Ü' | 'ù'..='ü' => 'u',
        'Ý' | 'ý' | 'ÿ' => 'y',
        _ => return None,
    };
    Some(folded)
}

fn fold_search_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let cp = ch as u32;
        if (0x0300..=0x036F).contains(&cp) {
            continue;
        }
        if let Some(a) = fold_ascii_diacritic(ch) {
            out.push(a);
        } else {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

fn normalize_query(raw: &str, strip_leading_slashes: bool) -> String {
    let mut s = raw.trim();
    if strip_leading_slashes {
        s = s.trim_start_matches('/');
    }
    let folded = fold_search_text(s);
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_acronym(raw: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for ch in raw.chars() {
        let is_sep = ch.is_whitespace()
            || matches!(
                ch,
                '-' | '_' | '.' | '/' | '\\' | ':' | '(' | ')' | '[' | ']'
            );
        if is_sep {
            prev = Some(ch);
            continue;
        }
        let is_start = match prev {
            None => true,
            Some(p) => {
                p.is_whitespace()
                    || matches!(
                        p,
                        '-' | '_' | '.' | '/' | '\\' | ':' | '(' | ')' | '[' | ']'
                    )
                    || (ch.is_ascii_uppercase() && p.is_ascii_lowercase())
            }
        };
        if is_start && let Some(first) = fold_search_text(&ch.to_string()).chars().next() {
            out.push(first);
        }
        prev = Some(ch);
    }
    out
}

fn subsequence_gap(value: &str, token: &str) -> Option<usize> {
    let mut skipped = 0usize;
    let mut token_chars = token.chars();
    let mut wanted = token_chars.next()?;
    for ch in value.chars() {
        if ch == wanted {
            match token_chars.next() {
                Some(next) => wanted = next,
                None => return Some(skipped),
            }
        } else {
            skipped += 1;
        }
    }
    None
}

fn score_single_field_token(raw_value: &str, token: &str) -> Option<f64> {
    if raw_value.is_empty() || token.is_empty() {
        return None;
    }
    if is_hangul_choseong_query(token) {
        let compact_q: String = token.chars().filter(|c| !c.is_whitespace()).collect();
        let choseong: String = extract_hangul_choseong(raw_value)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if choseong == compact_q {
            return Some(0.92);
        }
        if choseong.starts_with(&compact_q) {
            return Some(0.84);
        }
        if choseong.contains(&compact_q) {
            return Some(0.72);
        }
        return None;
    }
    let folded = fold_search_text(raw_value);
    if folded.is_empty() {
        return None;
    }
    if folded == token {
        return Some(1.0);
    }
    if folded.starts_with(token) {
        return Some(0.92);
    }
    let mut best: Option<f64> = None;
    if let Some(pos) = folded.find(token) {
        let at_boundary = pos == 0
            || folded[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| matches!(c, ' ' | '-' | '_' | '/' | '.' | ':' | '\\'));
        best = Some(if at_boundary { 0.82 } else { 0.62 });
    } else if let Some(skipped) = subsequence_gap(&folded, token) {
        best = Some((0.5 - (skipped as f64) * 0.005).max(0.25));
    }
    let acronym = extract_acronym(raw_value);
    if acronym.chars().count() >= 2 && acronym.starts_with(token) {
        best = Some(best.map_or(0.78, |b| b.max(0.78)));
    }
    best
}

/// Scores a composer search query against primary text, optional aliases, and optional description
/// (returns `0.0..=1.0`, higher is better; `None` when unmatched).
pub fn score_composer_text(
    raw_query: &str,
    primary: &str,
    aliases: &[String],
    description: Option<&str>,
    description_weight: f64,
) -> Option<f64> {
    let normalized = normalize_query(raw_query, false);
    if normalized.is_empty() {
        return Some(0.5);
    }
    let score_token = |token: &str| -> Option<f64> {
        let mut best = score_single_field_token(primary, token);
        for alias in aliases {
            if let Some(s) = score_single_field_token(alias, token) {
                let weighted = s * 0.96;
                best = Some(best.map_or(weighted, |b| b.max(weighted)));
            }
        }
        if let Some(desc) = description
            && !desc.is_empty()
            && description_weight > 0.0
            && let Some(s) = score_single_field_token(desc, token)
        {
            let weighted = s * description_weight;
            best = Some(best.map_or(weighted, |b| b.max(weighted)));
        }
        best
    };

    let tokens: Vec<&str> = normalized.split(' ').filter(|t| !t.is_empty()).collect();
    if tokens.len() <= 1 {
        return score_token(&normalized);
    }
    let phrase = score_token(&normalized);
    let mut sum = 0.0;
    for t in &tokens {
        sum += score_token(t)?;
    }
    let avg = (sum / (tokens.len() as f64)) * 0.94;
    Some(phrase.map_or(avg, |p| p.max(avg)))
}

// ============================================================================
// Typed `/slash` Menu Builder & Send-Intercept Router
// ============================================================================

const BOT_CHAT_CODING_ONLY_COMMANDS: &[&str] = &[
    "plan",
    "default",
    "fork",
    "side",
    "btw",
    "status",
    "compact",
    "usage-limits",
];

fn push_cmd(
    out: &mut Vec<ComposerSlashMenuItem>,
    seen: &mut HashSet<String>,
    name: &str,
    description: &str,
    action: ComposerSlashActionKind,
    insert_text: Option<String>,
    is_provider_command: bool,
) {
    let key = name.trim().to_ascii_lowercase();
    if key.is_empty() || !seen.insert(key.clone()) {
        return;
    }
    let id_prefix = if is_provider_command { "pcmd" } else { "cmd" };
    out.push(ComposerSlashMenuItem {
        id: format!("{id_prefix}:{name}"),
        section: "Commands".to_owned(),
        name: name.to_owned(),
        label: format!("/{name}"),
        description: description.to_owned(),
        action,
        insert_text,
        is_provider_command,
    });
}

/// Builds the canonical ranked `/` menu combining GOAT built-ins, provider-supplied
/// `slashCommands`, and `/skill:<name>` items (with surface gating for `SideChat` and `BotChat`).
pub fn build_slash_command_menu(
    query: &str,
    ctx: &ComposerSlashContext,
) -> Vec<ComposerSlashMenuItem> {
    let norm_query = normalize_query(query, true);
    let mut commands: Vec<ComposerSlashMenuItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if ctx.surface == ComposerSurface::BotChat {
        if ctx.offers_clear && ctx.at_message_start {
            push_cmd(
                &mut commands,
                &mut seen,
                "clear",
                "Clear context and start a fresh session",
                ComposerSlashActionKind::Clear,
                None,
                false,
            );
        }
        if ctx.can_open_model {
            push_cmd(
                &mut commands,
                &mut seen,
                "model",
                "Switch the bot's model",
                ComposerSlashActionKind::OpenModelPicker,
                None,
                false,
            );
        }
        if ctx.at_message_start {
            let skill_names: HashSet<String> = ctx
                .skills
                .iter()
                .map(|s| s.name.trim().to_ascii_lowercase())
                .collect();
            for pcmd in &ctx.provider_commands {
                let trimmed = pcmd.name.trim().trim_start_matches('/');
                let lower = trimmed.to_ascii_lowercase();
                if BOT_CHAT_CODING_ONLY_COMMANDS.contains(&lower.as_str())
                    || skill_names.contains(&lower)
                {
                    continue;
                }
                push_cmd(
                    &mut commands,
                    &mut seen,
                    trimmed,
                    &pcmd.description,
                    ComposerSlashActionKind::InsertText,
                    Some(format!("/{trimmed}")),
                    true,
                );
            }
        }
    } else {
        if ctx.can_open_model {
            push_cmd(
                &mut commands,
                &mut seen,
                "model",
                "Switch model",
                ComposerSlashActionKind::OpenModelPicker,
                None,
                false,
            );
        }
        if ctx.can_open_status {
            push_cmd(
                &mut commands,
                &mut seen,
                "status",
                "Show session status",
                ComposerSlashActionKind::OpenStatus,
                None,
                false,
            );
        }
        let offers_board = ctx.has_thread && ctx.offers_board;
        if offers_board {
            push_cmd(
                &mut commands,
                &mut seen,
                "board",
                "Open the board",
                ComposerSlashActionKind::OpenBoard,
                None,
                false,
            );
        }
        if ctx.allow_interaction_mode && ctx.provider_offers_plan {
            push_cmd(
                &mut commands,
                &mut seen,
                "plan",
                "Switch to plan mode",
                ComposerSlashActionKind::SetPlanMode,
                None,
                false,
            );
            push_cmd(
                &mut commands,
                &mut seen,
                "default",
                "Switch to default mode",
                ComposerSlashActionKind::SetDefaultMode,
                None,
                false,
            );
        }
        let in_side_chat = ctx.surface == ComposerSurface::SideChat;
        let offers_side_chat = ctx.has_thread && ctx.offers_side_chat && !in_side_chat;
        let offers_fork = ctx.has_thread && ctx.offers_fork && !in_side_chat;
        let offers_clear = ctx.has_thread && ctx.offers_clear && !in_side_chat;
        if ctx.at_message_start {
            if offers_side_chat {
                push_cmd(
                    &mut commands,
                    &mut seen,
                    "side",
                    "Ask a side question",
                    ComposerSlashActionKind::InsertText,
                    Some("/side".to_owned()),
                    false,
                );
                push_cmd(
                    &mut commands,
                    &mut seen,
                    "btw",
                    "Same as /side",
                    ComposerSlashActionKind::InsertText,
                    Some("/btw".to_owned()),
                    false,
                );
            }
            if offers_fork {
                push_cmd(
                    &mut commands,
                    &mut seen,
                    "fork",
                    "Fork this thread",
                    ComposerSlashActionKind::Fork,
                    None,
                    false,
                );
            }
            if offers_clear {
                push_cmd(
                    &mut commands,
                    &mut seen,
                    "clear",
                    "Clear context and start a fresh session",
                    ComposerSlashActionKind::Clear,
                    None,
                    false,
                );
            }
            if ctx.offers_usage_limits && ctx.has_thread {
                push_cmd(
                    &mut commands,
                    &mut seen,
                    "usage-limits",
                    "Show provider usage and limits",
                    ComposerSlashActionKind::OpenUsageLimits,
                    None,
                    false,
                );
            }

            let skill_names: HashSet<String> = ctx
                .skills
                .iter()
                .map(|s| s.name.trim().to_ascii_lowercase())
                .collect();
            let is_codex = ctx
                .provider_driver
                .as_deref()
                .is_some_and(|d| d.trim().eq_ignore_ascii_case("codex"));
            for pcmd in &ctx.provider_commands {
                let trimmed = pcmd.name.trim().trim_start_matches('/');
                let lower = trimmed.to_ascii_lowercase();
                if in_side_chat && matches!(lower.as_str(), "clear" | "fork" | "side" | "btw") {
                    continue;
                }
                if lower == "compact" && !ctx.has_compactable_conversation {
                    continue;
                }
                if lower == "fork" && (ctx.reserves_fork || offers_fork) {
                    continue;
                }
                if lower == "clear" && offers_clear {
                    continue;
                }
                if lower == "board" && offers_board {
                    continue;
                }
                if lower == "usage-limits" && ctx.offers_usage_limits && !ctx.has_thread {
                    continue;
                }
                if lower == "feedback" && !ctx.has_thread && is_codex {
                    continue;
                }
                if skill_names.contains(&lower) {
                    continue;
                }
                push_cmd(
                    &mut commands,
                    &mut seen,
                    trimmed,
                    &pcmd.description,
                    ComposerSlashActionKind::InsertText,
                    Some(format!("/{trimmed}")),
                    true,
                );
            }
        }
    }

    // Filter and rank commands.
    let matched_commands: Vec<ComposerSlashMenuItem> = if norm_query.is_empty() {
        commands
    } else {
        let desc_weight =
            if ctx.surface != ComposerSurface::BotChat && norm_query.chars().count() >= 2 {
                0.45
            } else {
                0.0
            };
        let mut scored: Vec<(f64, usize, ComposerSlashMenuItem)> = commands
            .into_iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let score = score_composer_text(
                    &norm_query,
                    &item.name,
                    &[],
                    Some(&item.description),
                    desc_weight,
                )?;
                Some((score, idx, item))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.name.cmp(&b.2.name))
        });
        scored.into_iter().map(|(_, _, item)| item).collect()
    };

    // Append `/skill:<name>` items (inserts `$<name>`).
    let mut deduped_skills: Vec<&SlashSkillInput> = Vec::new();
    let mut seen_skills: HashSet<String> = HashSet::new();
    for skill in &ctx.skills {
        let key = skill.name.trim().to_ascii_lowercase();
        if !key.is_empty() && seen_skills.insert(key) {
            deduped_skills.push(skill);
        }
    }

    let to_skill_item = |skill: &SlashSkillInput| -> ComposerSlashMenuItem {
        let name = skill.name.trim();
        ComposerSlashMenuItem {
            id: format!("skill:{name}"),
            section: "Skills".to_owned(),
            name: name.to_owned(),
            label: if ctx.surface == ComposerSurface::BotChat {
                format!("${name}")
            } else {
                format!("/skill:{name}")
            },
            description: skill.description.clone(),
            action: ComposerSlashActionKind::InsertSkill,
            insert_text: Some(format!("${name}")),
            is_provider_command: false,
        }
    };

    if ctx.surface == ComposerSurface::BotChat {
        if norm_query.is_empty() {
            return matched_commands;
        }
        let mut scored_skills: Vec<(f64, usize, ComposerSlashMenuItem)> = deduped_skills
            .iter()
            .enumerate()
            .filter_map(|(idx, skill)| {
                let primary = skill
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(skill.name.as_str());
                let mut aliases = skill.aliases.clone();
                if primary != skill.name {
                    aliases.push(skill.name.clone());
                }
                let score = score_composer_text(&norm_query, primary, &aliases, None, 0.0)?;
                Some((score, idx, to_skill_item(skill)))
            })
            .collect();
        scored_skills.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut out = matched_commands;
        out.extend(scored_skills.into_iter().map(|(_, _, item)| item));
        return out;
    }

    let skill_query = if norm_query == "skill" {
        ""
    } else if let Some(rest) = norm_query.strip_prefix("skill:") {
        rest.trim()
    } else {
        norm_query.as_str()
    };

    let matched_skills: Vec<ComposerSlashMenuItem> = if skill_query.is_empty() {
        deduped_skills.iter().map(|s| to_skill_item(s)).collect()
    } else {
        let mut scored: Vec<(f64, ComposerSlashMenuItem)> = deduped_skills
            .iter()
            .filter_map(|skill| {
                let primary = skill
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(skill.name.as_str());
                let mut aliases = skill.aliases.clone();
                if primary != skill.name {
                    aliases.push(skill.name.clone());
                }
                if let Some(stripped) = skill.name.strip_prefix("goat:") {
                    aliases.push(stripped.to_owned());
                }
                let score = score_composer_text(
                    skill_query,
                    primary,
                    &aliases,
                    Some(&skill.description),
                    0.45,
                )?;
                Some((score, to_skill_item(skill)))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        scored.into_iter().map(|(_, item)| item).collect()
    };

    let mut out = matched_commands;
    let mut pushed_ids: HashSet<String> = HashSet::new();
    for item in matched_skills {
        pushed_ids.insert(item.id.clone());
        out.push(item);
    }

    // Typing a prefix of `"skill"` (e.g. `/sk`) surfaces all skills (RN `use-composer-command-menu.ts:729-737`).
    if !norm_query.is_empty()
        && norm_query != "skill"
        && !norm_query.starts_with("skill:")
        && "skill".starts_with(&norm_query)
    {
        for skill in deduped_skills {
            let item = to_skill_item(skill);
            if pushed_ids.insert(item.id.clone()) {
                out.push(item);
            }
        }
    }

    out
}

/// Routes submitted composer text through the canonical typed `/slash` intercept router before
/// dispatching to the host (fixes Android W5-P0-8 `/side`/`/btw` leak & side-chat command leak).
pub fn route_submitted_slash_command(
    raw_text: &str,
    ctx: &ComposerSlashContext,
) -> ComposerSlashRoute {
    let trimmed = raw_text.trim();
    if !trimmed.starts_with('/') {
        return ComposerSlashRoute::PassThrough {
            text: raw_text.to_owned(),
        };
    }

    let first_end = trimmed
        .find(|c: char| c.is_whitespace())
        .unwrap_or(trimmed.len());
    let head = &trimmed[1..first_end];
    let rest = trimmed[first_end..].trim();

    // Reject path-like tokens (`/usr/bin`, `//comment`) except `/skill:<name>`.
    if head.is_empty() || head.contains('/') || head.contains('\\') {
        return ComposerSlashRoute::PassThrough {
            text: raw_text.to_owned(),
        };
    }

    let lower = head.to_ascii_lowercase();

    // `/skill:<name> [rest]` -> rewrite to `$<name> [rest]`.
    if let Some(skill_name) = head
        .strip_prefix("skill:")
        .or_else(|| head.strip_prefix("SKILL:"))
        .or_else(|| lower.starts_with("skill:").then(|| &head["skill:".len()..]))
        && !skill_name.is_empty()
    {
        let rewritten = if rest.is_empty() {
            format!("${skill_name}")
        } else {
            format!("${skill_name} {rest}")
        };
        return ComposerSlashRoute::PassThrough { text: rewritten };
    }

    // Bot Chat intercepts only `/clear` and `/model` (everything else goes straight to the bot).
    if ctx.surface == ComposerSurface::BotChat {
        if lower == "clear" && rest.is_empty() && ctx.offers_clear {
            return ComposerSlashRoute::ClearSession;
        }
        if lower == "model" && ctx.can_open_model {
            return ComposerSlashRoute::OpenModelPicker {
                query: rest.to_owned(),
            };
        }
        if ctx.provider_commands.iter().any(|p| {
            let pname = p.name.trim().trim_start_matches('/').to_ascii_lowercase();
            pname == lower && !BOT_CHAT_CODING_ONLY_COMMANDS.contains(&pname.as_str())
        }) {
            return ComposerSlashRoute::ProviderCommand {
                name: lower,
                args: rest.to_owned(),
                raw_text: trimmed.to_owned(),
            };
        }
        return ComposerSlashRoute::PassThrough {
            text: raw_text.to_owned(),
        };
    }

    let in_side_chat = ctx.surface == ComposerSurface::SideChat;

    // `/side` and `/btw` (only when allowed, on an existing thread, and NOT already in a Side Chat).
    if (lower == "side" || lower == "btw")
        && ctx.has_thread
        && ctx.offers_side_chat
        && !in_side_chat
    {
        return ComposerSlashRoute::OpenSideChat {
            prompt: rest.to_owned(),
        };
    }

    if lower == "model" && ctx.can_open_model {
        return ComposerSlashRoute::OpenModelPicker {
            query: rest.to_owned(),
        };
    }

    if rest.is_empty() {
        match lower.as_str() {
            "clear" if ctx.has_thread && ctx.offers_clear && !in_side_chat => {
                return ComposerSlashRoute::ClearSession;
            }
            "fork" if ctx.has_thread && (ctx.offers_fork || ctx.reserves_fork) && !in_side_chat => {
                return ComposerSlashRoute::ForkThread;
            }
            "status" if ctx.can_open_status => return ComposerSlashRoute::OpenStatus,
            "board" if ctx.has_thread && ctx.offers_board => return ComposerSlashRoute::OpenBoard,
            "plan" if ctx.allow_interaction_mode && ctx.provider_offers_plan => {
                return ComposerSlashRoute::SetPlanMode;
            }
            "default" if ctx.allow_interaction_mode && ctx.provider_offers_plan => {
                return ComposerSlashRoute::SetDefaultMode;
            }
            "usage-limits" if ctx.offers_usage_limits && ctx.has_thread => {
                return ComposerSlashRoute::OpenUsageLimits;
            }
            _ => {}
        }
    }

    let is_codex = ctx
        .provider_driver
        .as_deref()
        .is_some_and(|d| d.trim().eq_ignore_ascii_case("codex"));
    let provider_blocked = (in_side_chat
        && matches!(lower.as_str(), "clear" | "fork" | "side" | "btw"))
        || (lower == "compact" && !ctx.has_compactable_conversation)
        || (lower == "fork" && (ctx.reserves_fork || (ctx.has_thread && ctx.offers_fork)))
        || (lower == "clear" && ctx.has_thread && ctx.offers_clear)
        || (lower == "board" && ctx.has_thread && ctx.offers_board)
        || (lower == "feedback" && !ctx.has_thread && is_codex)
        || (lower == "usage-limits" && ctx.offers_usage_limits && !ctx.has_thread);

    if !provider_blocked
        && ctx.provider_commands.iter().any(|p| {
            p.name
                .trim()
                .trim_start_matches('/')
                .eq_ignore_ascii_case(&lower)
        })
    {
        return ComposerSlashRoute::ProviderCommand {
            name: lower,
            args: rest.to_owned(),
            raw_text: trimmed.to_owned(),
        };
    }

    ComposerSlashRoute::PassThrough {
        text: raw_text.to_owned(),
    }
}
