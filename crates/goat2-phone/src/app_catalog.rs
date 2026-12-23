//! Installed-app rows of a phone and the lookup behind `phone.listApps` and display-name
//! `phone.openApp`.
//!
//! Only an exact ID, an exact name, a known alias, or the one name that starts with the query or
//! differs from it in punctuation selects an app. Partial and misspelled names come back as
//! suggestions, so a guess never launches anything.

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

/// Most candidates or suggestions one lookup returns.
pub const MAX_APP_CANDIDATES: usize = 8;
const MAX_NAME_CHARS: usize = 80;
const MAX_BUNDLE_ID_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppKind {
    User,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    pub bundle_id: String,
    pub name: String,
    pub version: Option<String>,
    pub kind: Option<AppKind>,
    /// A helper the phone itself does not show to a person.
    pub hidden: bool,
}

/// The apps a phone reported, and whether the report covers all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppCatalog {
    pub apps: Vec<InstalledApp>,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppLookup {
    Match {
        app: InstalledApp,
        matched_by: &'static str,
    },
    Ambiguous(Vec<InstalledApp>),
    /// Nothing selects an app; these are the closest names.
    NotFound(Vec<InstalledApp>),
}

/// Names of one app across languages, and its IDs per platform.
struct AliasGroup {
    names: &'static [&'static str],
    ids: &'static [&'static str],
}

const ALIASES: &[AliasGroup] = &[
    AliasGroup {
        names: &["Settings", "설정"],
        ids: &["com.apple.Preferences", "com.android.settings"],
    },
    AliasGroup {
        names: &["Messages", "메시지", "문자"],
        ids: &[
            "com.apple.MobileSMS",
            "com.google.android.apps.messaging",
            "com.samsung.android.messaging",
        ],
    },
    AliasGroup {
        names: &["Phone", "전화"],
        ids: &[
            "com.apple.mobilephone",
            "com.google.android.dialer",
            "com.samsung.android.dialer",
        ],
    },
    AliasGroup {
        names: &["Camera", "카메라"],
        ids: &["com.apple.camera", "com.sec.android.app.camera"],
    },
    AliasGroup {
        names: &["Photos", "사진"],
        ids: &[
            "com.apple.mobileslideshow",
            "com.google.android.apps.photos",
        ],
    },
    AliasGroup {
        names: &["Calendar", "캘린더", "달력"],
        ids: &["com.apple.mobilecal", "com.google.android.calendar"],
    },
    AliasGroup {
        names: &["Clock", "시계"],
        ids: &["com.apple.mobiletimer", "com.google.android.deskclock"],
    },
    AliasGroup {
        names: &["Calculator", "계산기"],
        ids: &["com.apple.calculator", "com.google.android.calculator"],
    },
    AliasGroup {
        names: &["Contacts", "연락처"],
        ids: &["com.apple.MobileAddressBook", "com.google.android.contacts"],
    },
    AliasGroup {
        names: &["Maps", "지도"],
        ids: &["com.apple.Maps", "com.google.android.apps.maps"],
    },
    AliasGroup {
        names: &["Notes", "메모"],
        ids: &["com.apple.mobilenotes"],
    },
    AliasGroup {
        names: &["Reminders", "미리 알림"],
        ids: &["com.apple.reminders"],
    },
    AliasGroup {
        names: &["Files", "파일"],
        ids: &["com.apple.DocumentsApp"],
    },
    AliasGroup {
        names: &["Weather", "날씨"],
        ids: &["com.apple.weather"],
    },
    AliasGroup {
        names: &["Mail", "메일"],
        ids: &["com.apple.mobilemail"],
    },
    AliasGroup {
        names: &["Safari", "사파리"],
        ids: &["com.apple.mobilesafari"],
    },
    AliasGroup {
        names: &["KakaoTalk", "카카오톡", "카톡"],
        ids: &["com.iwilab.KakaoTalk", "com.kakao.talk"],
    },
    AliasGroup {
        names: &["Toss", "토스"],
        ids: &["viva.republica.toss", "com.viva.republica.toss"],
    },
];

/// Compares names without case, spacing or composed/decomposed Hangul differences.
fn exact(raw: &str) -> String {
    raw.nfkc()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// [exact], without punctuation too: good for finding close names, not for telling "Calculator"
/// from "Calculator+". Compares without case, spacing, punctuation or composed/decomposed Hangul differences.
fn fold(raw: &str) -> String {
    let folded: String = raw
        .nfkc()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect();
    if folded.is_empty() {
        raw.trim().to_lowercase()
    } else {
        folded
    }
}

/// Whether two display names are the same but for case and spacing.
pub fn same_app_name(a: &str, b: &str) -> bool {
    exact(a) == exact(b)
}

fn valid_bundle_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_BUNDLE_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn text<'a>(row: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| row.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn clean(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Reads one app row; `None` when it names no usable ID.
pub fn parse_app(row: &Value) -> Option<InstalledApp> {
    let bundle_id = text(
        row,
        &["bundleId", "bundleIdentifier", "packageName", "package"],
    )
    .filter(|id| valid_bundle_id(id))?
    .to_owned();
    let name = text(row, &["name", "displayName", "label"])
        .map(clean)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| bundle_id.clone());
    let flag = |key: &str| row.get(key).and_then(Value::as_bool);
    let kind = match text(row, &["appType"]) {
        Some(t) if t.eq_ignore_ascii_case("system") => Some(AppKind::System),
        Some(t) if t.eq_ignore_ascii_case("user") => Some(AppKind::User),
        _ => flag("isSystem")
            .or_else(|| flag("isFirstParty"))
            .map(|system| {
                if system {
                    AppKind::System
                } else {
                    AppKind::User
                }
            }),
    };
    Some(InstalledApp {
        bundle_id,
        name,
        version: text(row, &["version"]).map(clean),
        kind,
        hidden: flag("isHidden") == Some(true),
    })
}

