//! Built-in GOAT 2 skills (`goat-discipline`, `goat-docs`, `screen-code`, `browser`,
//! `computer-use`, `code-mode`, `phone-use`), ported from GOAT v1
//! `packages/provider-core/src/server/builtinSkills/*` and
//! `apps/server/src/orchestration-v2/ScreenCodeSkillInstall.ts` @ `7514fe58d14` / `916b5ccc1b2`.
//!
//! Design invariants:
//! - Capability skills (`screen-code`, `browser`, `computer-use`) are active ONLY when their
//!   host capability is actually attached for the session AND they are not listed in
//!   `HostSettings.disabled_built_in_skills`.
//! - Named skills (`goat-discipline`, `goat-docs`) load on-demand when mentioned with `$` in a
//!   non-slash message AND not disabled.
//! - Built-in skill guides are materialized atomically under `<dataDir>/builtin-skills/<name>/`
//!   (never `<dataDir>/skills/`, which belongs to user-managed `GlobalSkills`).
//! - Every instruction section stays under Codex's 4,000-byte entry cap (tested).
//! - No currency-sigil skill token appears inside `GOAT_DISCIPLINE_SKILL` or `goat_docs_skill`
//!   so downstream adapters never misread skill text as a skill mention.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::BuiltInSkillName;
use goat2_contracts::ProviderCodeMode;
use goat2_engine_api::SessionSkills;

mod computer_use;
mod guides;

pub use self::computer_use::{
    HostOsProfile, computer_use_apps_reference_for_os, computer_use_platform_notes_for_os,
    computer_use_skill_md, computer_use_skill_md_for_os,
};
pub use self::guides::{
    ARTIFACTS_SKILL_MD, CODE_MODE_SKILL_MD, GOAT_DISCIPLINE_SKILL, SCREEN_CODE_SKILL_MD,
    artifacts_skill_md, browser_skill_md, goat_docs_skill,
};
pub use crate::skills::cloud_agents::{CLOUD_AGENTS_SKILL_MD, CLOUD_AGENTS_SKILL_SLUG};
pub use crate::skills::genui::{
    GENUI_SKILL_MD, GENUI_SKILL_SLUG, genui_skill_md, materialize_genui_skill,
};
pub use crate::skills::phone_use::{
    PHONE_USE_REFERENCE_MD, PHONE_USE_SKILL_MD, phone_use_skill_md, phone_use_skill_pointer,
};

/// Whether a built-in skill follows a host capability or loads on demand when named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltInSkillKind {
    /// Active when its host capability is attached for the session (and not disabled).
    Capability,
    /// Loaded on a turn whose message names it with `$` (and not disabled).
    Named,
}

impl BuiltInSkillKind {
    /// Wire name used by `skill.list`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capability => "capability",
            Self::Named => "named",
        }
    }
}

/// One built-in skill in [BUILT_IN_SKILL_REGISTRY].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInSkillEntry {
    /// Canonical kebab-case slug, the value stored in `HostSettings.disabled_built_in_skills`.
    pub slug: &'static str,
    /// The contracts enum variant; its serde name equals [Self::slug] (tested).
    pub skill: BuiltInSkillName,
    pub kind: BuiltInSkillKind,
    /// One-line description for `skill.list`.
    pub description: &'static str,
}

/// The single list of built-in skills GOAT 2 ships. Validation, scope inference, canonical names
/// and `skill.list` all read it, so every built-in skill can be turned off and on the same way.
pub const BUILT_IN_SKILL_REGISTRY: &[BuiltInSkillEntry] = &[
    BuiltInSkillEntry {
        slug: "computer-use",
        skill: BuiltInSkillName::ComputerUse,
        kind: BuiltInSkillKind::Capability,
        description: "Operate admitted desktop application windows.",
    },
    BuiltInSkillEntry {
        slug: "browser",
        skill: BuiltInSkillName::Browser,
        kind: BuiltInSkillKind::Capability,
        description: "Observe and automate browser tabs.",
    },
    BuiltInSkillEntry {
        slug: "screen-code",
        skill: BuiltInSkillName::ScreenCode,
        kind: BuiltInSkillKind::Capability,
        description: "Execute bounded JavaScript cells on screen targets.",
    },
    BuiltInSkillEntry {
        slug: "goat-discipline",
        skill: BuiltInSkillName::GoatDiscipline,
        kind: BuiltInSkillKind::Named,
        description: "Development workflow discipline guidance invoked on demand.",
    },
    BuiltInSkillEntry {
        slug: "goat-docs",
        skill: BuiltInSkillName::GoatDocs,
        kind: BuiltInSkillKind::Named,
        description: "Host documentation guidance invoked on demand.",
    },
    BuiltInSkillEntry {
        slug: "code-mode",
        skill: BuiltInSkillName::CodeMode,
        kind: BuiltInSkillKind::Capability,
        description: "Compose GOAT tool calls in one JavaScript cell (goat_run).",
    },
    BuiltInSkillEntry {
        slug: "phone-use",
        skill: BuiltInSkillName::PhoneUse,
        kind: BuiltInSkillKind::Capability,
        description: "Automate iPhone, iOS Simulator and Android screens with screen.phone().",
    },
    BuiltInSkillEntry {
        slug: "artifacts",
        skill: BuiltInSkillName::Artifacts,
        kind: BuiltInSkillKind::Capability,
        description: "Create and revise durable GOAT artifacts.",
    },
];

