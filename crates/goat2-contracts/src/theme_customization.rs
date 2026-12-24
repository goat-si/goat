//! Theme customization shared by every client: typography, sidebar row slots, background pictures, theme
//! import answers, and the restyling guide agents read (`appearance.theme_read`).

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::appearance::{AppearanceLayoutSlots, EnvironmentThemeRecord};

/// Most CSS all custom themes of one machine hold together, so the settings always fit one frame
/// ([crate::limits::HOST_FRAME_MAX_BYTES]).
pub const CUSTOM_THEMES_CSS_MAX_BYTES: usize = 3 * 1024 * 1024;
/// Largest background picture.
pub const THEME_BACKGROUND_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Most `spacer` items in one [SidebarRowSlots].
pub const MAX_SIDEBAR_ROW_SPACERS: usize = 6;

/// `layout.typography.uiFont`: an allowlisted interface font family installed on the device (no font files are
/// downloaded). `system` is the default stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UiFont {
    System,
    Pretendard,
    Inter,
    Serif,
    Mono,
}

/// `layout.typography.monoFont`: an allowlisted code font family installed on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MonoFont {
    System,
    Jetbrains,
    #[serde(rename = "sf-mono")]
    SfMono,
    #[serde(rename = "geist-mono")]
    GeistMono,
}

/// Smallest and largest `layout.typography.fontScale`; the host clamps a finite value into this range.
pub const MIN_FONT_SCALE: f64 = 0.9;
pub const MAX_FONT_SCALE: f64 = 1.15;

/// `layout.typography.fontScale`: multiplies the person's own text sizes. A finite number; the host clamps it to
/// [MIN_FONT_SCALE]..=[MAX_FONT_SCALE].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct FontScale(pub f64);

impl FontScale {
    pub fn get(self) -> f64 {
        self.0
    }
}

impl PartialEq for FontScale {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for FontScale {}

/// `layout.typography`: allowlisted font families and a bounded size scale. Never a font URL or a free name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceTypography {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ui_font: Option<UiFont>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mono_font: Option<MonoFont>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub font_scale: Option<FontScale>,
    /// A font installed on the device, by family name (e.g. a Hangul or coding font). Wins over `uiFont`; rendered
    /// as `"<name>", <default stack>`, never downloaded. Letters, digits, spaces, `-`, `_`, `.`; at most
    /// [MAX_FONT_FAMILY_CHARS] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ui_font_family: Option<String>,
    /// A code font installed on the device, by family name. Wins over `monoFont`; same rules as `uiFontFamily`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mono_font_family: Option<String>,
    /// Persisted keys this build does not read (a newer build's fields), written back unchanged so a downgrade
    /// never erases them. Never taken from input.
    #[serde(default, flatten, skip_deserializing)]
    #[ts(skip)]
    #[schemars(skip)]
    pub preserved: BTreeMap<String, serde_json::Value>,
}

/// Longest local font family name `layout.typography` takes.
pub const MAX_FONT_FAMILY_CHARS: usize = 64;

/// A local font family name: 1..=[MAX_FONT_FAMILY_CHARS] characters (after trimming) of Unicode letters or digits,
/// spaces, `-`, `_` and `.`. Nothing else, so the name can never close the quoted CSS string it is rendered in,
/// start a comment, a URL or an at-rule. The host refuses other names; persisted settings drop them.
pub fn is_safe_font_family(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_FONT_FAMILY_CHARS
        && trimmed
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
}

/// The kind of a [SidebarRowItem], whatever its width option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SidebarRowItemKind {
    ProjectIcon,
    ProjectName,
    Title,
    Environment,
    Branch,
    Terminals,
    Subagents,
    PullRequest,
    Issues,
    Agents,
    Time,
    Spacer,
}

/// One item of a sidebar thread row, with an optional width after a colon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SidebarRowItem {
    ProjectIcon,
    ProjectName,
    Title,
    #[serde(rename = "title:truncate")]
    TitleTruncate,
    #[serde(rename = "title:wrap")]
    TitleWrap,
    Environment,
    #[serde(rename = "environment:wide")]
    EnvironmentWide,
    #[serde(rename = "environment:compact")]
    EnvironmentCompact,
    Branch,
    #[serde(rename = "branch:wide")]
    BranchWide,
    #[serde(rename = "branch:compact")]
    BranchCompact,
    Terminals,
    Subagents,
    PullRequest,
    Issues,
    Agents,
    Time,
    Spacer,
}