/// Reads a `list_apps` answer; `None` when it carries no list. A row that cannot be read, or a
/// list cut by the sidecar, leaves the catalog incomplete.
pub fn parse_app_list(answer: &Value) -> Option<AppCatalog> {
    let rows = answer
        .get("apps")
        .and_then(Value::as_array)
        .or_else(|| answer.as_array())?;
    let mut apps: Vec<InstalledApp> = rows.iter().filter_map(parse_app).collect();
    let complete =
        apps.len() == rows.len() && answer.get("truncated").and_then(Value::as_bool) != Some(true);
    apps.sort_by(|a, b| (fold(&a.name), &a.bundle_id).cmp(&(fold(&b.name), &b.bundle_id)));
    apps.dedup_by(|a, b| a.bundle_id == b.bundle_id);
    Some(AppCatalog { apps, complete })
}

impl AliasGroup {
    /// The group `query` names, read as its exact name.
    fn named(query: &str) -> Option<&'static AliasGroup> {
        ALIASES
            .iter()
            .find(|group| group.names.iter().any(|name| same_app_name(name, query)))
    }

    fn covers(&self, app: &InstalledApp) -> bool {
        self.ids
            .iter()
            .any(|id| app.bundle_id.eq_ignore_ascii_case(id))
            || (!app.hidden && self.names.iter().any(|name| same_app_name(name, &app.name)))
    }
}

fn within_edits(a: &str, b: &str, max: usize) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max {
        return false;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substituted = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = substituted.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()] <= max
}

fn is_near(query: &str, name: &str) -> bool {
    let max = match query.chars().count() {
        0..=3 => return false,
        4..=7 => 1,
        _ => 2,
    };
    within_edits(query, name, max)
}

impl AppCatalog {
    fn select(&self, keep: impl Fn(&InstalledApp) -> bool) -> Vec<InstalledApp> {
        self.apps.iter().filter(|app| keep(app)).cloned().collect()
    }

    /// The app `query` selects. Every app counts for uniqueness, protected ones included.
    pub fn lookup(&self, query: &str) -> AppLookup {
        let query = query.trim();
        let folded = fold(query);
        if folded.is_empty() {
            return AppLookup::NotFound(Vec::new());
        }
        if let Some(app) = self
            .apps
            .iter()
            .find(|app| app.bundle_id.eq_ignore_ascii_case(query))
        {
            return AppLookup::Match {
                app: app.clone(),
                matched_by: "bundle_id",
            };
        }
        let group = AliasGroup::named(query);
        let named = |hidden: bool| {
            self.select(|app| app.hidden == hidden && same_app_name(&app.name, query))
        };
        let aliased = self.select(|app| group.is_some_and(|group| group.covers(app)));
        // A looser match is the only one just when the whole list was seen.
        let loose = if self.complete {
            self.select(|app| !app.hidden && fold(&app.name) == folded)
        } else {
            Vec::new()
        };
        let prefixed = if self.complete && folded.chars().count() >= 2 {
            self.select(|app| !app.hidden && fold(&app.name).starts_with(&folded))
        } else {
            Vec::new()
        };
        for (matched_by, mut hits) in [
            ("name", named(false)),
            ("alias", aliased),
            ("name", named(true)),
            ("name", loose),
            ("prefix", prefixed),
        ] {
            match hits.len() {
                0 => {}
                1 => {
                    return AppLookup::Match {
                        app: hits.remove(0),
                        matched_by,
                    };
                }
                _ => {
                    hits.truncate(MAX_APP_CANDIDATES);
                    return AppLookup::Ambiguous(hits);
                }
            }
        }
        let mut close = self.search(query);
        close.truncate(MAX_APP_CANDIDATES);
        AppLookup::NotFound(close)
    }

    /// Visible apps whose name, alias or ID relates to `query`, closest first.
    pub fn search(&self, query: &str) -> Vec<InstalledApp> {
        let folded = fold(query);
        if folded.is_empty() {
            return Vec::new();
        }
        let group = AliasGroup::named(query);
        let id_part = query.trim().to_ascii_lowercase();
        let rank = |app: &InstalledApp| {
            let name = fold(&app.name);
            let aliased = group.is_some_and(|group| group.covers(app));
            if name == folded || aliased {
                Some(0)
            } else if name.starts_with(&folded) {
                Some(1)
            } else if name.contains(&folded) {
                Some(2)
            } else if app.bundle_id.to_ascii_lowercase().contains(&id_part) {
                Some(3)
            } else {
                is_near(&folded, &name).then_some(4)
            }
        };
        let mut hits: Vec<(u8, &InstalledApp)> = self
            .apps
            .iter()
            .filter(|app| !app.hidden)
            .filter_map(|app| rank(app).map(|r| (r, app)))
            .collect();
        hits.sort_by_key(|(r, _)| *r);
        hits.into_iter().map(|(_, app)| app.clone()).collect()
    }
}

#[cfg(test)]
#[path = "app_catalog_tests.rs"]
mod tests;