/// Additional named on-demand built-in skills outside the `BuiltInSkillName` wire enum.
/// Registered across `canonical_built_in_skill_name`, `is_registered_built_in_skill_name`,
/// `built_in_skill_names_for_display`, `list_unified`, `skill.list`, `skill.set_enabled`, and
/// turn resolution (`read_for_turn_with_policy`).
pub const EXTRA_NAMED_BUILT_IN_SKILLS: &[(&str, &str, &str)] = &[
    (
        GENUI_SKILL_SLUG,
        "GenUI Cards",
        "Built in. On a turn whose message names $genui, agents get GOAT's zero-egress interactive GenUI card authoring guide. Off keeps it out of turns.",
    ),
    (
        CLOUD_AGENTS_SKILL_SLUG,
        "Cloud Agents",
        "Built in. On a turn whose message names $cloud-agents, agents get GOAT's guide to Devin and Grok cloud sessions and their costs. Off keeps it out of turns.",
    ),
];

/// True when `name` matches an entry in [EXTRA_NAMED_BUILT_IN_SKILLS] (exact match).
pub fn is_extra_named_built_in_skill(name: &str) -> bool {
    EXTRA_NAMED_BUILT_IN_SKILLS
        .iter()
        .any(|(slug, _, _)| *slug == name)
}

/// The registry entry for `name` (surrounding whitespace ignored), if it is a built-in skill.
pub fn built_in_skill_entry(name: &str) -> Option<&'static BuiltInSkillEntry> {
    let name = name.trim();
    BUILT_IN_SKILL_REGISTRY.iter().find(|e| e.slug == name)
}

/// The canonical slug for `name` (surrounding whitespace ignored), if it is a built-in skill.
pub fn canonical_built_in_skill_name(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    built_in_skill_entry(trimmed).map(|e| e.slug).or_else(|| {
        EXTRA_NAMED_BUILT_IN_SKILLS
            .iter()
            .find(|(slug, _, _)| *slug == trimmed)
            .map(|(slug, _, _)| *slug)
    })
}

/// Every registered slug, comma separated, for error messages.
pub fn built_in_skill_names_for_display() -> String {
    BUILT_IN_SKILL_REGISTRY
        .iter()
        .map(|e| e.slug)
        .chain(EXTRA_NAMED_BUILT_IN_SKILLS.iter().map(|(slug, _, _)| *slug))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns true for every built-in skill slug in [BUILT_IN_SKILL_REGISTRY] or
/// [EXTRA_NAMED_BUILT_IN_SKILLS] (exact match).
pub fn is_registered_built_in_skill_name(name: &str) -> bool {
    BUILT_IN_SKILL_REGISTRY.iter().any(|e| e.slug == name) || is_extra_named_built_in_skill(name)
}

/// The provider Code Mode setting a session gets once the `code-mode` built-in skill is applied:
/// `Off` while it is in `disabled` (`HostSettings.disabled_built_in_skills`), else `setting`.
pub fn effective_code_mode(setting: ProviderCodeMode, disabled: &[String]) -> ProviderCodeMode {
    let slug = built_in_skill_str(BuiltInSkillName::CodeMode);
    if disabled.iter().any(|s| s == slug) {
        ProviderCodeMode::Off
    } else {
        setting
    }
}

/// True when [effective_code_mode] is `Off`: the provider setting or the `code-mode` skill.
pub fn code_mode_off(setting: ProviderCodeMode, disabled: &[String]) -> bool {
    effective_code_mode(setting, disabled) == ProviderCodeMode::Off
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Directory name under `<dataDir>` for host-materialized built-in skills.
pub const BUILTIN_SKILLS_DIR_NAME: &str = "builtin-skills";

/// Canonical kebab-case name of a [BuiltInSkillName].
pub fn built_in_skill_str(skill: BuiltInSkillName) -> &'static str {
    match skill {
        BuiltInSkillName::ComputerUse => "computer-use",
        BuiltInSkillName::Browser => "browser",
        BuiltInSkillName::ScreenCode => "screen-code",
        BuiltInSkillName::GoatDiscipline => "goat-discipline",
        BuiltInSkillName::GoatDocs => "goat-docs",
        BuiltInSkillName::CodeMode => "code-mode",
        BuiltInSkillName::PhoneUse => "phone-use",
        BuiltInSkillName::Artifacts => "artifacts",
    }
}

/// Parses a kebab-case built-in skill name (exact match against [BUILT_IN_SKILL_REGISTRY]).
pub fn parse_built_in_skill(name: &str) -> Option<BuiltInSkillName> {
    BUILT_IN_SKILL_REGISTRY
        .iter()
        .find(|e| e.slug == name)
        .map(|e| e.skill)
}

/// Named (on-demand) built-in skills that have no host hardware/runtime capability gate.
pub fn is_named_built_in_skill(skill: BuiltInSkillName) -> bool {
    matches!(
        skill,
        BuiltInSkillName::GoatDiscipline | BuiltInSkillName::GoatDocs
    )
}

/// Session capabilities controlling which capability-gated built-in skills may activate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuiltInSkillCapabilities {
    /// True when the engine driver/session grant allows `goat_screen_run` (`screen.run` listed).
    pub screen_capable: bool,
    /// True when `screen_capable` and browser tabs are ready (a desktop adapter attached to the
    /// relay or the headless browser helper ready).
    pub browser_available: bool,
    /// True when `screen_capable` and the desktop app CUA engine is available on this host.
    pub computer_use_available: bool,
    /// True when Universal Code Mode (`goat_run` / `code.run`) is exposed for this session.
    pub code_mode_available: bool,
    /// True when this host's default-on durable artifact store is open (`GOAT2_ARTIFACTS_STORE`, GOAT
    /// Artifacts P1-B), which lists the `artifact.*` tools.
    pub artifacts_available: bool,
}

