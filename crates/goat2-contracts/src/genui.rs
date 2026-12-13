//! Declarative GenUI Interactive Card Protocol (PRD Part 6).
//!
//! Strictly zero-egress, CSP-safe declarative UI card specification shared between
//! `goat2-contracts`, `@goat2/client`, and the web renderer.
//!
//! - 22 declarative node types ([GenUiNode])
//! - 5 state bindings ([GenUiStateBinding])
//! - 8 typed intents ([GenUiIntent])

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Current wire protocol version for declarative GenUI interactive cards.
pub const GENUI_CARD_PROTOCOL_VERSION: u32 = 1;
/// Hard byte ceiling for a serialized GenUI card payload (64 KiB).
pub const MAX_GENUI_CARD_BYTES: usize = 65_536;
/// Maximum total nodes in a single card tree.
pub const MAX_GENUI_NODES: usize = 256;
/// Maximum nesting depth of nodes (root = depth 1).
pub const MAX_GENUI_DEPTH: usize = 8;
/// Maximum number of declarative state bindings per card.
pub const MAX_GENUI_BINDINGS: usize = 128;
/// Maximum number of typed intents declared per card.
pub const MAX_GENUI_INTENTS: usize = 64;
/// Maximum number of initial state entries per card.
pub const MAX_GENUI_STATE_ENTRIES: usize = 128;
/// Maximum character length of a single text/code/template field.
pub const MAX_GENUI_STRING_CHARS: usize = 4_096;
/// Maximum rows in a table or items in a list/select/radio/key-value node.
pub const MAX_GENUI_COLLECTION_ITEMS: usize = 100;

/// Exact count of supported declarative GenUI node types.
pub const GENUI_NODE_TYPE_COUNT: usize = 22;
/// Exact count of supported declarative GenUI state binding kinds.
pub const GENUI_STATE_BINDING_COUNT: usize = 5;
/// Exact count of supported declarative GenUI typed intent kinds.
pub const GENUI_INTENT_KIND_COUNT: usize = 8;

/// Scalar value stored in local GenUI card state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum GenUiStateValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    StringList(Vec<String>),
}

/// Top-level declarative GenUI Interactive Card document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenUiCardSpec {
    pub version: u32,
    pub card_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub root: GenUiNode,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub initial_state: BTreeMap<String, GenUiStateValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<GenUiStateBinding>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub intents: BTreeMap<String, GenUiIntent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissible: Option<bool>,
}

/// Closed layout spacing token (no raw pixel/CSS injection).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiSpacing {
    Compact,
    Default,
    Relaxed,
}

/// Closed flex direction token for `stack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiDirection {
    Vertical,
    Horizontal,
}

/// Closed cross-axis alignment token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiAlign {
    Start,
    Center,
    End,
    Stretch,
}

/// Closed main-axis justification token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiJustify {
    Start,
    Center,
    End,
    Between,
}

/// Closed semantic tone token (`FE-COLOR-RESTRAINT-01`: neutral default, signal only when semantic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiTone {
    Neutral,
    Muted,
    Info,
    Danger,
}

/// Closed button visual variant token (`primary` = monochrome ink keycap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Closed text presentation style token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiTextStyle {
    Body,
    Muted,
    Caption,
    Mono,
}

/// Closed list display style token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiListStyle {
    Unordered,
    Ordered,
    Checklist,
}

/// One tab pane inside a `tabs` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenUiTabItem {
    pub id: String,
    pub label: String,
    pub children: Vec<GenUiNode>,
}

/// One key/value entry inside a `key_value` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenUiKeyValueItem {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mono: Option<bool>,
}

/// One column header in a `table` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenUiTableColumn {
    pub key: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<GenUiAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeric: Option<bool>,
}

/// One item in a `list` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenUiListItem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

