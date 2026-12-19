//! Session instruction composition (`runtime_info_text_with_paths`, `compose_session_instructions`)
//! and tests; the pure rule builders and context types live in `goat2_host_ports::core::instructions`.

use crate::skills::builtin::{
    PHONE_USE_SKILL_CORE, SCREEN_CODE_PHONE_RULE, SCREEN_CODE_SKILL_CORE, browser_skill_core,
    computer_use_skill_core_for_current_os,
};

#[path = "instructions_catalog.rs"]
mod catalog_index;
#[path = "instructions_framing.rs"]
mod framing;
pub use catalog_index::{mcp_catalog, mcp_catalog_with_options};
use framing::to_single_line;
pub use goat2_host_ports::core::instructions::*;

fn append_guide(out: &mut String, paths: &std::collections::HashMap<String, String>, key: &str) {
    if let Some(p) = paths.get(key).filter(|p| !p.is_empty()) {
        out.push_str(&format!(" Guide: {p} (when needed)."));
    }
}

fn runtime_info_text_with_paths(
    ctx: &SessionInstructionsContext,
    listed: impl Fn(&str) -> bool,
    skill_roots: &[(String, String)],
    compressed_paths: &std::collections::HashMap<String, String>,
) -> String {
    let harness = {
        let h = to_single_line(&ctx.harness);
        if h.is_empty() { "GOAT".to_owned() } else { h }
    };
    let model = to_single_line(ctx.model.as_deref().unwrap_or_default());
    let model_name = to_single_line(ctx.model_name.as_deref().unwrap_or_default());
    let effort = to_single_line(ctx.reasoning_effort.as_deref().unwrap_or_default());

    let model_label = if !model_name.is_empty() && model_name != model {
        format!("{model_name} (model slug: {model})")
    } else {
        model.clone()
    };
    let model_info = if !model.is_empty() && model != "auto" && model != "default" {
        format!(", as {model_label}")
    } else {
        String::new()
    };
    let effort_info = if !effort.is_empty() {
        format!(" with {effort} reasoning effort")
    } else {
        String::new()
    };

    let mut out = format!(
        "<runtime_info>You run in GOAT through the {harness} harness{model_info}{effort_info}; say so only if asked. Markdown can embed images and videos by absolute file path.</runtime_info>"
    );

    if harness.eq_ignore_ascii_case("Antigravity") {
        out.push_str(
            "\n\nNever use Antigravity's native `schedule` tool or leave native background tasks running at turn end: they hold the ACP turn open, blocking GOAT's queue and wakes; ",
        );
        out.push_str(if ctx.has_goat_tools && listed("schedule.create") {
            "use GOAT's `schedule.create` instead."
        } else {
            "finish or stop them before ending your turn."
        });
    }

    if !skill_roots.is_empty() {
        let roots = skill_roots
            .iter()
            .map(|(alias, root)| format!("{alias}={root}"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("\n\nSkill roots: {roots}."));
    }

    let screen_listed = ctx.has_goat_tools && listed("screen.run");
    if screen_listed && ctx.computer_use {
        out.push_str("\n\n");
        out.push_str(&computer_use_skill_core_for_current_os());
        append_guide(&mut out, compressed_paths, "computer-use");
    }
    if screen_listed && ctx.screen_code {
        out.push_str("\n\n");
        if ctx.phone_use {
            out.push_str(&SCREEN_CODE_SKILL_CORE.replacen(SCREEN_CODE_PHONE_RULE, "", 1));
        } else {
            out.push_str(SCREEN_CODE_SKILL_CORE);
        }
        append_guide(&mut out, compressed_paths, "screen-code");
    }
    if screen_listed && ctx.phone_use {
        out.push_str("\n\n");
        out.push_str(PHONE_USE_SKILL_CORE);
        append_guide(&mut out, compressed_paths, "phone-use");
    }
    out
}

/// Composes `append_system_prompt` for a GOAT 2 session (development, orchestration, pull
/// requests, active built-in skill cores with shared-root path compression, `<runtime_info>`,
/// optional `<final_confirm>`, worktree rules, and L1 `<goat_memory>`).
pub fn compose_session_instructions(
    ctx: &SessionInstructionsContext,
    listed: impl Fn(&str) -> bool,
) -> String {
    let mut active_paths: Vec<(&str, &std::path::Path)> = Vec::new();
    if ctx.has_goat_tools {
        let screen = listed("screen.run");
        for (on, name, path) in [
            (
                ctx.code_mode_listed && listed("code.run"),
                "code-mode",
                ctx.code_mode_skill_path.as_deref(),
            ),
            (
                ctx.browser && screen,
                "browser",
                ctx.browser_skill_path.as_deref(),
            ),
            (
                ctx.computer_use && screen,
                "computer-use",
                ctx.computer_use_skill_path.as_deref(),
            ),
            (
                ctx.screen_code && screen,
                "screen-code",
                ctx.screen_code_skill_path.as_deref(),
            ),
            (
                ctx.phone_use && screen,
                "phone-use",
                ctx.phone_use_skill_path.as_deref(),
            ),
            (
                ctx.artifacts && listed("artifact.create"),
                "artifacts",
                ctx.artifacts_skill_path.as_deref(),
            ),
        ] {
            if on && let Some(p) = path {
                active_paths.push((name, p));
            }
        }
    }
    let home = goat2_host_service::config::home_dir();
    let (skill_roots, compressed_entries) =
        crate::skills::compress_skill_file_paths(&active_paths, home.as_deref());
    let compressed_paths: std::collections::HashMap<String, String> =
        compressed_entries.into_iter().collect();

    let mut sections: Vec<String> = vec![DEVELOPMENT.to_owned()];
    if ctx.has_goat_tools {
        let mut orchestration =
            orchestration_for_session(&listed, ctx.native_subagents, ctx.is_bot);
        let include_screen = ctx.screen_code || ctx.browser || ctx.computer_use || ctx.phone_use;
        let cells = mcp_catalog_with_options(&listed, include_screen, ctx.code_mode_listed);
        for rule in cells.iter().chain(&ctx.channel_tools) {
            push_rule(&mut orchestration, rule);
        }
        sections.push(orchestration);
        if let Some(prs) = pull_requests(&listed) {
            sections.push(prs);
        }
        if ctx.artifacts
            && let Some(section) = artifacts_section(
                &listed,
                compressed_paths.get("artifacts").map(String::as_str),
            )
        {
            sections.push(section);
        }
        if ctx.code_mode_listed && listed("code.run") {
            let mut code_section = crate::skills::builtin::CODE_MODE_SKILL_CORE.to_owned();
            append_guide(&mut code_section, &compressed_paths, "code-mode");
            sections.push(code_section);
        }
        if ctx.browser && listed("screen.run") {
            let mut browser_section = browser_skill_core(&listed);
            append_guide(&mut browser_section, &compressed_paths, "browser");
            sections.push(browser_section);
        }
    } else if let Some(rule) = &ctx.channel_tools {
        sections.push(rule.clone());
    }
    sections.push(runtime_info_text_with_paths(
        ctx,
        &listed,
        &skill_roots,
        &compressed_paths,
    ));
    if ctx.final_confirm && !ctx.is_bot {
        sections.push(goat2_host_ports::bot::prompts::FINAL_CONFIRM_RULE.to_owned());
    }
    sections.extend(ctx.worktree_block.clone());
    if let Some(memory) = ctx.memory_block.as_deref().map(str::trim)
        && !memory.is_empty()
    {
        sections.push(memory.to_owned());
    }
    sections.join("\n\n")
}

#[cfg(test)]
#[path = "instructions_budget_tests.rs"]
mod prompt_budget;

#[cfg(test)]
#[path = "instructions_tests.rs"]
mod tests;