/// Capability bits tracked per live engine session to detect mid-thread capability expansions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionCapabilityMask {
    /// `screen-code` capability active (`screen.run` listed and skill not disabled).
    pub screen_capable: bool,
    /// `browser` capability active (browser tabs ready through the desktop relay or the headless
    /// helper, skill not disabled, agent browser access allowed).
    pub browser_capable: bool,
    /// `computer-use` capability active (desktop app engine present, setting enabled, skill not disabled).
    pub computer_use_enabled: bool,
    /// `code-mode` capability active (`goat_run` listed for session and skill not disabled).
    pub code_mode_listed: bool,
    /// `phone-use` capability active (`screen-code` active, device support and agent device
    /// access on for the thread's project, skill not disabled).
    pub phone_use_enabled: bool,
}

impl SessionCapabilityMask {
    /// Returns `true` when any capability bit transitioned from `false` in `prev` to `true` in `self`.
    pub fn has_expansion_from(self, prev: Self) -> bool {
        (self.screen_capable && !prev.screen_capable)
            || (self.browser_capable && !prev.browser_capable)
            || (self.computer_use_enabled && !prev.computer_use_enabled)
            || (self.code_mode_listed && !prev.code_mode_listed)
            || (self.phone_use_enabled && !prev.phone_use_enabled)
    }

    /// Turns off each capability whose built-in skill `scope` (the owning bot's skill limits) does
    /// not allow, so a live settings change never brings a denied skill into a session (B-14).
    pub fn keep_to_scope(self, scope: &goat2_engine_api::SkillScope) -> Self {
        Self {
            screen_capable: self.screen_capable && scope.allows("screen-code"),
            browser_capable: self.browser_capable && scope.allows("browser"),
            computer_use_enabled: self.computer_use_enabled && scope.allows("computer-use"),
            code_mode_listed: self.code_mode_listed && scope.allows("code-mode"),
            phone_use_enabled: self.phone_use_enabled && scope.allows("phone-use"),
        }
    }
}

/// Resolves which capability-gated built-in skills are active for a session
/// (v1 `resolveBuiltInSkills` in `builtinSkills/registry.ts`).
pub fn resolve_capability_skills(
    caps: &BuiltInSkillCapabilities,
    disabled: &[String],
) -> Vec<BuiltInSkillName> {
    let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
    let mut active = Vec::new();
    if caps.computer_use_available && !disabled_set.contains("computer-use") {
        active.push(BuiltInSkillName::ComputerUse);
    }
    if caps.browser_available && !disabled_set.contains("browser") {
        active.push(BuiltInSkillName::Browser);
    }
    if caps.screen_capable && !disabled_set.contains("screen-code") {
        active.push(BuiltInSkillName::ScreenCode);
    }
    active
}

/// Resolves which named built-in skills (`goat-discipline`, `goat-docs`) are active for a turn
/// given the deduplicated `$skill` names mentioned in the authored message text.
pub fn resolve_named_built_in_skills(
    mentioned: &[String],
    disabled: &[String],
) -> Vec<BuiltInSkillName> {
    let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut active = Vec::new();
    for raw in mentioned {
        let Some(skill) = parse_built_in_skill(raw) else {
            continue;
        };
        if !is_named_built_in_skill(skill) {
            continue;
        }
        let slug = built_in_skill_str(skill);
        if !disabled_set.contains(slug) && seen.insert(skill) {
            active.push(skill);
        }
    }
    active
}

