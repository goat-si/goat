//! Built-ins install under `builtin-skills/`, separate from user-managed `skills/`.
//! Disabled skills never activate. Named mentions exclude slash commands.
//! Keep instruction entries within Codex's 4,000-byte cap and currency sigils out of named guides.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use goat2_contracts::BuiltInSkillName;
use goat2_contracts::ProviderCodeMode;
use goat2_engine_api::SessionSkills;

use super::skill_tree::{Installer, SkillFiles};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInSkillEntry {
    /// Canonical kebab-case slug, the value stored in `HostSettings.disabled_built_in_skills`.
    pub slug: &'static str,
    /// Serializes to [Self::slug].
    pub skill: BuiltInSkillName,
    pub kind: BuiltInSkillKind,
    /// One-line description for `skill.list`.
    pub description: &'static str,
}

/// Shared registry for listing, validation, scope checks and canonical names.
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

/// Named skills outside the wire enum still support listing, toggling and turn resolution.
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

/// Match an exact slug in either built-in registry.
pub fn is_registered_built_in_skill_name(name: &str) -> bool {
    BUILT_IN_SKILL_REGISTRY.iter().any(|e| e.slug == name) || is_extra_named_built_in_skill(name)
}

/// Disabling the Code Mode skill overrides the provider setting.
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

/// Directory name under `<dataDir>` for host-materialized built-in skills.
pub const BUILTIN_SKILLS_DIR_NAME: &str = "builtin-skills";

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuiltInSkillCapabilities {
    /// True when the engine driver/session grant allows `goat_screen_run` (`screen.run` listed).
    pub screen_capable: bool,
    /// Screen access with tabs ready through the desktop relay or headless helper.
    pub browser_available: bool,
    /// True when `screen_capable` and the desktop app CUA engine is available on this host.
    pub computer_use_available: bool,
    /// True when Universal Code Mode (`goat_run` / `code.run`) is exposed for this session.
    pub code_mode_available: bool,
    /// The artifact store is open and exposes `artifact.*` tools.
    pub artifacts_available: bool,
}

/// Capability bits tracked per live engine session to detect mid-thread capability expansions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionCapabilityMask {
    /// `screen-code` capability active (`screen.run` listed and skill not disabled).
    pub screen_capable: bool,
    /// Requires ready tabs, an enabled skill and agent browser access.
    pub browser_capable: bool,
    /// `computer-use` capability active (desktop app engine present, setting enabled, skill not disabled).
    pub computer_use_enabled: bool,
    /// `code-mode` capability active (`goat_run` listed for session and skill not disabled).
    pub code_mode_listed: bool,
    /// Requires screen access, device support, project permission and an enabled skill.
    pub phone_use_enabled: bool,
}

impl SessionCapabilityMask {
    pub fn has_expansion_from(self, prev: Self) -> bool {
        (self.screen_capable && !prev.screen_capable)
            || (self.browser_capable && !prev.browser_capable)
            || (self.computer_use_enabled && !prev.computer_use_enabled)
            || (self.code_mode_listed && !prev.code_mode_listed)
            || (self.phone_use_enabled && !prev.phone_use_enabled)
    }

