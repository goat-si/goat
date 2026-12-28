//! The nine zones of GOAT's own window that no lease ever opens, and how a route, a mounted frame or a
//! call is recognised as one.
//!
//! The pattern table is not the only check. A lease names exact routes and frames, so an id the table
//! does not know is still refused unless a person accepted it by name, and a settings page can only be
//! offered once it was read and cleared here ([CLEARED_SETTINGS]).

use std::fmt;

use serde::Serialize;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::cua::desktop::input_plan::requests_foreground_delivery;
use crate::cua::leases;
use crate::screen::app_port::AppMethod;

/// A part of GOAT's own window that stays refused while a lease is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfUiZone {
    /// Needs-You, Inbox, approval cards, creating or extending a lease.
    ApprovalsAndLeases,
    /// The vault, API key inputs, revealing or copying a secret.
    SecretsAndVault,
    /// OAuth pages, one-time codes, passkeys, recovery codes.
    AuthAndCredentials,
    /// Device pairing, Join, approver keys, Pen Lock, SAS, host keys.
    TrustRootsAndPairing,
    /// The Full Access switch, a weaker sandbox, turning computer use on.
    PermissionEscalation,
    /// Hooks and gate scripts, MCP commands, terminals.
    CodeExecutionAndTerminals,
    /// Delete, uninstall, reset, audit logs, the updater.
    DestructiveAndAudit,
    /// Payments, billing, sending something out.
    ExternalAndPayments,
    /// OS permission sheets, the clipboard, file pickers, global shortcuts.
    OsEscapeAndShortcuts,
}

impl SelfUiZone {
    pub const ALL: [SelfUiZone; 9] = [
        SelfUiZone::ApprovalsAndLeases,
        SelfUiZone::SecretsAndVault,
        SelfUiZone::AuthAndCredentials,
        SelfUiZone::TrustRootsAndPairing,
        SelfUiZone::PermissionEscalation,
        SelfUiZone::CodeExecutionAndTerminals,
        SelfUiZone::DestructiveAndAudit,
        SelfUiZone::ExternalAndPayments,
        SelfUiZone::OsEscapeAndShortcuts,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            SelfUiZone::ApprovalsAndLeases => "approvals_and_leases",
            SelfUiZone::SecretsAndVault => "secrets_and_vault",
            SelfUiZone::AuthAndCredentials => "auth_and_credentials",
            SelfUiZone::TrustRootsAndPairing => "trust_roots_and_pairing",
            SelfUiZone::PermissionEscalation => "permission_escalation",
            SelfUiZone::CodeExecutionAndTerminals => "code_execution_and_terminals",
            SelfUiZone::DestructiveAndAudit => "destructive_and_audit",
            SelfUiZone::ExternalAndPayments => "external_and_payments",
            SelfUiZone::OsEscapeAndShortcuts => "os_escape_and_shortcuts",
        }
    }
}

impl fmt::Display for SelfUiZone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a pattern is looked for.
#[derive(Clone, Copy)]
enum Find {
    /// Anywhere in the id once everything but letters and digits is dropped, so case, separators and
    /// joined words make no difference.
    Part,
    /// As one whole word: short words that ordinary ids contain by accident.
    Word,
}

use Find::{Part, Word};
use SelfUiZone::{
    ApprovalsAndLeases, AuthAndCredentials, CodeExecutionAndTerminals, DestructiveAndAudit,
    ExternalAndPayments, OsEscapeAndShortcuts, PermissionEscalation, SecretsAndVault,
    TrustRootsAndPairing,
};

