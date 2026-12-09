//! Which provider options a child thread starts with (P4-F).
//!
//! A child that names no options keeps its parent's, reasoning effort included. On the parent's
//! own instance and model every inherited option stays (filtered to ids the model still lists);
//! on the same instance with another model only the options that model accepts, id and value,
//! carry over (none when its descriptors are unknown); on another instance none do, so an option
//! of one provider never reaches another. Requested options then apply over that base
//! ([override_options]).

use goat2_contracts::{
    ModelSelection, ProviderInstanceId, ProviderOptionDescriptor, ProviderOptionSelection,
    ProviderOptionSelectionValue,
};

/// v1 overrideOptionSelections (modelOptionOverrides.ts): each requested id replaces its
/// inherited value, other inherited values stay, and an empty request clears them.
pub fn override_options(
    inherited: Option<Vec<ProviderOptionSelection>>,
    requested: Option<Vec<ProviderOptionSelection>>,
) -> Option<Vec<ProviderOptionSelection>> {
    let Some(requested) = requested else {
        return inherited;
    };
    let mut out = if requested.is_empty() {
        Vec::new()
    } else {
        inherited.unwrap_or_default()
    };
    for selection in requested {
        match out.iter_mut().find(|o| o.id == selection.id) {
            Some(slot) => *slot = selection,
            None => out.push(selection),
        }
    }
    Some(out)
}

/// The id of an option descriptor.
pub fn descriptor_id(d: &ProviderOptionDescriptor) -> &str {
    match d {
        ProviderOptionDescriptor::Select { id, .. }
        | ProviderOptionDescriptor::Boolean { id, .. } => id,
    }
}

fn accepts(descriptors: &[ProviderOptionDescriptor], option: &ProviderOptionSelection) -> bool {
    descriptors.iter().any(|d| match (d, &option.value) {
        (
            ProviderOptionDescriptor::Select { id, options, .. },
            ProviderOptionSelectionValue::Text(v),
        ) => *id == option.id && options.iter().any(|c| &c.id == v),
        (ProviderOptionDescriptor::Boolean { id, .. }, ProviderOptionSelectionValue::Flag(_)) => {
            *id == option.id
        }
        _ => false,
    })
}

/// The parent's options a child inherits before its own apply (see the module doc).
/// `descriptors` are the child model's, when the provider lists them.
pub fn inherited_child_options(
    parent: Option<&[ProviderOptionSelection]>,
    same_instance: bool,
    same_model: bool,
    descriptors: Option<&[ProviderOptionDescriptor]>,
) -> Option<Vec<ProviderOptionSelection>> {
    let parent = parent?;
    if !same_instance {
        return None;
    }
    let kept: Vec<_> = match (same_model, descriptors) {
        (true, None) => return Some(parent.to_vec()),
        (true, Some(d)) => parent
            .iter()
            .filter(|o| d.iter().any(|x| descriptor_id(x) == o.id))
            .cloned()
            .collect(),
        (false, None) => return None,
        (false, Some(d)) => parent.iter().filter(|o| accepts(d, o)).cloned().collect(),
    };
    (same_model || !kept.is_empty()).then_some(kept)
}

/// The selection a remote `task.create` sends the peer. Nothing named: `None`, so the peer runs
/// the parent's exact selection. Otherwise the parent's instance and model fill what is not named,
/// and options follow [inherited_child_options] (the peer's descriptors are not known here, so a
/// model switch carries none) with the requested ones applied over them.
pub fn remote_child_selection(
    parent: &ModelSelection,
    instance: Option<String>,
    model: Option<String>,
    options: Option<Vec<ProviderOptionSelection>>,
) -> Option<ModelSelection> {
    if instance.is_none() && model.is_none() && options.is_none() {
        return None;
    }
    let instance_id = instance.map_or_else(|| parent.instance_id.clone(), ProviderInstanceId::new);
    let same_instance = instance_id == parent.instance_id;
    let model = model.unwrap_or_else(|| parent.model.clone());
    let base = inherited_child_options(
        parent.options.as_deref(),
        same_instance,
        model == parent.model,
        None,
    );
    Some(ModelSelection {
        instance_id,
        model,
        options: override_options(base, options),
    })
}