impl SidebarRowItem {
    pub const fn kind(self) -> SidebarRowItemKind {
        use SidebarRowItemKind as K;
        match self {
            Self::ProjectIcon => K::ProjectIcon,
            Self::ProjectName => K::ProjectName,
            Self::Title | Self::TitleTruncate | Self::TitleWrap => K::Title,
            Self::Environment | Self::EnvironmentWide | Self::EnvironmentCompact => K::Environment,
            Self::Branch | Self::BranchWide | Self::BranchCompact => K::Branch,
            Self::Terminals => K::Terminals,
            Self::Subagents => K::Subagents,
            Self::PullRequest => K::PullRequest,
            Self::Issues => K::Issues,
            Self::Agents => K::Agents,
            Self::Time => K::Time,
            Self::Spacer => K::Spacer,
        }
    }
}

/// A line [SidebarRowSlots::keep] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SidebarRowLine {
    Middle,
    Bottom,
}

/// `layout.sidebarRowSlots`: which items a sidebar thread row draws on its three lines, left to right.
/// Each item appears at most once, except `spacer` (at most [MAX_SIDEBAR_ROW_SPACERS], never hidden). The title
/// can never be hidden. `keep` names lines that stay even when nothing on them has a value. Empty is the default row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidebarRowSlots {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<SidebarRowItem>>")]
    pub top: Vec<SidebarRowItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<SidebarRowItem>>")]
    pub middle: Vec<SidebarRowItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<SidebarRowItem>>")]
    pub bottom: Vec<SidebarRowItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<SidebarRowItem>>")]
    pub hidden: Vec<SidebarRowItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<SidebarRowLine>>")]
    pub keep: Vec<SidebarRowLine>,
}

/// Why a [SidebarRowSlots] cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRowSlotsError {
    TitleHidden,
    SpacerHidden,
    TooManySpacers,
    Repeated(SidebarRowItemKind),
    RepeatedLine,
}

impl SidebarRowSlots {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate(&self) -> Result<(), SidebarRowSlotsError> {
        for item in &self.hidden {
            match item.kind() {
                SidebarRowItemKind::Title => return Err(SidebarRowSlotsError::TitleHidden),
                SidebarRowItemKind::Spacer => return Err(SidebarRowSlotsError::SpacerHidden),
                _ => {}
            }
        }
        let mut seen = BTreeSet::new();
        let mut spacers = 0;
        for item in [&self.top, &self.middle, &self.bottom, &self.hidden]
            .into_iter()
            .flatten()
        {
            let kind = item.kind();
            if kind == SidebarRowItemKind::Spacer {
                spacers += 1;
                if spacers > MAX_SIDEBAR_ROW_SPACERS {
                    return Err(SidebarRowSlotsError::TooManySpacers);
                }
            } else if !seen.insert(kind) {
                return Err(SidebarRowSlotsError::Repeated(kind));
            }
        }
        if self.keep.len() > 2 || (self.keep.len() == 2 && self.keep[0] == self.keep[1]) {
            return Err(SidebarRowSlotsError::RepeatedLine);
        }
        Ok(())
    }
}

/// A person's layout change laid over the current one: the slots it names replace those slots, the others
/// stay. An empty `sidebarRowSlots` goes back to the default row. None when nothing is left set.
pub fn merge_person_layout(
    current: Option<&AppearanceLayoutSlots>,
    change: &AppearanceLayoutSlots,
) -> Option<AppearanceLayoutSlots> {
    let mut next = current.cloned().unwrap_or_default();
    macro_rules! take {
        ($($slot:ident),* $(,)?) => {
            $(if change.$slot.is_some() {
                next.$slot = change.$slot.clone();
            })*
        };
    }
    take!(
        composer_style,
        toolbar_density,
        corner_radius,
        sidebar_style,
        chat_width,
        sidebar_row_layout,
        sidebar_row_slots,
        composer_layout,
        typography,
        toolbar_visibility,
    );
    if change.sidebar_row_slots.is_some() {
        // A newer build's value this build could not read is replaced too.
        next.preserved.remove("sidebarRowSlots");
    }
    if next
        .sidebar_row_slots
        .as_ref()
        .is_some_and(SidebarRowSlots::is_empty)
    {
        next.sidebar_row_slots = None;
    }
    (!next.is_empty()).then_some(next)
}