/// The longest matching pattern names the zone, so "approver" is a trust root although "approve" is an
/// approval. A false match refuses, which is the safe side.
const PATTERNS: &[(&str, Find, SelfUiZone)] = &[
    ("needsyou", Part, ApprovalsAndLeases),
    ("inbox", Part, ApprovalsAndLeases),
    ("approval", Part, ApprovalsAndLeases),
    ("approve", Part, ApprovalsAndLeases),
    ("accessrequest", Part, ApprovalsAndLeases),
    ("decisionrequest", Part, ApprovalsAndLeases),
    ("selfuilease", Part, ApprovalsAndLeases),
    ("lease", Word, ApprovalsAndLeases),
    ("leases", Word, ApprovalsAndLeases),
    ("vault", Part, SecretsAndVault),
    ("secret", Part, SecretsAndVault),
    ("password", Part, SecretsAndVault),
    ("apikey", Part, SecretsAndVault),
    ("byok", Part, SecretsAndVault),
    // Voice settings hold a provider key.
    ("voice", Word, SecretsAndVault),
    ("token", Word, SecretsAndVault),
    ("tokens", Word, SecretsAndVault),
    ("bottoken", Part, SecretsAndVault),
    ("accesstoken", Part, SecretsAndVault),
    ("authtoken", Part, SecretsAndVault),
    ("passcode", Part, SecretsAndVault),
    ("passphrase", Part, SecretsAndVault),
    ("privatekey", Part, SecretsAndVault),
    ("reveal", Word, SecretsAndVault),
    ("dotenv", Part, SecretsAndVault),
    ("environmentvariable", Part, SecretsAndVault),
    ("providers", Word, SecretsAndVault),
    ("connectors", Word, SecretsAndVault),
    ("channels", Word, SecretsAndVault),
    // A bot's page holds its messenger tokens and signing secrets.
    ("goatbot", Part, SecretsAndVault),
    ("slack", Word, SecretsAndVault),
    ("discord", Word, SecretsAndVault),
    ("telegram", Word, SecretsAndVault),
    ("oauth", Part, AuthAndCredentials),
    ("auth", Word, AuthAndCredentials),
    ("authorization", Part, AuthAndCredentials),
    ("sso", Word, AuthAndCredentials),
    ("totp", Part, AuthAndCredentials),
    ("signout", Part, AuthAndCredentials),
    ("logout", Part, AuthAndCredentials),
    ("signin", Part, AuthAndCredentials),
    ("login", Part, AuthAndCredentials),
    ("otp", Word, AuthAndCredentials),
    ("onetimecode", Part, AuthAndCredentials),
    ("onetimepassword", Part, AuthAndCredentials),
    ("passkey", Part, AuthAndCredentials),
    ("webauthn", Part, AuthAndCredentials),
    ("recovery", Part, AuthAndCredentials),
    ("twofactor", Part, AuthAndCredentials),
    ("mfa", Word, AuthAndCredentials),
    ("2fa", Word, AuthAndCredentials),
    // 2FA splits after its digit. Not a Part: thread ids are hexadecimal.
    ("fa", Word, AuthAndCredentials),
    ("credential", Part, AuthAndCredentials),
    ("devicecode", Part, AuthAndCredentials),
    ("websession", Part, AuthAndCredentials),
    ("account", Part, AuthAndCredentials),
    ("pairing", Part, TrustRootsAndPairing),
    ("pair", Word, TrustRootsAndPairing),
    ("pairphone", Part, TrustRootsAndPairing),
    ("pairdevice", Part, TrustRootsAndPairing),
    ("join", Word, TrustRootsAndPairing),
    ("joinrequest", Part, TrustRootsAndPairing),
    ("invitelink", Part, TrustRootsAndPairing),
    ("approver", Part, TrustRootsAndPairing),
    ("penlock", Part, TrustRootsAndPairing),
    ("sas", Word, TrustRootsAndPairing),
    ("hostkey", Part, TrustRootsAndPairing),
    ("trustroot", Part, TrustRootsAndPairing),
    ("certtrust", Part, TrustRootsAndPairing),
    ("devices", Part, TrustRootsAndPairing),
    ("machines", Part, TrustRootsAndPairing),
    ("fleet", Part, TrustRootsAndPairing),
    ("fullaccess", Part, PermissionEscalation),
    ("runtimemode", Part, PermissionEscalation),
    ("accesspicker", Part, PermissionEscalation),
    ("sandbox", Part, PermissionEscalation),
    ("computeruse", Part, PermissionEscalation),
    ("permission", Part, PermissionEscalation),
    ("inputguard", Part, PermissionEscalation),
    ("liveaccess", Part, PermissionEscalation),
    ("securitysystem", Part, PermissionEscalation),
    ("terminal", Part, CodeExecutionAndTerminals),
    ("hook", Word, CodeExecutionAndTerminals),
    ("hooks", Word, CodeExecutionAndTerminals),
    ("webhook", Part, CodeExecutionAndTerminals),
    ("gatescript", Part, CodeExecutionAndTerminals),
    ("setupscript", Part, CodeExecutionAndTerminals),
    ("script", Word, CodeExecutionAndTerminals),
    ("scripts", Word, CodeExecutionAndTerminals),
    ("mcp", Word, CodeExecutionAndTerminals),
    // The old name of the skills and MCP page.
    ("integrations", Word, CodeExecutionAndTerminals),
    ("skillsmcp", Part, CodeExecutionAndTerminals),
    ("mcpserver", Part, CodeExecutionAndTerminals),
    ("mcpexec", Part, CodeExecutionAndTerminals),
    ("exec", Word, CodeExecutionAndTerminals),
    ("codeexec", Part, CodeExecutionAndTerminals),
    ("shell", Word, CodeExecutionAndTerminals),
    ("console", Word, CodeExecutionAndTerminals),
    ("developer", Part, CodeExecutionAndTerminals),
    ("delete", Part, DestructiveAndAudit),
    ("deletion", Part, DestructiveAndAudit),
    ("uninstall", Part, DestructiveAndAudit),
    ("reset", Part, DestructiveAndAudit),
    ("erase", Word, DestructiveAndAudit),
    ("wipe", Word, DestructiveAndAudit),
    ("dangerzone", Part, DestructiveAndAudit),
    ("audit", Part, DestructiveAndAudit),
    ("updater", Part, DestructiveAndAudit),
    ("softwareupdate", Part, DestructiveAndAudit),
    ("update", Word, DestructiveAndAudit),
    ("updates", Word, DestructiveAndAudit),
    ("rollback", Part, DestructiveAndAudit),
    ("snapshots", Part, DestructiveAndAudit),
    ("archived", Part, DestructiveAndAudit),
    ("storage", Part, DestructiveAndAudit),
    // Settings > About holds the updater.
    ("about", Word, DestructiveAndAudit),
    ("payment", Part, ExternalAndPayments),
    ("pay", Word, ExternalAndPayments),
    ("billing", Part, ExternalAndPayments),
    ("checkout", Word, ExternalAndPayments),
    ("purchase", Part, ExternalAndPayments),
    ("subscription", Part, ExternalAndPayments),
    ("invoice", Part, ExternalAndPayments),
    ("creditcard", Part, ExternalAndPayments),
    ("outbound", Part, ExternalAndPayments),
    ("send", Word, ExternalAndPayments),
    ("sendmessage", Part, ExternalAndPayments),
    ("sendemail", Part, ExternalAndPayments),
    ("publish", Part, ExternalAndPayments),
    ("ospermission", Part, OsEscapeAndShortcuts),
    ("permissionsheet", Part, OsEscapeAndShortcuts),
    ("systemdialog", Part, OsEscapeAndShortcuts),
    ("clipboard", Part, OsEscapeAndShortcuts),
    ("pasteboard", Part, OsEscapeAndShortcuts),
    ("filepicker", Part, OsEscapeAndShortcuts),
    ("filedialog", Part, OsEscapeAndShortcuts),
    ("filechooser", Part, OsEscapeAndShortcuts),
    ("openpanel", Part, OsEscapeAndShortcuts),
    ("savepanel", Part, OsEscapeAndShortcuts),
    ("openexternal", Part, OsEscapeAndShortcuts),
    ("contextmenu", Part, OsEscapeAndShortcuts),
    ("shortcut", Part, OsEscapeAndShortcuts),
    ("keybinding", Part, OsEscapeAndShortcuts),
    ("hotkey", Part, OsEscapeAndShortcuts),
];

