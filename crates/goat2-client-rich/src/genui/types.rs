//! Pure Layer-0 GenUI v1 wire schema types matching `crates/goat2-contracts/src/genui/mod.rs`
//! byte-for-byte on JSON wire representation (22 nodes, 5 state bindings, 8 typed intents).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

/// Scalar value stored in local GenUI card state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiSpacing {
    Compact,
    Default,
    Relaxed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiDirection {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiAlign {
    Start,
    Center,
    End,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiJustify {
    Start,
    Center,
    End,
    Between,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiTone {
    Neutral,
    Muted,
    Info,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiTextStyle {
    Body,
    Muted,
    Caption,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiListStyle {
    Unordered,
    Ordered,
    Checklist,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiTabItem {
    pub id: String,
    pub label: String,
    pub children: Vec<GenUiNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiKeyValueItem {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mono: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiTableColumn {
    pub key: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<GenUiAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeric: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiListItem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiSelectOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// All 22 declarative GenUI interactive card node types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GenUiNode {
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
    #[serde(rename_all = "camelCase")]
    Grid {
        id: String,
        columns: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<GenUiSpacing>,
        children: Vec<GenUiNode>,
    },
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
    #[serde(rename_all = "camelCase")]
    Divider {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Spacer {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<GenUiSpacing>,
    },
    #[serde(rename_all = "camelCase")]
    Tabs {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state_key: Option<String>,
        tabs: Vec<GenUiTabItem>,
    },
    #[serde(rename_all = "camelCase")]
    Heading {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<u8>,
    },
    #[serde(rename_all = "camelCase")]
    Text {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<GenUiTextStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<GenUiTone>,
    },
    #[serde(rename_all = "camelCase")]
    Badge {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<GenUiTone>,
    },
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
    #[serde(rename_all = "camelCase")]
    KeyValue {
        id: String,
        items: Vec<GenUiKeyValueItem>,
    },
    #[serde(rename_all = "camelCase")]
    Table {
        id: String,
        columns: Vec<GenUiTableColumn>,
        rows: Vec<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Code {
        id: String,
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copyable: Option<bool>,
    },
    #[serde(rename_all = "camelCase")]
    Progress {
        id: String,
        value: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Callout {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<GenUiTone>,
    },
    #[serde(rename_all = "camelCase")]
    List {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<GenUiListStyle>,
        items: Vec<GenUiListItem>,
    },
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
    #[serde(rename_all = "camelCase")]
    Select {
        id: String,
        label: String,
        state_key: String,
        options: Vec<GenUiSelectOption>,
    },
    #[serde(rename_all = "camelCase")]
    Toggle {
        id: String,
        label: String,
        state_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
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
    #[serde(rename_all = "camelCase")]
    RadioGroup {
        id: String,
        label: String,
        state_key: String,
        options: Vec<GenUiSelectOption>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenUiConditionOp {
    Truthy,
    Falsy,
    Equals,
    NotEquals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GenUiStateBinding {
    #[serde(rename_all = "camelCase")]
    Value {
        node_id: String,
        state_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_value: Option<GenUiStateValue>,
    },
    #[serde(rename_all = "camelCase")]
    Visibility {
        node_id: String,
        state_key: String,
        op: GenUiConditionOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_to: Option<GenUiStateValue>,
    },
    #[serde(rename_all = "camelCase")]
    Disabled {
        node_id: String,
        state_key: String,
        op: GenUiConditionOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_to: Option<GenUiStateValue>,
    },
    #[serde(rename_all = "camelCase")]
    TextTemplate { node_id: String, template: String },
    #[serde(rename_all = "camelCase")]
    Computed {
        target_key: String,
        op: GenUiComputedOp,
        source_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        separator: Option<String>,
    },
}

/// All 8 declarative GenUI typed intents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GenUiIntent {
    #[serde(rename_all = "camelCase")]
    SendPrompt { prompt_template: String },
    #[serde(rename_all = "camelCase")]
    SubmitForm {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        fields: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    SetState {
        state_key: String,
        value: GenUiStateValue,
    },
    #[serde(rename_all = "camelCase")]
    ResetState {},
    #[serde(rename_all = "camelCase")]
    CopyText { text_template: String },
    #[serde(rename_all = "camelCase")]
    OpenFile {
        relative_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    #[serde(rename_all = "camelCase")]
    RunCommandProposal {
        command_template: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rationale: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Dismiss {},
}