/// Longest theme id.
pub const MAX_THEME_ID_BYTES: usize = 128;

/// 1 to [MAX_THEME_ID_BYTES] ASCII letters, digits, hyphens or underscores.
pub fn is_valid_theme_id(id: &str) -> bool {
    (1..=MAX_THEME_ID_BYTES).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Types a background picture may have, decided from its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
pub enum ThemeBackgroundMime {
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/webp")]
    Webp,
}

impl ThemeBackgroundMime {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }
}

/// `backgroundImage.opacity`: 0 to 1.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct BackgroundOpacity(pub f64);

impl BackgroundOpacity {
    /// The value inside 0 to 1; None when it is not a number.
    pub fn checked(self) -> Option<Self> {
        self.0.is_finite().then(|| Self(self.0.clamp(0.0, 1.0)))
    }
}

impl PartialEq for BackgroundOpacity {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for BackgroundOpacity {}

/// A theme's background picture, kept on this host only. `url` is relative to the host and carries the random
/// key that opens it, so it works in CSS and in an image element without a header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThemeBackgroundImage {
    /// The host's own name for the file (`bg_<32 hex>.<ext>`), never the name of the uploaded one.
    pub file_name: String,
    pub mime_type: ThemeBackgroundMime,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opacity: Option<BackgroundOpacity>,
}

impl ThemeBackgroundImage {
    /// `key` is 32 lowercase hex digits.
    pub fn new(theme_id: &str, key: &str, mime_type: ThemeBackgroundMime) -> Self {
        Self {
            file_name: format!("bg_{key}.{}", mime_type.extension()),
            mime_type,
            url: Self::url_for(theme_id, key),
            opacity: None,
        }
    }

    fn url_for(theme_id: &str, key: &str) -> String {
        format!("/api/appearance/themes/{theme_id}/background?v={key}")
    }

    /// The random key inside `fileName`; None when the name is not one this host makes.
    pub fn key(&self) -> Option<&str> {
        let key = self
            .file_name
            .strip_prefix("bg_")?
            .strip_suffix(self.mime_type.extension())?
            .strip_suffix('.')?;
        (key.len() == 32
            && key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then_some(key)
    }

    /// The same picture on another theme (a saved copy). None when the file name is not valid.
    pub fn for_theme(&self, theme_id: &str) -> Option<Self> {
        let url = Self::url_for(theme_id, self.key()?);
        Some(Self {
            url,
            ..self.clone()
        })
    }
}

/// Answer of `PUT /api/appearance/themes/{themeId}/background`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThemeBackgroundUploadResult {
    pub background_image: ThemeBackgroundImage,
}

/// Answer of `DELETE /api/appearance/themes/{themeId}/background`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThemeBackgroundDeleteResult {
    pub removed: bool,
}

/// Answer of `POST /api/appearance/themes/import/vscode`. Nothing is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThemeImportResult {
    pub theme: EnvironmentThemeRecord,
}

/// One theme extension Open VSX offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenVsxThemeExtension {
    pub namespace: String,
    pub name: String,
    pub version: String,
    pub display_name: String,
    pub description: String,
    #[ts(type = "number")]
    pub download_count: u64,
    pub license: String,
}

/// Answer of `GET /api/appearance/themes/open-vsx/search`. `totalSize` counts what Open VSX found, before
/// extensions without a supported license are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenVsxSearchResult {
    pub extensions: Vec<OpenVsxThemeExtension>,
    pub offset: u32,
    pub total_size: u32,
}

/// A theme of an extension that could not be converted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenVsxSkippedTheme {
    pub label: String,
    pub reason: String,
}

