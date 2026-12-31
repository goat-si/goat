//! `ui.sidebar`: what an app shows in the sidebar, as rows GOAT draws or as a small page of its own.

use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::rules::{is_page, plain};
use super::{GoatAppInvalid, GoatAppManifest, invalid};

const MAX_ITEMS: usize = 100;
/// All rows of an app together, counted as a window counts them.
const MAX_ITEMS_CHARS: usize = 64 * 1024;
const PANEL_HEIGHT: std::ops::RangeInclusive<f64> = 56.0..=240.0;
/// The largest integer a window reads exactly.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatAppSidebarMode {
    #[default]
    Declarative,
    MicroFrame,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSidebar {
    #[serde(default)]
    pub mode: GoatAppSidebarMode,
    /// The rows until the app sends others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<GoatAppSidebarItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<GoatAppSidebarAction>,
    /// The page of a `micro_frame`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Pixels, at most 240.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "panel_height"
    )]
    pub height: Option<u32>,
}

fn panel_height<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let height = Option::<f64>::deserialize(d)?;
    Ok(height.map(|h| h.clamp(*PANEL_HEIGHT.start(), *PANEL_HEIGHT.end()) as u32))
}

/// The button of a list of rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSidebarAction {
    /// One of the app's own tools.
    pub tool: String,
    pub label: String,
    #[serde(default)]
    pub icon: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSidebarItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dot_color: Option<GoatAppDotColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_slot: Option<GoatAppItemSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatAppDotColor {
    Neutral,
    Accent,
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatAppItemSlot {
    RightDock,
    Tab,
}

/// The rules of a list of rows, whoever sends it. A window shows no list that breaks one.
pub fn check_sidebar_items(items: &[GoatAppSidebarItem]) -> Result<(), GoatAppInvalid> {
    let chars = |text: &str| text.encode_utf16().count();
    let short = |text: &Option<String>, max| text.as_deref().is_none_or(|t| chars(t) <= max);
    let mut ids = BTreeSet::new();
    let mut size = 0;
    for item in items {
        size += chars(&serde_json::json!(item).to_string());
        if item.id.trim().is_empty() || chars(&item.id) > 128 || !ids.insert(&item.id) {
            return invalid("sidebar rows need distinct ids of at most 128 characters");
        }
        if item.title.trim().is_empty()
            || chars(&item.title) > 200
            || !short(&item.subtitle, 300)
            || !short(&item.timestamp, 32)
            || item.badge_count.is_some_and(|n| n > MAX_SAFE_INTEGER)
        {
            return invalid(format!("the sidebar row {} is not valid", item.id));
        }
    }
    if items.len() > MAX_ITEMS || size > MAX_ITEMS_CHARS {
        return invalid(format!("a sidebar has at most {MAX_ITEMS} rows and 64 KiB"));
    }
    Ok(())
}

impl GoatAppManifest {
    pub fn sidebar(&self) -> Option<&GoatAppSidebar> {
        self.ui.as_ref()?.sidebar.as_ref()
    }

    /// The page the app shows in the sidebar.
    pub fn sidebar_page(&self) -> Option<&str> {
        let panel = |s: &&GoatAppSidebar| s.mode == GoatAppSidebarMode::MicroFrame;
        self.sidebar().filter(panel)?.entry.as_deref()
    }

    pub(super) fn validate_sidebar(&self, sidebar: &GoatAppSidebar) -> Result<(), GoatAppInvalid> {
        if sidebar.mode == GoatAppSidebarMode::MicroFrame
            && !sidebar.entry.as_deref().is_some_and(is_page)
        {
            return invalid("ui.sidebar.entry must be a relative path to an .html file");
        }
        if let Some(action) = &sidebar.action {
            if !self.tools().iter().any(|tool| tool.name == action.tool) {
                return invalid(format!(
                    "ui.sidebar.action.tool {} is not in mcp.tools",
                    action.tool
                ));
            }
            if action.label.trim().is_empty() {
                return invalid("ui.sidebar.action.label is empty");
            }
            plain("ui.sidebar.action.label", &action.label, 80)?;
            plain("ui.sidebar.action.icon", &action.icon, 64)?;
        }
        check_sidebar_items(&sidebar.items)
    }
}
