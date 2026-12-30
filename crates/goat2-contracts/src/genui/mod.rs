//! Declarative GenUI Interactive Card Protocol (PRD Part 6).
//!
//! Strictly zero-egress, CSP-safe declarative UI card specification shared between
//! `goat2-contracts`, `@goat2/client`, and the web renderer.
//!
//! - 22 declarative node types ([GenUiNode])
//! - 5 state bindings ([GenUiStateBinding])
//! - 8 typed intents ([GenUiIntent])

use std::collections::BTreeMap;

#[cfg(goat2_contract_schema)]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[cfg(goat2_contract_schema)]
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
#[cfg(goat2_contract_schema)]
pub const GENUI_NODE_TYPE_COUNT: usize = 22;
/// Exact count of supported declarative GenUI state binding kinds.
#[cfg(goat2_contract_schema)]
pub const GENUI_STATE_BINDING_COUNT: usize = 5;
/// Exact count of supported declarative GenUI typed intent kinds.
#[cfg(goat2_contract_schema)]
pub const GENUI_INTENT_KIND_COUNT: usize = 8;

/// Scalar value stored in local GenUI card state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(untagged)]
pub enum GenUiStateValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    StringList(Vec<String>),
}

/// Top-level declarative GenUI Interactive Card document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiSpacing {
    Compact,
    Default,
    Relaxed,
}

/// Closed flex direction token for `stack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiDirection {
    Vertical,
    Horizontal,
}

/// Closed cross-axis alignment token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiAlign {
    Start,
    Center,
    End,
    Stretch,
}

/// Closed main-axis justification token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiJustify {
    Start,
    Center,
    End,
    Between,
}

/// Closed semantic tone token (`FE-COLOR-RESTRAINT-01`: neutral default, signal only when semantic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiTone {
    Neutral,
    Muted,
    Info,
    Danger,
}

/// Closed button visual variant token (`primary` = monochrome ink keycap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Closed text presentation style token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiTextStyle {
    Body,
    Muted,
    Caption,
    Mono,
}

/// Closed list display style token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiListStyle {
    Unordered,
    Ordered,
    Checklist,
}

/// One tab pane inside a `tabs` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GenUiTabItem {
    pub id: String,
    pub label: String,
    pub children: Vec<GenUiNode>,
}

/// One key/value entry inside a `key_value` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GenUiKeyValueItem {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mono: Option<bool>,
}

/// One column header in a `table` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GenUiListItem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

/// One choice option for `select` or `radio_group`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GenUiSelectOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// All 22 declarative GenUI interactive card node types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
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

impl GenUiNode {
    pub fn id(&self) -> &String {
        match self {
            Self::Stack { id, .. }
            | Self::Grid { id, .. }
            | Self::Section { id, .. }
            | Self::Divider { id, .. }
            | Self::Spacer { id, .. }
            | Self::Tabs { id, .. }
            | Self::Heading { id, .. }
            | Self::Text { id, .. }
            | Self::Badge { id, .. }
            | Self::Metric { id, .. }
            | Self::KeyValue { id, .. }
            | Self::Table { id, .. }
            | Self::Code { id, .. }
            | Self::Progress { id, .. }
            | Self::Callout { id, .. }
            | Self::List { id, .. }
            | Self::Button { id, .. }
            | Self::TextInput { id, .. }
            | Self::Select { id, .. }
            | Self::Toggle { id, .. }
            | Self::Slider { id, .. }
            | Self::RadioGroup { id, .. } => id,
        }
    }
}

/// Closed predicate operators for conditional state bindings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GenUiConditionOp {
    Truthy,
    Falsy,
    Equals,
    NotEquals,
}

/// Closed deterministic pure operations for `computed` state bindings (zero eval).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(goat2_contract_schema, derive(TS, JsonSchema))]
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

mod validate;
pub use validate::{GenUiValidationError, validate_genui_card, validate_genui_relative_path};

#[cfg(all(test, goat2_contract_schema))]
mod tests;