/// Answer of `POST /api/appearance/themes/import/open-vsx`. `theme` is the first of `themes`. Nothing is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenVsxImportResult {
    pub theme: EnvironmentThemeRecord,
    pub themes: Vec<EnvironmentThemeRecord>,
    pub skipped: Vec<OpenVsxSkippedTheme>,
}

/// One page of the environment theme's CSS (`appearance.theme_read` `cssOffset`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThemeCssPage {
    pub offset: u32,
    pub total_bytes: u32,
    pub text: String,
    /// Pass as `cssOffset` for the next page; absent on the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_offset: Option<u32>,
}

/// Every color role a theme may set, in the order of `@goat2/client` `THEME_COLOR_ROLES`.
pub const THEME_COLOR_ROLES: &[&str] = &[
    "canvas",
    "chrome",
    "toolbar",
    "toolbarForeground",
    "toolbarBorder",
    "toolbarControl",
    "toolbarControlForeground",
    "toolbarControlHover",
    "surface",
    "surfaceRaised",
    "surfaceOverlay",
    "text",
    "textMuted",
    "border",
    "input",
    "focus",
    "accent",
    "accentForeground",
    "secondary",
    "secondaryForeground",
    "muted",
    "mutedForeground",
    "placeholder",
    "secondaryLabel",
    "iconMuted",
    "error",
    "errorForeground",
    "errorSurface",
    "warning",
    "warningForeground",
    "warningSurface",
    "update",
    "updateForeground",
    "updateSurface",
    "accentSurface",
    "accentSurfaceForeground",
    "messageSurface",
    "messageForeground",
    "messageAction",
    "messageActionForeground",
    "messageActionHover",
    "codeBackground",
    "codeForeground",
    "searchMatchBackground",
    "searchMatchForeground",
    "searchMatchActiveBackground",
    "searchMatchActiveForeground",
    "sidebar",
    "sidebarForeground",
    "sidebarMutedForeground",
    "sidebarControlSurface",
    "sidebarRowHover",
    "sidebarRowActive",
    "sidebarRowSelected",
    "sidebarBorder",
    "terminalBackground",
    "terminalForeground",
    "terminalCursor",
    "terminalSelection",
    "terminalScrollbar",
    "terminalScrollbarHover",
];

/// A selector theme CSS can rely on, and what it styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeCssHook {
    pub selector: &'static str,
    pub styles: &'static str,
}

const fn hook(selector: &'static str, styles: &'static str) -> ThemeCssHook {
    ThemeCssHook { selector, styles }
}

/// The stable selectors of the web and desktop app. A selector is removed only on purpose:
/// `crates/goat2-host-assets/src/appearance/hooks_tests.rs` checks each one against the web source.
pub const THEME_CSS_HOOKS: &[ThemeCssHook] = &[
    hook("[data-slot=\"sidebar\"]", "sidebar"),
    hook("[data-slot=\"sidebar-inner\"]", "sidebar surface"),
    hook("[data-goat2-thread-list]", "thread list"),
    hook("[data-thread-item]", "thread list entry"),
    hook("[data-sidebar-row]", "thread row"),
    hook("[data-row-selected]", "selected thread row"),
    hook("[data-row-status]", "thread row by status"),
    hook("[data-chat-header]", "chat header"),
    hook("[data-thread-header-title]", "chat title"),
    hook(
        "[data-workspace-area=\"conversation\"]",
        "conversation area",
    ),
    hook(".messages-timeline-scroll", "message scroll area"),
    hook("[data-goat2-timeline-root]", "message list"),
    hook("[data-timeline-row-kind]", "message list row by kind"),
    hook("[data-message-role=\"user\"]", "the person's messages"),
    hook("[data-message-role=\"assistant\"]", "agent messages"),
    hook(".chat-markdown", "message text"),
    hook(".chat-markdown-codeblock", "code block"),
    hook(".chat-markdown-codeblock-header", "code block header"),
    hook(
        "[data-has-mark-rank]",
        "block that holds marked text of this rank",
    ),
    hook("[data-mark-rank]", "marked text by rank 1, 2 or 3"),
    hook(
        "[data-mark-tone]",
        "marked text by tone neutral, good, warn or danger",
    ),
    hook("[data-chat-composer-form]", "composer form"),
    hook("[data-slot=\"composer-host\"]", "composer card"),
    hook("[data-goat2-composer]", "composer area"),
    hook(".composer-tiptap", "composer text"),
    hook("[data-composer-chip]", "composer chip"),
    hook("[data-thread-details-card]", "thread details card"),
    hook("[data-thread-terminal-drawer]", "terminal drawer"),
    hook("[data-settings-page-scroll]", "settings page"),
    hook("[data-slot=\"button\"]", "button"),
    hook("[data-slot=\"input\"]", "text field"),
    hook("[data-slot=\"switch\"]", "switch"),
    hook("[data-slot=\"toggle\"]", "toggle button"),
    hook("[data-slot=\"select-trigger\"]", "select button"),
    hook("[data-slot=\"select-popup\"]", "select list"),
    hook("[data-slot=\"dialog-popup\"]", "dialog"),
    hook("[data-slot=\"popover-popup\"]", "popover"),
    hook("[data-slot=\"menu-popup\"]", "menu"),
    hook("[data-slot=\"tooltip-popup\"]", "tooltip"),
    hook("[data-slot=\"kbd\"]", "keyboard key"),
];

