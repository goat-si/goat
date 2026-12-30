use super::*;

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

/// A character after which `//` starts a protocol-relative URL (the start of the text counts too):
/// Unicode White_Space (`char::is_whitespace`), U+FEFF and `( " ' =`.
fn is_protocol_relative_boundary(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}' || matches!(c, '(' | '"' | '\'' | '=')
}

fn is_ascii_host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':')
}

/// A dot, or a full stop that hostnames treat as a dot (U+3002, U+FF0E, U+FF61).
fn is_host_dot(c: char) -> bool {
    matches!(c, '.' | '\u{3002}' | '\u{ff0e}' | '\u{ff61}')
}

/// Same scan as `hasProtocolRelativeUrl` in packages/goat2-client/src/genui/validate.ts. After a
/// boundary `//`, the ASCII host token is refused when it has a dot or is `localhost`, starts with
/// `localhost:` or `[::1]`. The wider token that also takes non-ASCII scalars (up to White_Space)
/// is refused when it has a non-ASCII scalar and a dot: there is no IDNA mapping here.
fn has_protocol_relative_url(lower: &str) -> bool {
    let chars: Vec<char> = lower.chars().collect();
    for i in 0..chars.len() {
        if chars[i] != '/' || chars.get(i + 1) != Some(&'/') {
            continue;
        }
        if i > 0 && !is_protocol_relative_boundary(chars[i - 1]) {
            continue;
        }
        let rest = &chars[i + 2..];
        let host: String = rest
            .iter()
            .take_while(|c| is_ascii_host_char(**c))
            .collect();
        if !host.is_empty()
            && (host.contains('.')
                || host == "localhost"
                || host.starts_with("localhost:")
                || host.starts_with("[::1]"))
        {
            return true;
        }
        let token = rest
            .iter()
            .take_while(|c| is_ascii_host_char(**c) || (!c.is_ascii() && !c.is_whitespace()));
        let (mut non_ascii, mut dot) = (false, false);
        for c in token {
            non_ascii |= !c.is_ascii();
            dot |= is_host_dot(*c);
        }
        if non_ascii && dot {
            return true;
        }
    }
    false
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
    if has_protocol_relative_url(&lower) {
        return Err(GenUiValidationError::new(
            "egress_or_script_blocked",
            format!("{field} contains protocol-relative URL marker"),
        ));
    }
    Ok(())
}

/// Whether `lower` starts with a URI scheme (`[a-z][a-z0-9+.-]*:`), as the TypeScript validator
/// refuses. U+212A (Kelvin sign) counts as `k`: Unicode lowercasing turns it into one.
fn has_uri_scheme(lower: &str) -> bool {
    let scheme_char =
        |c: char| c == '\u{212a}' || c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-');
    let mut chars = lower.chars();
    if !chars
        .next()
        .is_some_and(|c| c == '\u{212a}' || c.is_ascii_alphabetic())
    {
        return false;
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !scheme_char(c) {
            return false;
        }
    }
    false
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
        || has_uri_scheme(&lower)
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err(GenUiValidationError::new(
            "unsafe_path",
            "relativePath must be workspace-relative",
        ));
    }
    // "~" and "~user" expand to a home folder in file viewers: never workspace-relative.
    if normalized.starts_with('~') {
        return Err(GenUiValidationError::new(
            "unsafe_path",
            "relativePath cannot start with ~",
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

/// Renderers key a list by these values, so one list never repeats a value. TypeScript uniqueBy has the same rule.
fn validate_unique<'a>(
    code: &'static str,
    field: &str,
    values: impl Iterator<Item = &'a String>,
) -> Result<(), GenUiValidationError> {
    let mut seen = std::collections::HashSet::new();
    for value in values {
        if !seen.insert(value) {
            return Err(GenUiValidationError::new(
                code,
                format!("{field} must be unique in its list"),
            ));
        }
    }
    Ok(())
}

fn validate_children(
    children: &[GenUiNode],
    depth: usize,
    node_count: &mut usize,
    intents: &BTreeMap<String, GenUiIntent>,
) -> Result<(), GenUiValidationError> {
    for child in children {
        validate_node(child, depth, node_count, intents)?;
    }
    validate_unique(
        "duplicate_node_id",
        "node.id",
        children.iter().map(GenUiNode::id),
    )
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
            validate_children(children, depth + 1, node_count, intents)?;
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
            validate_children(children, depth + 1, node_count, intents)?;
        }
        GenUiNode::Section {
            id,
            title,
            children,
            ..
        } => {
            validate_identifier("node.id", id)?;
            validate_zero_egress_text("section.title", title)?;
            validate_children(children, depth + 1, node_count, intents)?;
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
                validate_children(&tab.children, depth + 1, node_count, intents)?;
            }
            validate_unique("duplicate_tab_id", "tab.id", tabs.iter().map(|tab| &tab.id))?;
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
            let keys = columns.iter().map(|column| &column.key);
            validate_unique("duplicate_column_key", "table.column.key", keys)?;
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
            let values = options.iter().map(|option| &option.value);
            validate_unique("duplicate_option_value", "option.value", values)?;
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
            GenUiIntent::OpenFile {
                relative_path,
                line,
            } => {
                validate_genui_relative_path(relative_path)?;
                if let Some(line_num) = line
                    && (*line_num == 0 || *line_num > 1_000_000)
                {
                    return Err(GenUiValidationError::new(
                        "invalid_line",
                        "open_file.line must be 1..=1_000_000",
                    ));
                }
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