/// Embedded reference: `references/errors.md` (all `ScreenRunErrorCode` codes, receipts, read evidence).
pub const SCREEN_ERRORS_REFERENCE_MD: &str = include_str!("references/errors.md");

/// Embedded reference: `references/workflows.md` (screen workflows, batching, handles, cursor).
pub const SCREEN_WORKFLOWS_REFERENCE_MD: &str = include_str!("references/workflows.md");

/// Embedded reference: `references/sites.md` (`BrowserGuide` site notes and browser patterns).
pub const BROWSER_SITES_REFERENCE_MD: &str = include_str!("references/sites.md");

/// Embedded reference: `references/apps.md` (`ComputerUseGuide` per-app runtime notes & OS behavior).
pub const COMPUTER_USE_APPS_REFERENCE_MD: &str = include_str!("references/apps.md");

/// Embedded L3 playbook: multi-window macOS AppKit apps (KakaoTalk, Window menu, focus handoff).
pub const PLAYBOOK_MULTI_WINDOW_APPKIT_MD: &str =
    include_str!("references/playbooks/multi-window-appkit.md");

/// Embedded L3 playbook: Electron & embedded WebView apps (0-char readback, WebArea, click-focus).
pub const PLAYBOOK_ELECTRON_WEBVIEW_MD: &str =
    include_str!("references/playbooks/electron-webview.md");

/// Embedded L3 playbook: XPC sheets, Open/Save panels, and modal dialogs.
pub const PLAYBOOK_XPC_SHEETS_DIALOGS_MD: &str =
    include_str!("references/playbooks/xpc-sheets-dialogs.md");

/// Embedded L3 playbook: Large native accessibility trees (`depth`/`within`/`after`/`query`).
pub const PLAYBOOK_LARGE_NATIVE_TREES_MD: &str =
    include_str!("references/playbooks/large-native-trees.md");

/// Embedded L3 playbook: Chat & messaging apps (composer `{ id }`, no-auto-send, CJK/IME readback).
pub const PLAYBOOK_CHAT_MESSAGING_MD: &str = include_str!("references/playbooks/chat-messaging.md");

/// Canonical table of all L3 app-class playbooks materialized under `references/playbooks/`.
pub const CUA_PLAYBOOK_FILES: &[(&str, &str)] = &[
    (
        "references/playbooks/multi-window-appkit.md",
        PLAYBOOK_MULTI_WINDOW_APPKIT_MD,
    ),
    (
        "references/playbooks/electron-webview.md",
        PLAYBOOK_ELECTRON_WEBVIEW_MD,
    ),
    (
        "references/playbooks/xpc-sheets-dialogs.md",
        PLAYBOOK_XPC_SHEETS_DIALOGS_MD,
    ),
    (
        "references/playbooks/large-native-trees.md",
        PLAYBOOK_LARGE_NATIVE_TREES_MD,
    ),
    (
        "references/playbooks/chat-messaging.md",
        PLAYBOOK_CHAT_MESSAGING_MD,
    ),
];

/// Short resident pointer for `screen-code` (v1 `SCREEN_CODE_SKILL_CORE`, `screenCode.ts`).
/// Holds the unified 4-surface routing ladder and cell-batching rules once so `<browser>`,
/// `<computer_use>`, and `<phone_use>` do not repeat them.
pub const SCREEN_CODE_SKILL_CORE: &str = "<screen_code>\n\
shell/API (data, plumbing) > `screen.tab()` (web) > `screen.app()` (desktop) > `screen.phone()` (iOS/Android); never `screen.app()` on web. Phones, simulators, emulators: UI via `screen.phone()`; `adb`/`simctl` input only as a reported fallback. Run `goat_screen_run` cells; batch decided steps, observe at end.\n\
</screen_code>";

/// The phone sentence of [SCREEN_CODE_SKILL_CORE]: left out of a session's `<screen_code>` when its
/// `<phone_use>` core (which carries the whole phone routing rule) is resident too (SB-07).
pub const SCREEN_CODE_PHONE_RULE: &str = " Phones, simulators, emulators: UI via `screen.phone()`; `adb`/`simctl` input only as a reported fallback.";

/// Compact resident pointer for `phone-use` (Codex caps each resident block at 4,000 B).
/// Lives here so the prompt-budget ratchet (`scripts/lib/ratchets-prompt-budget.ts`) measures
/// it with the other resident skill cores; `phone_use.rs` re-exports it.
pub const PHONE_USE_SKILL_CORE: &str = "<phone_use>\n\
iPhone/iPad, iOS Simulator, Android emulator/device: drive all UI via `device.open` + `screen.phone()` in `goat_screen_run`, never raw `adb shell input/screencap/uiautomator` or `xcrun simctl io/ui`; those CLIs only for install, `adb reverse`, logcat, boot/shutdown, or a reported fallback after `screen.phone()` fails. `phone.claimControl()` (0 args) before input; `phone.type(target, text)` is target-first; re-observe after `taint_abort`; secrets only via `phone.fillSecret`.\n\
</phone_use>";