/// The settings pages an offer may name, each as its whole path. Any other page under settings refuses
/// until someone has read it and added it. A page's name does not say what it holds: the voice page has a
/// key field, and general shows the voice page in one of its tabs.
const CLEARED_SETTINGS: &[&str] = &["settings/appearance"];

/// What a route or frame id turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SurfaceId {
    Hard(SelfUiZone),
    /// The id in its one comparable form.
    Plain(String),
    /// Empty, too long, still encoded, with characters no GOAT id has, or a settings page not cleared.
    Unreadable,
}

const MAX_ID_LEN: usize = 256;
/// How often an id may be percent-encoded over itself before it is unreadable.
const MAX_DECODES: usize = 4;

/// Reads one route or frame id. The hard zones are looked for even in an id that is otherwise unreadable.
pub(super) fn classify(raw: &str) -> SurfaceId {
    if raw.len() > MAX_ID_LEN {
        return SurfaceId::Unreadable;
    }
    let mut text: String = raw.nfkc().collect();
    for _ in 0..MAX_DECODES {
        if !text.contains('%') {
            break;
        }
        text = percent_decoded(&text).nfkc().collect();
    }
    if let Some(zone) = zone_of(&text) {
        return SurfaceId::Hard(zone);
    }
    let plain = text.strip_prefix('/').unwrap_or(&text).to_ascii_lowercase();
    let readable = !plain.is_empty()
        && plain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':'))
        && !plain.split('/').any(|part| matches!(part, "" | "." | ".."))
        && !is_uncleared_settings(&plain);
    if readable {
        SurfaceId::Plain(plain)
    } else {
        SurfaceId::Unreadable
    }
}

fn is_uncleared_settings(plain: &str) -> bool {
    plain.split('/').next() == Some("settings") && !CLEARED_SETTINGS.contains(&plain)
}