/// One choice option for `select` or `radio_group`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenUiSelectOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// All 22 declarative GenUI interactive card node types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GenUiNode {
    // --- Layout & Structure (6) ---
    /// 1. Flex container stacking children vertically or horizontally.
    #[serde(rename_all = "camelCase")]
    Stack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<GenUiDirection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<GenUiSpacing>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<GenUiAlign>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        justify: Option<GenUiJustify>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap: Option<bool>,
        children: Vec<GenUiNode>,
    },
    /// 2. Responsive multi-column grid (1..=4 columns).
    #[serde(rename_all = "camelCase")]
    Grid {
        id: String,
        columns: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<GenUiSpacing>,
        children: Vec<GenUiNode>,
    },
    /// 3. Titled section container (optionally collapsible).
    #[serde(rename_all = "camelCase")]
    Section {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        collapsible: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_collapsed: Option<bool>,
        children: Vec<GenUiNode>,
    },
    /// 4. 1px hairline divider with optional label.
    #[serde(rename_all = "camelCase")]
    Divider {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// 5. Explicit spacing token element.
    #[serde(rename_all = "camelCase")]
    Spacer {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<GenUiSpacing>,
    },
    /// 6. Tabbed container switched via local card state.
    #[serde(rename_all = "camelCase")]
    Tabs {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state_key: Option<String>,
        tabs: Vec<GenUiTabItem>,
    },

    // --- Typography & Data Display (10) ---
    /// 7. Section or card heading (level 1..=3).
    #[serde(rename_all = "camelCase")]
    Heading {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<u8>,
    },
    /// 8. Plain text block (zero HTML).
    #[serde(rename_all = "camelCase")]
    Text {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<GenUiTextStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<GenUiTone>,
    },
    /// 9. Compact semantic badge/pill.
    #[serde(rename_all = "camelCase")]
    Badge {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<GenUiTone>,
    },
    /// 10. Single numeric/status KPI metric with tabular-nums.
    #[serde(rename_all = "camelCase")]
    Metric {
        id: String,
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// 11. Structured key/value pairs list.
    #[serde(rename_all = "camelCase")]
    KeyValue {
        id: String,
        items: Vec<GenUiKeyValueItem>,
    },
    /// 12. Declarative read-only data table with tabular-nums.
    #[serde(rename_all = "camelCase")]
    Table {
        id: String,
        columns: Vec<GenUiTableColumn>,
        rows: Vec<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// 13. Monospace code snippet with optional copy action.
    #[serde(rename_all = "camelCase")]
    Code {
        id: String,
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copyable: Option<bool>,
    },
    /// 14. Determinate progress bar (0..=100).
    #[serde(rename_all = "camelCase")]
    Progress {
        id: String,
        value: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// 15. Full-bordered notice callout (zero side-accent stripes).
    #[serde(rename_all = "camelCase")]
    Callout {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<GenUiTone>,
    },
    /// 16. Ordered, unordered, or checklist items.
    #[serde(rename_all = "camelCase")]
    List {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<GenUiListStyle>,
        items: Vec<GenUiListItem>,
    },

    // --- Interactive Controls (6) ---
    /// 17. Interactive button triggering a named typed intent.
    #[serde(rename_all = "camelCase")]
    Button {
        id: String,
        label: String,
        intent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variant: Option<GenUiButtonVariant>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disabled: Option<bool>,
    },
    /// 18. Single-line or multi-line plain text input bound to card state.
    #[serde(rename_all = "camelCase")]
    TextInput {
        id: String,
        label: String,
        state_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        multiline: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit_intent_id: Option<String>,
    },
    /// 19. Option selector dropdown bound to card state.
    #[serde(rename_all = "camelCase")]
    Select {
        id: String,
        label: String,
        state_key: String,
        options: Vec<GenUiSelectOption>,
    },
    /// 20. Boolean toggle switch bound to card state.
    #[serde(rename_all = "camelCase")]
    Toggle {
        id: String,
        label: String,
        state_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// 21. Numeric range slider bound to card state.
    #[serde(rename_all = "camelCase")]
    Slider {
        id: String,
        label: String,
        state_key: String,
        min: f64,
        max: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// 22. Mutually exclusive radio group bound to card state.
    #[serde(rename_all = "camelCase")]
    RadioGroup {
        id: String,
        label: String,
        state_key: String,
        options: Vec<GenUiSelectOption>,
    },
}

/// Closed predicate operators for conditional state bindings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiConditionOp {
    Truthy,
    Falsy,
    Equals,
    NotEquals,
}

/// Closed deterministic pure operations for `computed` state bindings (zero eval).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenUiComputedOp {
    Count,
    Sum,
    Join,
    Not,
    Equals,
    Gt,
    Lt,
}

/// All 5 declarative GenUI state binding kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GenUiStateBinding {
    /// 1. Two-way value binding between a node and a state key.
    #[serde(rename_all = "camelCase")]
    Value {
        node_id: String,
        state_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_value: Option<GenUiStateValue>,
    },
    /// 2. Conditional node visibility driven by a state predicate.
    #[serde(rename_all = "camelCase")]
    Visibility {
        node_id: String,
        state_key: String,
        op: GenUiConditionOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_to: Option<GenUiStateValue>,
    },
    /// 3. Conditional disabled state for an interactive control.
    #[serde(rename_all = "camelCase")]
    Disabled {
        node_id: String,
        state_key: String,
        op: GenUiConditionOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_to: Option<GenUiStateValue>,
    },
    /// 4. Safe plain-text template interpolation (`{{key}}`) into a display node.
    #[serde(rename_all = "camelCase")]
    TextTemplate { node_id: String, template: String },
    /// 5. Pure deterministic derived state value computed from source state keys.
    #[serde(rename_all = "camelCase")]
    Computed {
        target_key: String,
        op: GenUiComputedOp,
        source_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        separator: Option<String>,
    },
}

/// All 8 declarative GenUI typed intents (user-gesture gated, zero auto-execution).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GenUiIntent {
    /// 1. Sends a rendered plain-text follow-up prompt to the active thread.
    #[serde(rename_all = "camelCase")]
    SendPrompt { prompt_template: String },
    /// 2. Submits selected bound card state keys as a structured follow-up message.
    #[serde(rename_all = "camelCase")]
    SubmitForm {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        fields: Vec<String>,
    },
    /// 3. Updates a single local card state key.
    #[serde(rename_all = "camelCase")]
    SetState {
        state_key: String,
        value: GenUiStateValue,
    },
    /// 4. Resets local card state to `initialState`.
    #[serde(rename_all = "camelCase")]
    ResetState {},
    /// 5. Copies plain text (with safe `{{key}}` interpolation) to the clipboard on click.
    #[serde(rename_all = "camelCase")]
    CopyText { text_template: String },
    /// 6. Opens a validated workspace-relative file path in the viewer panel.
    #[serde(rename_all = "camelCase")]
    OpenFile {
        relative_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    /// 7. Proposes a shell command to the thread/composer for explicit user review (never executes).
    #[serde(rename_all = "camelCase")]
    RunCommandProposal {
        command_template: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rationale: Option<String>,
    },
    /// 8. Dismisses or collapses the interactive card locally.
    #[serde(rename_all = "camelCase")]
    Dismiss {},
}

/// Validation failure returned by [validate_genui_card].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenUiValidationError {
    pub code: &'static str,
    pub message: String,
}

impl GenUiValidationError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for GenUiValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for GenUiValidationError {}

const FORBIDDEN_STATE_KEYS: [&str; 6] = [
    "__proto__",
    "constructor",
    "prototype",
    "tostring",
    "valueof",
    "hasownproperty",
];

const EGRESS_AND_SCRIPT_MARKERS: [&str; 14] = [
    "http://",
    "https://",
    "javascript:",
    "vbscript:",
    "data:",
    "blob:",
    "file:",
    "about:",
    "url(",
    "@import",
    "<script",
    "<iframe",
    "<object",
    "<embed",
];

fn validate_identifier(kind: &str, value: &str) -> Result<(), GenUiValidationError> {
    if value.is_empty() || value.len() > 64 {
        return Err(GenUiValidationError::new(
            "invalid_identifier",
            format!("{kind} must be 1..=64 ASCII characters"),
        ));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(GenUiValidationError::new(
            "invalid_identifier",
            format!("{kind} contains disallowed characters"),
        ));
    }
    let lower = value.to_ascii_lowercase();
    if FORBIDDEN_STATE_KEYS.contains(&lower.as_str()) {
        return Err(GenUiValidationError::new(
            "forbidden_key",
            format!("{kind} uses a forbidden key: {value}"),
        ));
    }
    Ok(())
}

fn validate_zero_egress_text(field: &str, value: &str) -> Result<(), GenUiValidationError> {
    if value.chars().count() > MAX_GENUI_STRING_CHARS {
        return Err(GenUiValidationError::new(
            "string_too_long",
            format!("{field} exceeds {MAX_GENUI_STRING_CHARS} characters"),
        ));
    }
    if value.contains('\0') {
        return Err(GenUiValidationError::new(
            "invalid_control_char",
            format!("{field} contains a NUL byte"),
        ));
    }
    let lower = value.to_ascii_lowercase();
    for marker in EGRESS_AND_SCRIPT_MARKERS {
        if lower.contains(marker) {
            return Err(GenUiValidationError::new(
                "egress_or_script_blocked",
                format!("{field} contains disallowed token `{marker}`"),
            ));
        }
    }
    if lower.contains("//") && (lower.starts_with("//") || lower.contains(" //")) {
        return Err(GenUiValidationError::new(
            "egress_or_script_blocked",
            format!("{field} contains protocol-relative URL marker"),
        ));
    }
    Ok(())
}

/// Validates that an `open_file` path is strictly workspace-relative with no traversal.
pub fn validate_genui_relative_path(path: &str) -> Result<(), GenUiValidationError> {
    if path.is_empty() || path.len() > 512 {
        return Err(GenUiValidationError::new(
            "invalid_path",
            "relativePath must be 1..=512 bytes",
        ));
    }
    if path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(GenUiValidationError::new(
            "invalid_path",
            "relativePath contains control characters",
        ));
    }
    let normalized = path.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    if normalized.starts_with('/')
        || normalized.starts_with("//")
        || lower.starts_with("file:")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err(GenUiValidationError::new(
            "unsafe_path",
            "relativePath must be workspace-relative",
        ));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(GenUiValidationError::new(
            "unsafe_path",
            "relativePath cannot specify a drive letter",
        ));
    }
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(GenUiValidationError::new(
                "unsafe_path",
                "relativePath cannot contain empty, `.`, or `..` segments",
            ));
        }
    }
    Ok(())
}