/// Compact resident pointer for Universal Code Mode (`goat_run`; < 400 bytes).
pub const CODE_MODE_SKILL_CORE: &str = "<code_mode>\n\
Default to `goat_run` for >=2 calls, `goat.parallel` (<=32 read-only) fan-outs, or read-filter-act (return compact JSON): `goat.call`, `goat.describe`, `goat.task`, `goat.store/load/delete`, `goat.notify`. Resume `needs_human` with `lineageId`.\n\
</code_mode>";

/// Formats `CODE_MODE_SKILL_CORE` and, when `skill_path` is a non-empty single-line path,
/// appends a compact home-compressed pointer to `code-mode/SKILL.md` (read on demand or error).
pub fn code_mode_skill_pointer(skill_path: Option<&Path>) -> String {
    let mut out = CODE_MODE_SKILL_CORE.to_owned();
    if let Some(path) = skill_path {
        let clean_path = crate::skills::compress_path_for_prompt(path);
        if !clean_path.is_empty() {
            out.push_str(&format!(
                " Guide: {clean_path} (read when needed or on error)."
            ));
        }
    }
    out
}

/// Compact browser core section for GOAT 2's live `goat_screen_run` browser API (< 4,000 bytes).
pub fn browser_skill_core(_listed: impl Fn(&str) -> bool) -> String {
    "<browser>\n\
Use `screen.tab()` in `goat_screen_run` for all page renders (local HTML, dev servers, responsive QA, screenshots). Launch Chrome/Chromium/Playwright/Puppeteer only on explicit request or required project tests. Repeat in child briefs. Never use temp HOME on macOS. `tab.read()`/`tab.observe()`. Secrets only via `tab.fillSecret`/`tab.fillLogin`.\n\
</browser>"
        .to_owned()
}

/// Compact OS-neutral resident L0 computer-use core (`<= 1,200 bytes`).
/// Prefer [computer_use_skill_core] / [computer_use_skill_core_for_current_os] for OS-tagged L0.
pub const COMPUTER_USE_SKILL_CORE: &str = "<computer_use>\n\
`screen.app()` (bg; web=`screen.tab()`). State app+purpose; bind `{bundleId,windowId}`; `observe()` before numeric refs (`observe({ query: {text|name|role|id} })`).\n\
- OS/guard stops (ask person): permission denied, user_in_control, excluded/private/secret surface, confirm/plan guard, Windows UAC/UIPI/Session 0, Wayland portal, lock screen.\n\
- Tier 2/unknown refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, unmapped): DO NOT STOP; follow RefusedResult `nextStep`/`playbook`, re-observe, adapt (click+type, setValue, menu/key, `app.bringToFront()`).\n\
- `verdict: \"unverifiable\"` is NEVER confirmation; verify via `observe()`/`waitFor()`.\n\
</computer_use>";

/// Renders the compact L0 `<computer_use>` core (`<= 1,200 bytes`, keeping composed Codex
/// instruction entries under 4,000 B across all OS profiles) tailored to `profile` (OS +
/// display-server context tag, modifier keys, 2-tier refusal pass-through rule, and readback
/// honesty).
pub fn computer_use_skill_core(profile: HostOsProfile) -> String {
    let (tag, os_ctx, tier1_os) = match profile {
        HostOsProfile::MacOs => ("macOS", "cmd/option", ""),
        HostOsProfile::Windows => ("Windows", "ctrl/alt; UIA", "UAC/UIPI/Session 0, "),
        HostOsProfile::LinuxX11 => ("Linux X11", "ctrl/alt; AT-SPI", ""),
        HostOsProfile::LinuxWayland => ("Linux Wayland", "ctrl/alt; AT-SPI", "Wayland portal, "),
    };
    format!(
        "<computer_use>\n\
[{tag}] `screen.app()` (bg; {os_ctx}; web=`screen.tab()`). State app+purpose; bind `{{bundleId,windowId}}`; `observe()` before numeric refs (`observe({{ query: {{text|name|role|id}} }})`).\n\
- OS/guard stops (ask person): permission denied, user_in_control, excluded/private/secret surface, confirm/plan guard, {tier1_os}lock screen.\n\
- Tier 2/unknown refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, unmapped): DO NOT STOP; follow RefusedResult `nextStep`/`playbook`, re-observe, adapt (click+type, setValue, menu/key, `app.bringToFront()`).\n\
- `verdict: \"unverifiable\"` is NEVER confirmation; verify via `observe()`/`waitFor()`.\n\
</computer_use>"
    )
}

/// Renders the L0 `<computer_use>` core for the current host OS and display server.
pub fn computer_use_skill_core_for_current_os() -> String {
    computer_use_skill_core(HostOsProfile::current())
}