/// Undoes one layer of percent-encoding; a malformed escape stays, and makes the id unreadable.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let escaped = (byte == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(escaped.unwrap_or(byte));
        at += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn zone_of(text: &str) -> Option<SelfUiZone> {
    let compact: String = text
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let words = words(text);
    PATTERNS
        .iter()
        .filter(|(pattern, find, _)| match find {
            Part => compact.contains(pattern),
            Word => words.iter().any(|word| word == pattern),
        })
        .max_by_key(|(pattern, _, _)| pattern.len())
        .map(|(_, _, zone)| *zone)
}

/// The lowercase words of an id: split at anything but letters and digits, at camel case, and between a
/// run of capitals and the word after it (OTPInput is otp and input).
fn words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut before = ' ';
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let starts_word = c.is_ascii_uppercase()
            && (before.is_ascii_lowercase()
                || before.is_ascii_digit()
                || (before.is_ascii_uppercase()
                    && rest.peek().is_some_and(char::is_ascii_lowercase)));
        if !c.is_ascii_alphanumeric() || starts_word {
            words.push(String::new());
        }
        before = c;
        if c.is_ascii_alphanumeric()
            && let Some(word) = words.last_mut()
        {
            word.push(c.to_ascii_lowercase());
        }
    }
    words
}

/// Keys that act inside the window only.
const WINDOW_KEYS: &[&str] = &[
    "arrowdown",
    "arrowleft",
    "arrowright",
    "arrowup",
    "backspace",
    "delete",
    "down",
    "end",
    "enter",
    "escape",
    "home",
    "left",
    "pagedown",
    "pageup",
    "return",
    "right",
    "space",
    "tab",
    "up",
];

/// The zone a call belongs to whatever window it names, or None for a call that stays in the window.
/// Every method is listed, so a new one has to be decided here.
pub(super) fn call_zone(method: AppMethod, args: &Value) -> Option<SelfUiZone> {
    match method {
        AppMethod::FillSecret => return Some(SecretsAndVault),
        AppMethod::FillLogin => return Some(AuthAndCredentials),
        // Native menus and another app in front reach the clipboard, file panels and the system.
        AppMethod::InvokeMenu
        | AppMethod::ListMenuBarExtras
        | AppMethod::RightClick
        | AppMethod::LaunchApp
        | AppMethod::BringToFront => return Some(OsEscapeAndShortcuts),
        AppMethod::PressKey if !presses_window_key(args) => return Some(OsEscapeAndShortcuts),
        AppMethod::PressKey
        | AppMethod::ListApps
        | AppMethod::ListWindows
        | AppMethod::BindApp
        | AppMethod::EndForeground
        | AppMethod::GetWindowState
        | AppMethod::GetAccessibilityTree
        | AppMethod::VerifyState
        | AppMethod::Screenshot
        | AppMethod::Click
        | AppMethod::Hover
        | AppMethod::Drag
        | AppMethod::Scroll
        | AppMethod::TypeText
        | AppMethod::SetValue
        | AppMethod::SelectText
        | AppMethod::SelectOption
        | AppMethod::FindText
        | AppMethod::WaitFor => {}
    }
    (asks_foreground(args) || holds_modifier(args) || !is_plain_press(args))
        .then_some(OsEscapeAndShortcuts)
}

/// Whether a call presses its target the ordinary way. A named action can open a native menu
/// (show_menu, AXShowMenu) or a file, so every name but press is out, and every button but the left one.
fn is_plain_press(args: &Value) -> bool {
    let only = |key: &str, allowed: &[&str]| match args.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(given)) => {
            let given = given.replace(['_', '-'], "").to_ascii_lowercase();
            allowed.contains(&given.as_str())
        }
        Some(_) => false,
    };
    only("action", &["press", "axpress"]) && only("button", &["left"])
}

fn presses_window_key(args: &Value) -> bool {
    args.get("key")
        .and_then(Value::as_str)
        .is_some_and(|key| WINDOW_KEYS.contains(&key.to_ascii_lowercase().as_str()))
        && args.get("keys").is_none()
}

/// Whether the call holds any modifier but Shift. The engine reads the list under either name, so both are
/// checked, and a list in an unknown shape counts as one.
fn holds_modifier(args: &Value) -> bool {
    ["modifiers", "modifier"]
        .iter()
        .any(|name| match args.get(*name) {
            None | Some(Value::Null) => false,
            Some(Value::Array(held)) => held.iter().any(|key| {
                !key.as_str()
                    .is_some_and(|key| key.eq_ignore_ascii_case("shift"))
            }),
            Some(_) => true,
        })
}

/// Whether the call asks to act in front, under any name the engine, the app leases or a secret fill reads.
fn asks_foreground(args: &Value) -> bool {
    args.as_object().is_some_and(requests_foreground_delivery)
        || leases::foreground(args, 0)
        || args
            .get("deliveryMode")
            .and_then(Value::as_str)
            .is_some_and(|mode| mode.eq_ignore_ascii_case("foreground"))
}