    /// Reapply bot limits so live settings changes cannot enable denied skills.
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

/// Resolve enabled skills for the attached session capabilities.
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

/// Resolve enabled named skills from deduplicated mentions in authored text.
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

/// Shared routing and batching rules for all four surfaces.
pub const SCREEN_CODE_SKILL_CORE: &str = "<screen_code>\n\
shell/API (data, plumbing) > `screen.tab()` (web) > `screen.app()` (desktop) > `screen.phone()` (iOS/Android); web pages: `screen.tab()` first, a browser window by `screen.app()` if no tab can reach it. Phones, simulators, emulators: UI via `screen.phone()`; `adb`/`simctl` input only as a reported fallback. Run `goat_screen_run` cells; batch decided steps, observe at end.\n\
</screen_code>";

/// Omit this sentence when the resident phone core already supplies the rule.
pub const SCREEN_CODE_PHONE_RULE: &str = " Phones, simulators, emulators: UI via `screen.phone()`; `adb`/`simctl` input only as a reported fallback.";

/// Keep this core here so the prompt budget check measures it with the others.
pub const PHONE_USE_SKILL_CORE: &str = "<phone_use>\n\
iPhone/iPad, iOS Simulator, Android emulator/device: drive all UI via `device.open` + `screen.phone()` in `goat_screen_run`, never raw `adb shell input/screencap/uiautomator` or `xcrun simctl io/ui`; those CLIs only for install, `adb reverse`, logcat, boot/shutdown, or a reported fallback after `screen.phone()` fails. `phone.claimControl()` (0 args) before input; `phone.type(target, text)` is target-first; re-observe after `taint_abort`; secrets only via `phone.fillSecret`.\n\
</phone_use>";

/// Compact resident pointer for Universal Code Mode (`goat_run`; < 400 bytes).
pub const CODE_MODE_SKILL_CORE: &str = "<code_mode>\n\
Default to `goat_run` for >=2 calls, `goat.parallel` (<=32 read-only) fan-outs, or read-filter-act (return compact JSON): `goat.call`, `goat.describe`, `goat.task`, `goat.store/load/delete`, `goat.notify`. Resume `needs_human` with `lineageId`.\n\
</code_mode>";

/// Append a compressed guide path only if it fits on one nonempty line.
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
Use `screen.tab()` in `goat_screen_run` for all page renders (local HTML, dev servers, responsive QA, screenshots). Launch Chrome/Chromium/Playwright/Puppeteer only on explicit request or required project tests. Repeat in child briefs. Never use temp HOME on macOS. `tab.read()`/`tab.observe()`. Secrets only via `tab.fillSecret`/`tab.fillLogin`. The person's signed-in Chrome or Aside: `engine: \"chrome\"` or `\"aside\"` in `screen.openTab`.\n\
</browser>"
        .to_owned()
}

/// OS-neutral core. Prefer [computer_use_skill_core] for the OS tag.
pub const COMPUTER_USE_SKILL_CORE: &str = "<computer_use>\n\
`screen.app()` (bg; web=`screen.tab()`). State app+purpose; bind `{bundleId,windowId}`; `observe()` before numeric refs (`observe({ query: {text|name|role|id} })`).\n\
- OS/guard stops (ask person): permission denied, user_in_control, excluded/private/secret surface, confirm/plan guard, Windows UAC/UIPI/Session 0, Wayland portal, lock screen.\n\
- Tier 2/unknown refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, unmapped): DO NOT STOP; follow RefusedResult `nextStep`/`playbook`, re-observe, adapt (click+type, setValue, menu/key, `app.bringToFront()`).\n\
- `verdict: \"unverifiable\"` is NEVER confirmation; verify via `observe()`/`waitFor()`.\n\
</computer_use>";

/// Keep the OS-specific core within 1,200 bytes so composed entries fit Codex.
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

pub fn computer_use_skill_core_for_current_os() -> String {
    computer_use_skill_core(HostOsProfile::current())
}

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

/// Render an on-demand built-in by slug, including skills outside the wire enum.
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

/// Which shared references a skill comes with besides `errors.md` and `workflows.md`.
#[derive(Debug, Clone, Copy, Default)]
struct References {
    sites: bool,
    apps: bool,
    playbooks: bool,
    phone: bool,
}

/// Share one reference and playbook list across session startup and capability updates.
fn skill_with_references(
    guide: impl Into<Cow<'static, str>>,
    profile: HostOsProfile,
    with: References,
) -> SkillFiles {
    let mut files = SkillFiles::from([
        ("SKILL.md", guide.into()),
        ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD.into()),
        (
            "references/workflows.md",
            SCREEN_WORKFLOWS_REFERENCE_MD.into(),
        ),
    ]);
    if with.sites {
        files.insert("references/sites.md", BROWSER_SITES_REFERENCE_MD.into());
    }
    if with.apps {
        let apps_md = computer_use_apps_reference_for_os(profile);
        files.insert("references/apps.md", apps_md.into());
    }
    if with.playbooks {
        for &(rel, body) in CUA_PLAYBOOK_FILES {
            files.insert(rel, body.into());
        }
    }
    if with.phone {
        files.insert("references/phone.md", PHONE_USE_REFERENCE_MD.into());
    }
    files
}

fn screen_code_files(profile: HostOsProfile) -> SkillFiles {
    let with = References {
        sites: true,
        apps: true,
        playbooks: true,
        phone: true,
    };
    skill_with_references(SCREEN_CODE_SKILL_MD, profile, with)
}

fn phone_use_files(profile: HostOsProfile) -> SkillFiles {
    let with = References {
        phone: true,
        ..Default::default()
    };
    skill_with_references(PHONE_USE_SKILL_MD, profile, with)
}

fn browser_files(profile: HostOsProfile, listed: impl Fn(&str) -> bool) -> SkillFiles {
    let with = References {
        sites: true,
        ..Default::default()
    };
    skill_with_references(browser_skill_md(listed), profile, with)
}