/// Returns the rendered body for a named built-in skill (`goat-discipline`, `goat-docs`).
pub fn named_built_in_skill_body(
    skill: BuiltInSkillName,
    listed: impl Fn(&str) -> bool,
) -> Option<String> {
    match skill {
        BuiltInSkillName::GoatDiscipline => Some(GOAT_DISCIPLINE_SKILL.to_owned()),
        BuiltInSkillName::GoatDocs => Some(goat_docs_skill(listed)),
        BuiltInSkillName::ComputerUse
        | BuiltInSkillName::Browser
        | BuiltInSkillName::ScreenCode
        | BuiltInSkillName::CodeMode
        | BuiltInSkillName::PhoneUse
        | BuiltInSkillName::Artifacts => None,
    }
}

/// Returns the rendered body for any on-demand named built-in skill by kebab-case slug
/// (`goat-discipline`, `goat-docs`, `phone-use`, `genui`, `cloud-agents`).
pub fn named_built_in_skill_body_by_name(
    name: &str,
    listed: impl Fn(&str) -> bool,
) -> Option<String> {
    if name == "phone-use" {
        return Some(phone_use_skill_md());
    }
    if name == GENUI_SKILL_SLUG {
        return Some(genui_skill_md());
    }
    if name == CLOUD_AGENTS_SKILL_SLUG {
        return Some(CLOUD_AGENTS_SKILL_MD.to_owned());
    }
    let skill = parse_built_in_skill(name)?;
    if !is_named_built_in_skill(skill) {
        return None;
    }
    named_built_in_skill_body(skill, listed)
}

/// Atomically writes `content` to `<dir>/<relative>` only when missing or different.
pub(crate) fn install_file_if_changed(
    dir: &Path,
    relative: &str,
    content: &str,
) -> Option<PathBuf> {
    let target = dir.join(relative);
    if fs::read_to_string(&target).ok().as_deref() == Some(content) {
        return Some(target);
    }
    let parent = target.parent()?;
    fs::create_dir_all(parent).ok()?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{}.tmp-{}-{}",
        target.file_name()?.to_string_lossy(),
        std::process::id(),
        seq
    ));
    if fs::write(&tmp, content).is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    if fs::rename(&tmp, &target).is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    Some(target)
}

/// Single canonical materializer for shared skill references and L3 playbooks (zero drift across
/// `screen-code/`, `browser/`, `computer-use/`, `phone-use/`, and mid-session capability deltas).
fn materialize_skill_references(
    dir: &Path,
    profile: HostOsProfile,
    include_sites: bool,
    include_apps: bool,
    include_playbooks: bool,
    include_phone: bool,
) {
    let _ = install_file_if_changed(dir, "references/errors.md", SCREEN_ERRORS_REFERENCE_MD);
    let _ = install_file_if_changed(
        dir,
        "references/workflows.md",
        SCREEN_WORKFLOWS_REFERENCE_MD,
    );
    if include_sites {
        let _ = install_file_if_changed(dir, "references/sites.md", BROWSER_SITES_REFERENCE_MD);
    }
    if include_apps {
        let apps_md = computer_use_apps_reference_for_os(profile);
        let _ = install_file_if_changed(dir, "references/apps.md", &apps_md);
    }
    if include_playbooks {
        for &(rel, body) in CUA_PLAYBOOK_FILES {
            let _ = install_file_if_changed(dir, rel, body);
        }
    }
    if include_phone {
        let _ = install_file_if_changed(dir, "references/phone.md", PHONE_USE_REFERENCE_MD);
    }
}