/// A `thread.launch` `modelSelection` that names the caller's own instance and model but no
/// options keeps the caller's options; any other selection is used as given.
pub fn launch_selection(
    caller: Option<&ModelSelection>,
    mut forwarded: ModelSelection,
) -> ModelSelection {
    if forwarded.options.is_none()
        && let Some(caller) = caller
        && caller.instance_id == forwarded.instance_id
        && caller.model == forwarded.model
    {
        forwarded.options = caller.options.clone();
    }
    forwarded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(id: &str, v: &str) -> ProviderOptionSelection {
        ProviderOptionSelection {
            id: id.into(),
            value: ProviderOptionSelectionValue::Text(v.into()),
        }
    }

    fn parent(instance: &str, options: Vec<ProviderOptionSelection>) -> ModelSelection {
        ModelSelection {
            instance_id: instance.into(),
            model: "m1".into(),
            options: Some(options),
        }
    }

    fn effort(values: &[&str]) -> Vec<ProviderOptionDescriptor> {
        serde_json::from_value(serde_json::json!([{
            "type": "select", "id": "reasoningEffort", "label": "Effort",
            "options": values.iter().map(|v| serde_json::json!({"id": v, "label": v})).collect::<Vec<_>>(),
        }]))
        .unwrap()
    }

    #[test]
    fn a_remote_task_naming_nothing_runs_the_parents_exact_selection() {
        let p = parent("codex", vec![text("reasoningEffort", "xhigh")]);
        assert_eq!(remote_child_selection(&p, None, None, None), None);
        // Naming the parent's own model keeps its effort (before P4-F it was dropped).
        let same = remote_child_selection(&p, None, Some("m1".into()), None).unwrap();
        assert_eq!(same, p);
    }

    #[test]
    fn a_remote_task_naming_options_merges_them_over_the_parents() {
        let p = parent(
            "codex",
            vec![text("reasoningEffort", "xhigh"), text("verbosity", "low")],
        );
        let merged =
            remote_child_selection(&p, None, None, Some(vec![text("reasoningEffort", "high")]))
                .unwrap();
        assert_eq!(merged.model, "m1");
        assert_eq!(
            merged.options,
            Some(vec![
                text("reasoningEffort", "high"),
                text("verbosity", "low")
            ])
        );
    }

    #[test]
    fn a_remote_task_on_another_provider_never_gets_the_parents_options() {
        let p = parent("antigravity", vec![text("thought_level", "high")]);
        let other =
            remote_child_selection(&p, Some("codex".into()), Some("gpt".into()), None).unwrap();
        assert_eq!(other.instance_id.as_str(), "codex");
        assert_eq!(other.options, None);
        let explicit = remote_child_selection(
            &p,
            Some("codex".into()),
            Some("gpt".into()),
            Some(vec![text("reasoningEffort", "xhigh")]),
        )
        .unwrap();
        assert_eq!(
            explicit.options,
            Some(vec![text("reasoningEffort", "xhigh")])
        );
    }

    #[test]
    fn a_model_switch_carries_only_options_the_new_model_accepts() {
        let parent = [text("reasoningEffort", "xhigh"), text("fastMode", "on")];
        let up_to_high = effort(&["low", "high"]);
        let all = effort(&["low", "high", "xhigh"]);
        assert_eq!(
            inherited_child_options(Some(&parent), true, false, Some(&up_to_high)),
            None
        );
        assert_eq!(
            inherited_child_options(Some(&parent), true, false, Some(&all)),
            Some(vec![text("reasoningEffort", "xhigh")])
        );
        assert_eq!(
            inherited_child_options(Some(&parent), true, false, None),
            None
        );
        assert_eq!(
            inherited_child_options(Some(&parent), false, true, None),
            None
        );
        assert_eq!(
            inherited_child_options(Some(&parent), true, true, None),
            Some(parent.to_vec())
        );
    }

    #[test]
    fn a_launch_naming_the_callers_model_keeps_its_options_unless_it_names_some() {
        let caller = parent("codex", vec![text("reasoningEffort", "xhigh")]);
        let bare = ModelSelection {
            options: None,
            ..caller.clone()
        };
        assert_eq!(launch_selection(Some(&caller), bare.clone()), caller);
        let cleared = ModelSelection {
            options: Some(Vec::new()),
            ..caller.clone()
        };
        assert_eq!(launch_selection(Some(&caller), cleared.clone()), cleared);
        let other = ModelSelection {
            instance_id: "claude".into(),
            ..bare.clone()
        };
        assert_eq!(launch_selection(Some(&caller), other.clone()), other);
        assert_eq!(launch_selection(None, bare.clone()), bare);
    }
}