fn validate_state_value(field: &str, value: &GenUiStateValue) -> Result<(), GenUiValidationError> {
    match value {
        GenUiStateValue::Null | GenUiStateValue::Bool(_) => Ok(()),
        GenUiStateValue::Number(n) => {
            if n.is_finite() {
                Ok(())
            } else {
                Err(GenUiValidationError::new(
                    "invalid_number",
                    format!("{field} must be finite"),
                ))
            }
        }
        GenUiStateValue::String(s) => validate_zero_egress_text(field, s),
        GenUiStateValue::StringList(list) => {
            if list.len() > MAX_GENUI_COLLECTION_ITEMS {
                return Err(GenUiValidationError::new(
                    "collection_too_large",
                    format!("{field} exceeds {MAX_GENUI_COLLECTION_ITEMS} items"),
                ));
            }
            for item in list {
                validate_zero_egress_text(field, item)?;
            }
            Ok(())
        }
    }
}

fn validate_node(
    node: &GenUiNode,
    depth: usize,
    node_count: &mut usize,
    intents: &BTreeMap<String, GenUiIntent>,
) -> Result<(), GenUiValidationError> {
    if depth > MAX_GENUI_DEPTH {
        return Err(GenUiValidationError::new(
            "max_depth_exceeded",
            format!("node depth exceeds {MAX_GENUI_DEPTH}"),
        ));
    }
    *node_count += 1;
    if *node_count > MAX_GENUI_NODES {
        return Err(GenUiValidationError::new(
            "max_nodes_exceeded",
            format!("node count exceeds {MAX_GENUI_NODES}"),
        ));
    }

    match node {
        GenUiNode::Stack { id, children, .. } => {
            validate_identifier("node.id", id)?;
            for child in children {
                validate_node(child, depth + 1, node_count, intents)?;
            }
        }
        GenUiNode::Grid {
            id,
            columns,
            children,
            ..
        } => {
            validate_identifier("node.id", id)?;
            if *columns == 0 || *columns > 4 {
                return Err(GenUiValidationError::new(
                    "invalid_grid_columns",
                    "grid.columns must be 1..=4",
                ));
            }
            for child in children {
                validate_node(child, depth + 1, node_count, intents)?;
            }
        }
        GenUiNode::Section {
            id,
            title,
            children,
            ..
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("section.title", title)?;
            for child in children {
                validate_node(child, depth + 1, node_count, intents)?;
            }
        }
        GenUiNode::Divider { id, label } => {
            validate_identifier("node.id", id)?;
            if let Some(text) = label {
                validate_zero_egress_text("divider.label", text)?;
            }
        }
        GenUiNode::Spacer { id, .. } => {
            validate_identifier("node.id", id)?;
        }
        GenUiNode::Tabs {
            id,
            state_key,
            tabs,
        } => {
            validate_identifier("node.id", id)?;
            if let Some(key) = state_key {
                validate_identifier("tabs.stateKey", key)?;
            }
            if tabs.is_empty() || tabs.len() > 12 {
                return Err(GenUiValidationError::new(
                    "invalid_tabs",
                    "tabs must contain 1..=12 tab items",
                ));
            }
            for tab in tabs {
                validate_identifier("tab.id", &tab.id)?;
                validate_zero_egress_text("tab.label", &tab.label)?;
                for child in &tab.children {
                    validate_node(child, depth + 1, node_count, intents)?;
                }
            }
        }
        GenUiNode::Heading { id, text, level } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("heading.text", text)?;
            if let Some(lvl) = level
                && !(1..=3).contains(lvl)
            {
                return Err(GenUiValidationError::new(
                    "invalid_heading_level",
                    "heading.level must be 1..=3",
                ));
            }
        }
        GenUiNode::Text { id, text, .. } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("text.text", text)?;
        }
        GenUiNode::Badge { id, label, .. } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("badge.label", label)?;
        }
        GenUiNode::Metric {
            id,
            label,
            value,
            delta,
            unit,
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("metric.label", label)?;
            validate_zero_egress_text("metric.value", value)?;
            if let Some(d) = delta {
                validate_zero_egress_text("metric.delta", d)?;
            }
            if let Some(u) = unit {
                validate_zero_egress_text("metric.unit", u)?;
            }
        }
        GenUiNode::KeyValue { id, items } => {
            validate_identifier("node.id", id)?;
            if items.len() > MAX_GENUI_COLLECTION_ITEMS {
                return Err(GenUiValidationError::new(
                    "collection_too_large",
                    "key_value.items exceeds limit",
                ));
            }
            for item in items {
                validate_zero_egress_text("key_value.key", &item.key)?;
                validate_zero_egress_text("key_value.value", &item.value)?;
            }
        }
        GenUiNode::Table {
            id,
            columns,
            rows,
            caption,
        } => {
            validate_identifier("node.id", id)?;
            if columns.is_empty() || columns.len() > 12 {
                return Err(GenUiValidationError::new(
                    "invalid_table_columns",
                    "table.columns must be 1..=12",
                ));
            }
            if rows.len() > MAX_GENUI_COLLECTION_ITEMS {
                return Err(GenUiValidationError::new(
                    "collection_too_large",
                    "table.rows exceeds limit",
                ));
            }
            if let Some(cap) = caption {
                validate_zero_egress_text("table.caption", cap)?;
            }
            for col in columns {
                validate_identifier("table.column.key", &col.key)?;
                validate_zero_egress_text("table.column.label", &col.label)?;
            }
            for row in rows {
                if row.len() > columns.len() {
                    return Err(GenUiValidationError::new(
                        "invalid_table_row",
                        "table row has more cells than columns",
                    ));
                }
                for cell in row {
                    validate_zero_egress_text("table.cell", cell)?;
                }
            }
        }
        GenUiNode::Code {
            id, code, language, ..
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("code.code", code)?;
            if let Some(lang) = language {
                validate_identifier("code.language", lang)?;
            }
        }
        GenUiNode::Progress {
            id,
            value,
            max,
            label,
        } => {
            validate_identifier("node.id", id)?;
            if !value.is_finite() || *value < 0.0 {
                return Err(GenUiValidationError::new(
                    "invalid_progress",
                    "progress.value must be finite and >= 0",
                ));
            }
            if let Some(m) = max
                && (!m.is_finite() || *m <= 0.0)
            {
                return Err(GenUiValidationError::new(
                    "invalid_progress",
                    "progress.max must be finite and > 0",
                ));
            }
            if let Some(lbl) = label {
                validate_zero_egress_text("progress.label", lbl)?;
            }
        }
        GenUiNode::Callout {
            id, title, body, ..
        } => {
            validate_identifier("node.id", id)?;
            if let Some(t) = title {
                validate_zero_egress_text("callout.title", t)?;
            }
            validate_zero_egress_text("callout.body", body)?;
        }
        GenUiNode::List { id, items, .. } => {
            validate_identifier("node.id", id)?;
            if items.len() > MAX_GENUI_COLLECTION_ITEMS {
                return Err(GenUiValidationError::new(
                    "collection_too_large",
                    "list.items exceeds limit",
                ));
            }
            for item in items {
                validate_zero_egress_text("list.item.text", &item.text)?;
            }
        }
        GenUiNode::Button {
            id,
            label,
            intent_id,
            ..
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("button.label", label)?;
            validate_identifier("button.intentId", intent_id)?;
            if !intents.contains_key(intent_id) {
                return Err(GenUiValidationError::new(
                    "unknown_intent",
                    format!("button `{id}` references unknown intent `{intent_id}`"),
                ));
            }
        }
        GenUiNode::TextInput {
            id,
            label,
            state_key,
            placeholder,
            submit_intent_id,
            ..
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("text_input.label", label)?;
            validate_identifier("text_input.stateKey", state_key)?;
            if let Some(ph) = placeholder {
                validate_zero_egress_text("text_input.placeholder", ph)?;
            }
            if let Some(intent_id) = submit_intent_id {
                validate_identifier("text_input.submitIntentId", intent_id)?;
                if !intents.contains_key(intent_id) {
                    return Err(GenUiValidationError::new(
                        "unknown_intent",
                        format!("text_input `{id}` references unknown intent `{intent_id}`"),
                    ));
                }
            }
        }
        GenUiNode::Select {
            id,
            label,
            state_key,
            options,
        }
        | GenUiNode::RadioGroup {
            id,
            label,
            state_key,
            options,
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("choice.label", label)?;
            validate_identifier("choice.stateKey", state_key)?;
            if options.is_empty() || options.len() > MAX_GENUI_COLLECTION_ITEMS {
                return Err(GenUiValidationError::new(
                    "invalid_options",
                    "choice options must contain 1..=100 entries",
                ));
            }
            for opt in options {
                validate_zero_egress_text("option.value", &opt.value)?;
                validate_zero_egress_text("option.label", &opt.label)?;
                if let Some(desc) = &opt.description {
                    validate_zero_egress_text("option.description", desc)?;
                }
            }
        }
        GenUiNode::Toggle {
            id,
            label,
            state_key,
            description,
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("toggle.label", label)?;
            validate_identifier("toggle.stateKey", state_key)?;
            if let Some(desc) = description {
                validate_zero_egress_text("toggle.description", desc)?;
            }
        }
        GenUiNode::Slider {
            id,
            label,
            state_key,
            min,
            max,
            step,
            unit,
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("slider.label", label)?;
            validate_identifier("slider.stateKey", state_key)?;
            if !min.is_finite() || !max.is_finite() || min >= max {
                return Err(GenUiValidationError::new(
                    "invalid_slider_range",
                    "slider requires finite min < max",
                ));
            }
            if let Some(s) = step
                && (!s.is_finite() || *s <= 0.0)
            {
                return Err(GenUiValidationError::new(
                    "invalid_slider_step",
                    "slider.step must be finite and > 0",
                ));
            }
            if let Some(u) = unit {
                validate_zero_egress_text("slider.unit", u)?;
            }
        }
    }
    Ok(())
}