/// Materializes active built-in capability skill files under `<dataDir>/builtin-skills/<name>/`
/// and constructs the session's [SessionSkills] with allowlisted `GOAT_*` runtime env flags.
///
/// Safe by construction:
/// - Write failures degrade gracefully (omit the file path, never fail session start).
/// - `runtime_env` is populated exclusively via [SessionSkills::set_safe_env].
pub fn build_session_skills(
    data_dir: &Path,
    caps: &BuiltInSkillCapabilities,
    disabled_built_in_skills: &[String],
    extra_skill_dirs: Vec<PathBuf>,
    listed: impl Fn(&str) -> bool,
) -> SessionSkills {
    let active = resolve_capability_skills(caps, disabled_built_in_skills);
    let disabled_set: HashSet<&str> = disabled_built_in_skills
        .iter()
        .map(String::as_str)
        .collect();
    let builtin_root = data_dir.join(BUILTIN_SKILLS_DIR_NAME);
    let os_profile = HostOsProfile::current();

    // B-14: drivers check a skill in this folder by its GOAT name (`goat:<folder>`).
    let goat_skills_dir = super::GlobalSkills::for_data_dir(data_dir)
        .dir()
        .to_path_buf();
    let mut out = SessionSkills {
        goat_skills_dir: Some(goat_skills_dir),
        ..Default::default()
    };
    let has_screen_code = active.contains(&BuiltInSkillName::ScreenCode);
    let has_browser = active.contains(&BuiltInSkillName::Browser);
    let has_cua = active.contains(&BuiltInSkillName::ComputerUse);
    let has_code_mode =
        caps.code_mode_available && listed("code.run") && !disabled_set.contains("code-mode");
    let has_phone_use =
        has_screen_code && listed("screen.run") && !disabled_set.contains("phone-use");
    let has_artifacts = caps.artifacts_available
        && listed("artifact.create")
        && !disabled_set.contains("artifacts");

    out.built_in_skills = active
        .iter()
        .map(|s| built_in_skill_str(*s).to_owned())
        .collect();
    if has_code_mode {
        out.built_in_skills.push("code-mode".to_owned());
    }
    if has_phone_use {
        out.built_in_skills.push("phone-use".to_owned());
    }
    if has_artifacts {
        out.built_in_skills.push("artifacts".to_owned());
    }

    if has_screen_code {
        let dir = builtin_root.join("screen-code");
        materialize_skill_references(&dir, os_profile, true, true, true, true);
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", SCREEN_CODE_SKILL_MD) {
            out.set_safe_env("GOAT_SCREEN_CODE_SKILL_PATH", path.to_string_lossy());
            out.screen_code_skill_path = Some(path);
        }
    }
    if has_phone_use {
        let dir = builtin_root.join("phone-use");
        materialize_skill_references(&dir, os_profile, false, false, false, true);
        out.phone_use_skill_path = install_file_if_changed(&dir, "SKILL.md", PHONE_USE_SKILL_MD);
    }
    if has_browser {
        let dir = builtin_root.join("browser");
        materialize_skill_references(&dir, os_profile, true, false, false, false);
        let md = browser_skill_md(&listed);
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", &md) {
            out.set_safe_env("GOAT_BROWSER_SKILL_PATH", path.to_string_lossy());
            out.browser_skill_path = Some(path);
        }
    }
    if has_cua {
        let dir = builtin_root.join("computer-use");
        materialize_skill_references(&dir, os_profile, false, true, true, false);
        let md = computer_use_skill_md_for_os(os_profile);
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", &md) {
            out.set_safe_env("GOAT_CUA_SKILL_PATH", path.to_string_lossy());
            out.computer_use_skill_path = Some(path);
        }
    }
    if has_artifacts {
        // Materialize Code-Mode-on and Code-Mode-off variants to separate non-colliding folders
        // under `builtin-skills/` so concurrent sessions with different Code Mode settings never
        // overwrite each other's guide.
        let dir = if has_code_mode {
            builtin_root.join("code-mode-variants").join("artifacts")
        } else {
            builtin_root.join("artifacts")
        };
        let md = artifacts_skill_md(has_code_mode);
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", &md) {
            out.set_safe_env("GOAT_ARTIFACTS_SKILL_PATH", path.to_string_lossy());
            out.artifacts_skill_path = Some(path);
        }
    }
    if has_code_mode {
        let dir = builtin_root.join("code-mode");
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", CODE_MODE_SKILL_MD) {
            out.set_safe_env("GOAT_CODE_MODE_SKILL_PATH", path.to_string_lossy());
            out.code_mode_skill_path = Some(path);
        }
    }

    // Explicit boolean capability flags (v1 mcpInjection.ts:373-374): always "on" or "off".
    out.set_safe_env(
        "GOAT_SCREEN_CODE_SKILL",
        if has_screen_code { "on" } else { "off" },
    );
    out.set_safe_env("GOAT_BROWSER_TOOLS", if has_browser { "on" } else { "off" });
    out.set_safe_env("GOAT_CUA_ENABLED", if has_cua { "on" } else { "off" });
    out.set_safe_env(
        "GOAT_CODE_MODE_SKILL",
        if has_code_mode { "on" } else { "off" },
    );

    // Collect ONLY active materialized built-in skill directories (never the parent
    // `<dataDir>/builtin-skills` root, which may hold skills materialized by earlier or
    // concurrent sessions that are disabled or unavailable here), followed by caller extra dirs.
    let mut seen_dirs = HashSet::new();
    let mut candidate_dirs = Vec::new();
    for skill_path in [
        out.code_mode_skill_path.as_deref(),
        out.computer_use_skill_path.as_deref(),
        out.browser_skill_path.as_deref(),
        out.screen_code_skill_path.as_deref(),
        out.phone_use_skill_path.as_deref(),
        out.artifacts_skill_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(dir) = skill_path.parent() {
            candidate_dirs.push(dir.to_path_buf());
        }
    }
    candidate_dirs.extend(extra_skill_dirs);
    for dir in candidate_dirs {
        if dir.is_dir() && seen_dirs.insert(dir.clone()) {
            out.skill_dirs.push(dir);
        }
    }

    out
}