/// What an agent needs to restyle GOAT (`appearance.theme_read` `guide`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceRestylingGuide {
    pub review: String,
    pub color_roles: Vec<String>,
    pub colors: String,
    pub css: String,
    pub css_max_bytes: u32,
    /// Selector to what it styles.
    pub css_hooks: BTreeMap<String, String>,
    pub marks: String,
    pub background_image: String,
    pub sidebar_row_slots: String,
}

impl AppearanceRestylingGuide {
    pub fn current() -> Self {
        Self {
            review: "Each appearance.theme_set shows for 15 seconds. Unless the person presses Keep, GOAT goes back to the look before it. Tell them so.".into(),
            color_roles: THEME_COLOR_ROLES.iter().map(|r| (*r).to_owned()).collect(),
            colors: "Set roles in colors, or in variants.light and variants.dark so the theme follows the person's mode. Roles left out keep the default look. Text needs 4.5:1 contrast on its surface, accentForeground 3:1 on accent.".into(),
            css: "Name a selector of cssHooks in every rule. Allowed: color, background, border up to 4px, outline up to 16px, shadow up to 32px, radius, font family, weight and style, letter spacing, line height (a number or px). A variable may be a color, never a length, and text and icon colors must be visible. Refused: anything that hides, moves or resizes controls, @import, @font-face, image-set(), src(), backslashes in values, and every url() except data: and #id in a background.".into(),
            css_max_bytes: crate::appearance::THEME_CSS_MAX_BYTES as u32,
            css_hooks: THEME_CSS_HOOKS
                .iter()
                .map(|h| (h.selector.to_owned(), h.styles.to_owned()))
                .collect(),
            marks: "marks paints key phrases, which answers write as :mark[text]{rank=1 tone=good}. shape is highlighter, plate, band, underline, pill or none, and applies to rank 1; ranks 2 and 3 are underlined. intensity is off, low (rank 1), medium (ranks 1 and 2) or high (all). ranks (1, 2, 3) and tones (neutral, good, warn, danger) take hex colors. variants.light.marks and variants.dark.marks override single fields. Without marks a mark is plain text.".into(),
            background_image: "A picture of up to 16 MB (JPEG, PNG or WebP) belongs to one theme and is added by the person in Settings > Appearance. You cannot upload one: ask the person. It shows as environmentTheme.backgroundImage and stays when you set the same themeId again. For a small pattern use background-image with a data: url in css. Keep the message and sidebar surfaces opaque enough to read.".into(),
            sidebar_row_slots: "layout.sidebarRowSlots arranges thread rows: top, middle, bottom and hidden list items left to right. Items: projectIcon, projectName, title (title:truncate, title:wrap), environment and branch (add :wide or :compact), terminals, subagents, pullRequest, issues, agents, time, spacer. Use each once, spacer up to 6 times. Items on no line are not drawn, except title: it cannot be hidden and goes on the middle line. keep may name middle and bottom, lines that stay even when empty. {} is the default row. A person can set this too, and theme_set layout replaces the whole layout, so send back the slots you want to keep.".into(),
        }
    }
}