/// Validates a [GenUiCardSpec] against protocol bounds, zero-egress, CSP, and intent safety rules.
pub fn validate_genui_card(spec: &GenUiCardSpec) -> Result<(), GenUiValidationError> {
    if spec.version != GENUI_CARD_PROTOCOL_VERSION {
        return Err(GenUiValidationError::new(
            "unsupported_version",
            format!("expected version {GENUI_CARD_PROTOCOL_VERSION}"),
        ));
    }
    validate_identifier("cardId", &spec.card_id)?;
    if let Some(title) = &spec.title {
        validate_zero_egress_text("title", title)?;
    }
    if let Some(subtitle) = &spec.subtitle {
        validate_zero_egress_text("subtitle", subtitle)?;
    }
    if spec.initial_state.len() > MAX_GENUI_STATE_ENTRIES {
        return Err(GenUiValidationError::new(
            "too_many_state_entries",
            format!("initialState exceeds {MAX_GENUI_STATE_ENTRIES}"),
        ));
    }
    for (key, value) in &spec.initial_state {
        validate_identifier("initialState.key", key)?;
        validate_state_value("initialState.value", value)?;
    }
    if spec.intents.len() > MAX_GENUI_INTENTS {
        return Err(GenUiValidationError::new(
            "too_many_intents",
            format!("intents exceeds {MAX_GENUI_INTENTS}"),
        ));
    }
    for (id, intent) in &spec.intents {
        validate_identifier("intent.id", id)?;
        match intent {
            GenUiIntent::SendPrompt { prompt_template } => {
                validate_zero_egress_text("send_prompt.promptTemplate", prompt_template)?;
            }
            GenUiIntent::SubmitForm { title, fields } => {
                if let Some(t) = title {
                    validate_zero_egress_text("submit_form.title", t)?;
                }
                if fields.len() > MAX_GENUI_STATE_ENTRIES {
                    return Err(GenUiValidationError::new(
                        "collection_too_large",
                        "submit_form.fields exceeds limit",
                    ));
                }
                for field in fields {
                    validate_identifier("submit_form.field", field)?;
                }
            }
            GenUiIntent::SetState { state_key, value } => {
                validate_identifier("set_state.stateKey", state_key)?;
                validate_state_value("set_state.value", value)?;
            }
            GenUiIntent::ResetState {} | GenUiIntent::Dismiss {} => {}
            GenUiIntent::CopyText { text_template } => {
                validate_zero_egress_text("copy_text.textTemplate", text_template)?;
            }
            GenUiIntent::OpenFile { relative_path, .. } => {
                validate_genui_relative_path(relative_path)?;
            }
            GenUiIntent::RunCommandProposal {
                command_template,
                rationale,
            } => {
                validate_zero_egress_text(
                    "run_command_proposal.commandTemplate",
                    command_template,
                )?;
                if let Some(r) = rationale {
                    validate_zero_egress_text("run_command_proposal.rationale", r)?;
                }
            }
        }
    }
    if spec.bindings.len() > MAX_GENUI_BINDINGS {
        return Err(GenUiValidationError::new(
            "too_many_bindings",
            format!("bindings exceeds {MAX_GENUI_BINDINGS}"),
        ));
    }
    for binding in &spec.bindings {
        match binding {
            GenUiStateBinding::Value {
                node_id,
                state_key,
                default_value,
            } => {
                validate_identifier("binding.nodeId", node_id)?;
                validate_identifier("binding.stateKey", state_key)?;
                if let Some(v) = default_value {
                    validate_state_value("binding.defaultValue", v)?;
                }
            }
            GenUiStateBinding::Visibility {
                node_id,
                state_key,
                compare_to,
                ..
            }
            | GenUiStateBinding::Disabled {
                node_id,
                state_key,
                compare_to,
                ..
            } => {
                validate_identifier("binding.nodeId", node_id)?;
                validate_identifier("binding.stateKey", state_key)?;
                if let Some(v) = compare_to {
                    validate_state_value("binding.compareTo", v)?;
                }
            }
            GenUiStateBinding::TextTemplate { node_id, template } => {
                validate_identifier("binding.nodeId", node_id)?;
                validate_zero_egress_text("binding.template", template)?;
            }
            GenUiStateBinding::Computed {
                target_key,
                source_keys,
                separator,
                ..
            } => {
                validate_identifier("binding.targetKey", target_key)?;
                if source_keys.is_empty() || source_keys.len() > 16 {
                    return Err(GenUiValidationError::new(
                        "invalid_computed_sources",
                        "computed.sourceKeys must contain 1..=16 keys",
                    ));
                }
                for key in source_keys {
                    validate_identifier("binding.sourceKey", key)?;
                }
                if let Some(sep) = separator {
                    validate_zero_egress_text("binding.separator", sep)?;
                }
            }
        }
    }
    let mut node_count = 0usize;
    validate_node(&spec.root, 1, &mut node_count, &spec.intents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_all_features_card() -> GenUiCardSpec {
        let mut initial_state = BTreeMap::new();
        initial_state.insert("query".into(), GenUiStateValue::String("release".into()));
        initial_state.insert("enabled".into(), GenUiStateValue::Bool(true));
        initial_state.insert("count".into(), GenUiStateValue::Number(3.0));
        initial_state.insert("env".into(), GenUiStateValue::String("staging".into()));
        initial_state.insert("tab".into(), GenUiStateValue::String("overview".into()));

        let mut intents = BTreeMap::new();
        intents.insert(
            "send".into(),
            GenUiIntent::SendPrompt {
                prompt_template: "Run check for {{env}}".into(),
            },
        );
        intents.insert(
            "submit".into(),
            GenUiIntent::SubmitForm {
                title: Some("Deploy config".into()),
                fields: vec!["env".into(), "enabled".into()],
            },
        );
        intents.insert(
            "toggle_env".into(),
            GenUiIntent::SetState {
                state_key: "env".into(),
                value: GenUiStateValue::String("prod".into()),
            },
        );
        intents.insert("reset".into(), GenUiIntent::ResetState {});
        intents.insert(
            "copy".into(),
            GenUiIntent::CopyText {
                text_template: "env={{env}}".into(),
            },
        );
        intents.insert(
            "open".into(),
            GenUiIntent::OpenFile {
                relative_path: "crates/goat2-contracts/src/genui.rs".into(),
                line: Some(1),
            },
        );
        intents.insert(
            "propose_cmd".into(),
            GenUiIntent::RunCommandProposal {
                command_template: "cargo test -p goat2-contracts".into(),
                rationale: Some("Verify contract tests".into()),
            },
        );
        intents.insert("dismiss".into(), GenUiIntent::Dismiss {});

        GenUiCardSpec {
            version: GENUI_CARD_PROTOCOL_VERSION,
            card_id: "card-full-22".into(),
            title: Some("Release Readiness".into()),
            subtitle: Some("Interactive declarative card".into()),
            initial_state,
            bindings: vec![
                GenUiStateBinding::Value {
                    node_id: "input-query".into(),
                    state_key: "query".into(),
                    default_value: Some(GenUiStateValue::String(String::new())),
                },
                GenUiStateBinding::Visibility {
                    node_id: "callout-warn".into(),
                    state_key: "enabled".into(),
                    op: GenUiConditionOp::Truthy,
                    compare_to: None,
                },
                GenUiStateBinding::Disabled {
                    node_id: "btn-send".into(),
                    state_key: "enabled".into(),
                    op: GenUiConditionOp::Falsy,
                    compare_to: None,
                },
                GenUiStateBinding::TextTemplate {
                    node_id: "text-summary".into(),
                    template: "Target: {{env}} ({{count}})".into(),
                },
                GenUiStateBinding::Computed {
                    target_key: "total_items".into(),
                    op: GenUiComputedOp::Count,
                    source_keys: vec!["query".into(), "env".into()],
                    separator: None,
                },
            ],
            intents,
            dismissible: Some(true),
            root: GenUiNode::Stack {
                id: "root".into(),
                direction: Some(GenUiDirection::Vertical),
                gap: Some(GenUiSpacing::Default),
                align: Some(GenUiAlign::Stretch),
                justify: Some(GenUiJustify::Start),
                wrap: Some(false),
                children: vec![
                    GenUiNode::Heading {
                        id: "h1".into(),
                        text: "Summary".into(),
                        level: Some(2),
                    },
                    GenUiNode::Text {
                        id: "text-summary".into(),
                        text: "Target".into(),
                        style: Some(GenUiTextStyle::Body),
                        tone: Some(GenUiTone::Neutral),
                    },
                    GenUiNode::Badge {
                        id: "badge-1".into(),
                        label: "Ready".into(),
                        tone: Some(GenUiTone::Info),
                    },
                    GenUiNode::Grid {
                        id: "grid-1".into(),
                        columns: 2,
                        gap: Some(GenUiSpacing::Compact),
                        children: vec![
                            GenUiNode::Metric {
                                id: "metric-1".into(),
                                label: "Suites".into(),
                                value: "22".into(),
                                delta: Some("+4".into()),
                                unit: Some("pass".into()),
                            },
                            GenUiNode::Progress {
                                id: "prog-1".into(),
                                value: 75.0,
                                max: Some(100.0),
                                label: Some("Coverage".into()),
                            },
                        ],
                    },
                    GenUiNode::Divider {
                        id: "div-1".into(),
                        label: Some("Details".into()),
                    },
                    GenUiNode::Spacer {
                        id: "sp-1".into(),
                        size: Some(GenUiSpacing::Compact),
                    },
                    GenUiNode::Section {
                        id: "sec-1".into(),
                        title: "Metadata".into(),
                        collapsible: Some(true),
                        default_collapsed: Some(false),
                        children: vec![
                            GenUiNode::KeyValue {
                                id: "kv-1".into(),
                                items: vec![GenUiKeyValueItem {
                                    key: "Crate".into(),
                                    value: "goat2-contracts".into(),
                                    mono: Some(true),
                                }],
                            },
                            GenUiNode::Table {
                                id: "tbl-1".into(),
                                columns: vec![
                                    GenUiTableColumn {
                                        key: "name".into(),
                                        label: "Check".into(),
                                        align: Some(GenUiAlign::Start),
                                        numeric: Some(false),
                                    },
                                    GenUiTableColumn {
                                        key: "ms".into(),
                                        label: "Time".into(),
                                        align: Some(GenUiAlign::End),
                                        numeric: Some(true),
                                    },
                                ],
                                rows: vec![vec!["contracts".into(), "120".into()]],
                                caption: Some("Gate timing".into()),
                            },
                            GenUiNode::Code {
                                id: "code-1".into(),
                                code: "cargo test -p goat2-contracts".into(),
                                language: Some("bash".into()),
                                copyable: Some(true),
                            },
                            GenUiNode::Callout {
                                id: "callout-warn".into(),
                                title: Some("Zero egress".into()),
                                body: "Rendered natively without iframes or network calls.".into(),
                                tone: Some(GenUiTone::Neutral),
                            },
                            GenUiNode::List {
                                id: "list-1".into(),
                                style: Some(GenUiListStyle::Checklist),
                                items: vec![GenUiListItem {
                                    text: "All 22 nodes validated".into(),
                                    checked: Some(true),
                                }],
                            },
                        ],
                    },
                    GenUiNode::Tabs {
                        id: "tabs-1".into(),
                        state_key: Some("tab".into()),
                        tabs: vec![GenUiTabItem {
                            id: "overview".into(),
                            label: "Controls".into(),
                            children: vec![
                                GenUiNode::TextInput {
                                    id: "input-query".into(),
                                    label: "Notes".into(),
                                    state_key: "query".into(),
                                    placeholder: Some("Enter notes".into()),
                                    multiline: Some(false),
                                    submit_intent_id: Some("send".into()),
                                },
                                GenUiNode::Select {
                                    id: "sel-env".into(),
                                    label: "Environment".into(),
                                    state_key: "env".into(),
                                    options: vec![
                                        GenUiSelectOption {
                                            value: "staging".into(),
                                            label: "Staging".into(),
                                            description: None,
                                        },
                                        GenUiSelectOption {
                                            value: "prod".into(),
                                            label: "Production".into(),
                                            description: None,
                                        },
                                    ],
                                },
                                GenUiNode::Toggle {
                                    id: "tog-1".into(),
                                    label: "Enable checks".into(),
                                    state_key: "enabled".into(),
                                    description: Some("Require green gates".into()),
                                },
                                GenUiNode::Slider {
                                    id: "sld-1".into(),
                                    label: "Retries".into(),
                                    state_key: "count".into(),
                                    min: 0.0,
                                    max: 10.0,
                                    step: Some(1.0),
                                    unit: Some("x".into()),
                                },
                                GenUiNode::RadioGroup {
                                    id: "rad-1".into(),
                                    label: "Mode".into(),
                                    state_key: "env".into(),
                                    options: vec![GenUiSelectOption {
                                        value: "staging".into(),
                                        label: "Staging".into(),
                                        description: Some("Safe default".into()),
                                    }],
                                },
                                GenUiNode::Button {
                                    id: "btn-send".into(),
                                    label: "Run Check".into(),
                                    intent_id: "send".into(),
                                    variant: Some(GenUiButtonVariant::Primary),
                                    disabled: Some(false),
                                },
                            ],
                        }],
                    },
                ],
            },
        }
    }

    #[test]
    fn validates_and_roundtrips_all_22_nodes_5_bindings_8_intents() {
        let card = sample_all_features_card();
        assert_eq!(card.bindings.len(), GENUI_STATE_BINDING_COUNT);
        assert_eq!(card.intents.len(), GENUI_INTENT_KIND_COUNT);
        validate_genui_card(&card).expect("valid card");
        let encoded = serde_json::to_string(&card).expect("serialize");
        let decoded: GenUiCardSpec = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, card);
    }

    #[test]
    fn rejects_egress_scripts_path_traversal_and_prototype_pollution() {
        let mut card = sample_all_features_card();
        card.title = Some("See https://evil.example/pixel.png".into());
        assert_eq!(
            validate_genui_card(&card).unwrap_err().code,
            "egress_or_script_blocked"
        );

        let mut script_card = sample_all_features_card();
        script_card.subtitle = Some("<script>alert(1)</script>".into());
        assert_eq!(
            validate_genui_card(&script_card).unwrap_err().code,
            "egress_or_script_blocked"
        );

        let mut traversal_card = sample_all_features_card();
        traversal_card.intents.insert(
            "open".into(),
            GenUiIntent::OpenFile {
                relative_path: "../etc/passwd".into(),
                line: None,
            },
        );
        assert_eq!(
            validate_genui_card(&traversal_card).unwrap_err().code,
            "unsafe_path"
        );

        let mut proto_card = sample_all_features_card();
        proto_card
            .initial_state
            .insert("__proto__".into(), GenUiStateValue::Bool(true));
        assert_eq!(
            validate_genui_card(&proto_card).unwrap_err().code,
            "forbidden_key"
        );
    }
}