/// Materializes any newly enabled built-in capability skills under `<data_dir>/builtin-skills/`
/// and returns a compact `<goat_capability_update>` turn-delta block when capabilities expand
/// from `prev` to `current`.
///
/// Returns `None` when capabilities are unchanged or shrink.
pub fn materialize_capability_delta(
    data_dir: &Path,
    prev: SessionCapabilityMask,
    current: SessionCapabilityMask,
    listed: impl Fn(&str) -> bool,
) -> Option<String> {
    let all = goat2_engine_api::SkillScope::All;
    materialize_capability_delta_in_scope(data_dir, prev, current, listed, &all)
}

/// [materialize_capability_delta] within a session's skill limits (B-14): the masks are kept to
/// `scope` first, and the shared `screen-code` section that browser and computer use bring along
/// is left out when `scope` denies it.
pub fn materialize_capability_delta_in_scope(
    data_dir: &Path,
    prev: SessionCapabilityMask,
    current: SessionCapabilityMask,
    listed: impl Fn(&str) -> bool,
    scope: &goat2_engine_api::SkillScope,
) -> Option<String> {
    let (prev, current) = (prev.keep_to_scope(scope), current.keep_to_scope(scope));
    let added_cua = current.computer_use_enabled && !prev.computer_use_enabled;
    let added_browser = current.browser_capable && !prev.browser_capable;
    let added_screen = current.screen_capable && !prev.screen_capable;
    let added_code_mode = current.code_mode_listed && !prev.code_mode_listed;
    let added_phone = current.phone_use_enabled && !prev.phone_use_enabled;

    if !(added_cua || added_browser || added_screen || added_code_mode || added_phone) {
        return None;
    }

    let builtin_root = data_dir.join(BUILTIN_SKILLS_DIR_NAME);
    let os_profile = HostOsProfile::current();

    let mut enabled_names: Vec<&'static str> = Vec::new();
    if added_cua {
        enabled_names.push("computer-use");
    }
    if added_browser {
        enabled_names.push("browser");
    }
    if added_screen {
        enabled_names.push("screen-code");
    }
    if added_code_mode {
        enabled_names.push("code-mode");
    }
    if added_phone {
        enabled_names.push("phone-use");
    }

    let mut sections: Vec<String> = vec![format!(
        "Newly enabled capabilities for this session: {}.",
        enabled_names.join(", ")
    )];

    if added_cua {
        let dir = builtin_root.join("computer-use");
        materialize_skill_references(&dir, os_profile, false, true, true, false);
        let md = computer_use_skill_md_for_os(os_profile);
        let mut section = computer_use_skill_core(os_profile);
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", &md) {
            let clean_path = crate::skills::compress_path_for_prompt(&path);
            if !clean_path.is_empty() {
                section.push_str(&format!(
                    " Guide: {clean_path} (read when needed or on error)."
                ));
            }
        }
        sections.push(section);
    }

    if added_browser {
        let dir = builtin_root.join("browser");
        materialize_skill_references(&dir, os_profile, true, false, false, false);
        let md = browser_skill_md(&listed);
        let mut section = browser_skill_core(&listed);
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", &md) {
            let clean_path = crate::skills::compress_path_for_prompt(&path);
            if !clean_path.is_empty() {
                section.push_str(&format!(
                    " Guide: {clean_path} (read when needed or on error)."
                ));
            }
        }
        sections.push(section);
    }

    if (added_cua || added_browser || added_screen) && scope.allows("screen-code") {
        let dir = builtin_root.join("screen-code");
        materialize_skill_references(&dir, os_profile, true, true, true, true);
        let mut section = SCREEN_CODE_SKILL_CORE.to_owned();
        if let Some(path) = install_file_if_changed(&dir, "SKILL.md", SCREEN_CODE_SKILL_MD) {
            let clean_path = crate::skills::compress_path_for_prompt(&path);
            if !clean_path.is_empty() {
                section.push_str(&format!(
                    " Guide: {clean_path} (read when needed or on error)."
                ));
            }
        }
        sections.push(section);
    }

    if added_phone {
        let dir = builtin_root.join("phone-use");
        materialize_skill_references(&dir, os_profile, false, false, false, true);
        let path = install_file_if_changed(&dir, "SKILL.md", PHONE_USE_SKILL_MD);
        sections.push(phone_use_skill_pointer(path.as_deref()));
    }

    if added_code_mode {
        let dir = builtin_root.join("code-mode");
        let path = install_file_if_changed(&dir, "SKILL.md", CODE_MODE_SKILL_MD);
        sections.push(code_mode_skill_pointer(path.as_deref()));
    }

    Some(format!(
        "<goat_capability_update>\n{}\n</goat_capability_update>",
        sections.join("\n\n")
    ))
}

#[cfg(test)]
#[path = "builtin/phone_contract_tests.rs"]
mod phone_contract_tests;

#[cfg(test)]
mod skill_claim_tests;
#[cfg(test)]
mod tests;
