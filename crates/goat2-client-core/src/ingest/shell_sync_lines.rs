//! Log-line and parsed-card field application helpers for [`super::shell_sync`].

use serde_json::{Map, Value};

use crate::ingest::parser_cards::{
    FallbackExecution, ParsedCardMetadata, clean_host_node_id, clean_text,
    parse_model_options_value, resolve_effective_cwd,
};

use super::shell_sync::HydratedThreadMetadata;

pub(super) fn unwrap_page_object(root: &Value) -> Option<&Map<String, Value>> {
    let obj = root.as_object()?;
    if obj.contains_key("lines") || obj.contains_key("threadId") || obj.contains_key("card") {
        return Some(obj);
    }
    for key in ["page", "result", "value"] {
        if let Some(nested) = obj.get(key).and_then(Value::as_object) {
            return Some(nested);
        }
    }
    Some(obj)
}

pub(super) fn apply_parsed_card_at_seq(
    out: &mut HydratedThreadMetadata,
    card: ParsedCardMetadata,
    seq: Option<u64>,
) -> bool {
    let mut touched_any = false;
    let mut touched_provider_model = false;

    if out.machine_node_id.is_none()
        && let Some(node) = clean_host_node_id(card.machine_node_id.as_deref())
    {
        out.machine_node_id = Some(node);
        touched_any = true;
    }
    if out.machine_display_name.is_none() && card.machine_display_name.is_some() {
        out.machine_display_name = card.machine_display_name;
        touched_any = true;
    }
    if let Some(title) = card.title {
        out.title = Some(title);
        out.title_seq = seq.or(out.title_seq);
        touched_any = true;
    }
    if let Some(project_id) = card.project_id {
        out.project_id = Some(project_id);
        touched_any = true;
    }
    if let Some(parent) = card.parent_thread_id {
        out.parent_thread_id = Some(parent);
        touched_any = true;
    }
    if card.workspace_cwd.is_some()
        || card.workspace_root.is_some()
        || card.worktree_path.is_some()
        || card.branch.is_some()
    {
        out.workspace_cwd = card.workspace_cwd;
        out.workspace_root = card.workspace_root;
        out.worktree_path = card.worktree_path;
        out.branch = card.branch;
        out.workspace_seq = seq.or(out.workspace_seq);
        touched_any = true;
    }
    if let Some(provider) = card.provider_instance_id {
        out.provider_instance_id = Some(provider);
        touched_provider_model = true;
    }
    if let Some(model) = card.model_id {
        out.model_id = Some(model);
        out.model_options = card.model_options;
        touched_provider_model = true;
    } else if !card.model_options.is_empty() && out.model_options.is_empty() {
        out.model_options = card.model_options;
        touched_any = true;
    }
    if touched_provider_model {
        out.engine_seq = seq.or(out.engine_seq);
        touched_any = true;
    }
    if card.interaction_mode.is_some() || card.runtime_mode.is_some() {
        if let Some(im) = card.interaction_mode {
            out.interaction_mode = Some(im);
        }
        if let Some(rm) = card.runtime_mode {
            out.runtime_mode = Some(rm);
        }
        out.mode_seq = seq.or(out.mode_seq);
        touched_any = true;
    }
    if touched_any {
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

pub(super) fn apply_thread_created(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    line: &Map<String, Value>,
) -> bool {
    let mut touched_any = false;
    let mut touched_provider_model = false;
    let mut touched_mode = false;

    if let Some(title) = clean_text(line.get("title").and_then(Value::as_str)) {
        out.title = Some(title);
        out.title_seq = non_zero(seq);
        touched_any = true;
    }
    if let Some(project_id) = clean_text(line.get("projectId").and_then(Value::as_str)) {
        out.project_id = Some(project_id);
        touched_any = true;
    }
    if let Some(parent_id) = line
        .get("parent")
        .and_then(Value::as_object)
        .and_then(|p| clean_text(p.get("threadId").and_then(Value::as_str)))
    {
        out.parent_thread_id = Some(parent_id);
        touched_any = true;
    }

    let ws_obj = line.get("workspace").and_then(Value::as_object);
    if let Some(workspace) = ws_obj {
        apply_workspace_fields(out, workspace);
        out.workspace_seq = non_zero(seq);
        touched_any = true;
    }

    let mut engine_cwd = None;
    if let Some(engine) = line.get("engine").and_then(Value::as_object) {
        engine_cwd = clean_text(engine.get("cwd").and_then(Value::as_str));
        if let Some(provider) = clean_text(engine.get("providerInstanceId").and_then(Value::as_str))
        {
            out.provider_instance_id = Some(provider);
            touched_provider_model = true;
        }
        if let Some(runtime_mode) = clean_text(engine.get("runtimeMode").and_then(Value::as_str)) {
            out.runtime_mode = Some(runtime_mode);
            touched_mode = true;
        }
        if let Some(interaction_mode) =
            clean_text(engine.get("interactionMode").and_then(Value::as_str))
        {
            out.interaction_mode = Some(interaction_mode);
            touched_mode = true;
        }
        if let Some(selection) = engine.get("modelSelection").and_then(Value::as_object)
            && apply_model_selection(out, selection)
        {
            touched_provider_model = true;
        }
    }

    if ws_obj.is_some() || engine_cwd.is_some() {
        out.workspace_cwd = resolve_effective_cwd(None, ws_obj, engine_cwd);
        out.workspace_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_provider_model {
        out.engine_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_mode {
        out.mode_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_any {
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

pub(super) fn apply_thread_changed(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    line: &Map<String, Value>,
) -> bool {
    let mut touched_any = false;
    let mut touched_provider_model = false;
    let mut touched_mode = false;

    if let Some(title) = clean_text(line.get("title").and_then(Value::as_str)) {
        out.title = Some(title);
        out.title_seq = non_zero(seq);
        touched_any = true;
    }
    if let Some(provider) = clean_text(line.get("providerInstanceId").and_then(Value::as_str)) {
        out.provider_instance_id = Some(provider);
        touched_provider_model = true;
    }
    if let Some(selection) = line.get("modelSelection").and_then(Value::as_object)
        && apply_model_selection(out, selection)
    {
        touched_provider_model = true;
    }
    if let Some(runtime_mode) = clean_text(line.get("runtimeMode").and_then(Value::as_str)) {
        out.runtime_mode = Some(runtime_mode);
        touched_mode = true;
    }
    if let Some(interaction_mode) = clean_text(line.get("interactionMode").and_then(Value::as_str))
    {
        out.interaction_mode = Some(interaction_mode);
        touched_mode = true;
    }
    if let Some(ws_val) = line.get("workspace") {
        if let Some(ws_obj) = ws_val.as_object() {
            apply_workspace_fields(out, ws_obj);
            out.workspace_cwd = resolve_effective_cwd(None, Some(ws_obj), None);
            out.workspace_seq = non_zero(seq);
            touched_any = true;
        } else if ws_val.is_null() {
            out.workspace_root = None;
            out.worktree_path = None;
            out.branch = None;
            out.workspace_seq = non_zero(seq);
            touched_any = true;
        }
    }
    if touched_provider_model {
        out.engine_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_mode {
        out.mode_seq = non_zero(seq);
        touched_any = true;
    }
    if touched_any {
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

pub(super) fn apply_provider_switched(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    line: &Map<String, Value>,
) -> bool {
    let mut touched_provider_model = false;
    if let Some(provider) = clean_text(line.get("providerInstanceId").and_then(Value::as_str)) {
        out.provider_instance_id = Some(provider);
        touched_provider_model = true;
    }
    if let Some(selection) = line.get("modelSelection").and_then(Value::as_object)
        && apply_model_selection(out, selection)
    {
        touched_provider_model = true;
    }
    if touched_provider_model {
        out.engine_seq = non_zero(seq);
        out.hydrated_from_read_page = true;
    }
    touched_provider_model
}

pub(super) fn apply_fallback_execution(
    out: &mut HydratedThreadMetadata,
    seq: u64,
    exec: FallbackExecution,
) {
    let mut touched = false;
    if out.provider_instance_id.is_none() && exec.provider_instance_id.is_some() {
        out.provider_instance_id = exec.provider_instance_id;
        touched = true;
    }
    if out.model_id.is_none() && exec.model_id.is_some() {
        out.model_id = exec.model_id;
        touched = true;
    }
    if out.model_options.is_empty() && !exec.model_options.is_empty() {
        out.model_options = exec.model_options;
        touched = true;
    }
    if touched {
        if out.engine_seq.is_none() {
            out.engine_seq = non_zero(seq);
        }
        out.hydrated_from_read_page = true;
    }
}

fn apply_workspace_fields(out: &mut HydratedThreadMetadata, ws: &Map<String, Value>) {
    if let Some(root) = clean_text(ws.get("root").and_then(Value::as_str)) {
        out.workspace_root = Some(root);
    }
    if let Some(wt_val) = ws.get("worktreePath") {
        if wt_val.is_null() {
            out.worktree_path = None;
        } else if let Some(wt) = clean_text(wt_val.as_str()) {
            out.worktree_path = Some(wt);
        }
    }
    if let Some(br_val) = ws.get("branch") {
        if br_val.is_null() {
            out.branch = None;
        } else if let Some(branch) = clean_text(br_val.as_str()) {
            out.branch = Some(branch);
        }
    }
}

fn apply_model_selection(out: &mut HydratedThreadMetadata, selection: &Map<String, Value>) -> bool {
    let mut touched_provider_model = false;
    if let Some(instance) = clean_text(selection.get("instanceId").and_then(Value::as_str)) {
        out.provider_instance_id = Some(instance);
        touched_provider_model = true;
    }
    if let Some(model) = clean_text(selection.get("model").and_then(Value::as_str)) {
        out.model_id = Some(model);
        out.model_options = selection
            .get("options")
            .map(parse_model_options_value)
            .unwrap_or_default();
        touched_provider_model = true;
    } else if let Some(opts) = selection.get("options") {
        out.model_options = parse_model_options_value(opts);
    }
    touched_provider_model
}

pub(super) fn non_zero(seq: u64) -> Option<u64> {
    (seq > 0).then_some(seq)
}