fn computer_use_files(profile: HostOsProfile) -> SkillFiles {
    let with = References {
        apps: true,
        playbooks: true,
        ..Default::default()
    };
    skill_with_references(computer_use_skill_md_for_os(profile), profile, with)
}

fn code_mode_files() -> SkillFiles {
    SkillFiles::from([("SKILL.md", CODE_MODE_SKILL_MD.into())])
}

/// Install active guides and set runtime flags only via [SessionSkills::set_safe_env].
/// On failure, reuse an existing guide or omit it without blocking session startup.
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
    let installer = Installer::new();

    // Drivers identify skills here as `goat:<folder>`.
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
        if let Some(path) = installer.install(&dir, &screen_code_files(os_profile)) {
            out.set_safe_env("GOAT_SCREEN_CODE_SKILL_PATH", path.to_string_lossy());
            out.screen_code_skill_path = Some(path);
        }
    }
    if has_phone_use {
        let dir = builtin_root.join("phone-use");
        out.phone_use_skill_path = installer.install(&dir, &phone_use_files(os_profile));
    }
    if has_browser {
        let dir = builtin_root.join("browser");
        if let Some(path) = installer.install(&dir, &browser_files(os_profile, &listed)) {
            out.set_safe_env("GOAT_BROWSER_SKILL_PATH", path.to_string_lossy());
            out.browser_skill_path = Some(path);
        }
    }
    if has_cua {
        let dir = builtin_root.join("computer-use");
        if let Some(path) = installer.install(&dir, &computer_use_files(os_profile)) {
            out.set_safe_env("GOAT_CUA_SKILL_PATH", path.to_string_lossy());
            out.computer_use_skill_path = Some(path);
        }
    }
    if has_artifacts {
        // Separate Code Mode variants keep concurrent sessions from overwriting guides.
        let dir = if has_code_mode {
            builtin_root.join("code-mode-variants").join("artifacts")
        } else {
            builtin_root.join("artifacts")
        };
        let md = artifacts_skill_md(has_code_mode);
        if let Some(path) = installer.install(&dir, &SkillFiles::from([("SKILL.md", md.into())])) {
            out.set_safe_env("GOAT_ARTIFACTS_SKILL_PATH", path.to_string_lossy());
            out.artifacts_skill_path = Some(path);
        }
    }
    if has_code_mode {
        let dir = builtin_root.join("code-mode");
        if let Some(path) = installer.install(&dir, &code_mode_files()) {
            out.set_safe_env("GOAT_CODE_MODE_SKILL_PATH", path.to_string_lossy());
            out.code_mode_skill_path = Some(path);
        }
    }

    // Always send an explicit on or off value.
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

    // Never expose the parent directory. It can contain skills enabled only in other sessions.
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

/// Install newly enabled skills and return a turn update only when capabilities expand.
pub fn materialize_capability_delta(
    data_dir: &Path,
    prev: SessionCapabilityMask,
    current: SessionCapabilityMask,
    listed: impl Fn(&str) -> bool,
) -> Option<String> {
    let all = goat2_engine_api::SkillScope::All;
    materialize_capability_delta_in_scope(data_dir, prev, current, listed, &all)
}

/// Apply scope to both masks and omit shared screen instructions when denied.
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
    let installer = Installer::new();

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
        let mut section = computer_use_skill_core(os_profile);
        if let Some(path) = installer.install(&dir, &computer_use_files(os_profile)) {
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
        let mut section = browser_skill_core(&listed);
        if let Some(path) = installer.install(&dir, &browser_files(os_profile, &listed)) {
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
        let mut section = SCREEN_CODE_SKILL_CORE.to_owned();
        if let Some(path) = installer.install(&dir, &screen_code_files(os_profile)) {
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
        let path = installer.install(&dir, &phone_use_files(os_profile));
        sections.push(phone_use_skill_pointer(path.as_deref()));
    }

    if added_code_mode {
        let dir = builtin_root.join("code-mode");
        let path = installer.install(&dir, &code_mode_files());
        sections.push(code_mode_skill_pointer(path.as_deref()));
    }

    Some(format!(
        "<goat_capability_update>\n{}\n</goat_capability_update>",
        sections.join("\n\n")
    ))
}

#[cfg(test)]
mod install_tests;
#[cfg(test)]
#[path = "builtin/phone_contract_tests.rs"]
mod phone_contract_tests;

#[cfg(test)]
mod skill_claim_tests;
#[cfg(test)]
mod tests;
