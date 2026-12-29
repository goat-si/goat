//! Cuts a whole read down to the depth a call asked for.

use super::super::super::observe_depth::{Stripped, ToDepth};
use super::super::*;

/// The state a read shows: the whole one, or its rows down to a depth.
pub(super) struct DepthRead {
    pub(super) state: Map<String, Value>,
    pub(super) cut: Option<ToDepth>,
    /// Cut by the driver's own structure, because the tree's text could not be cut by line.
    pub(super) structured: bool,
}

impl DepthRead {
    pub(super) fn whole(state: &Map<String, Value>) -> Self {
        Self {
            state: state.clone(),
            cut: None,
            structured: false,
        }
    }
}

/// An error leaves the read unusable: the caller retires it.
pub(super) fn cut_to_depth(
    state: &Map<String, Value>,
    raw: &Stripped,
    depth: usize,
    is_diff: bool,
) -> Result<DepthRead, ObserveError> {
    let entries = entries_of(state);
    let problem = if is_diff {
        Some("it came back as a diff")
    } else {
        structure_problem(&raw.tree, &listed_of(&entries))
    };
    let (cut, kept, structured) = match problem {
        None => {
            let cut = tree_to_depth(&raw.tree, depth);
            let kept = kept_elements(state, &numbers_in(&cut.text));
            (cut, kept, false)
        }
        Some(problem) => {
            let cut = (problem == "some text in this window spans lines")
                .then(|| structured_tree_to_depth(&entries, depth))
                .flatten();
            let Some(cut) = cut else {
                let mut error = err(
                    "unsupported",
                    format!(
                        "This window was read, but {problem}, so it cannot be shown by depth. Use observe(), observe({{after}}) or observe({{query}})."
                    ),
                );
                error.error.public_message = Some(public_structure_reason(problem));
                return Err(error);
            };
            let kept = kept_elements(state, &cut.kept_indices);
            let cut = ToDepth {
                text: cut.text,
                counts: cut.counts,
                dropped: cut.dropped,
            };
            (cut, kept, true)
        }
    };
    let mut shown = state.clone();
    shown.insert("tree_markdown".into(), json!(cut.text));
    shown.insert("elements".into(), Value::Array(kept));
    shown.insert(
        "elements_complete".into(),
        json!(
            state.get("elements_complete") == Some(&Value::Bool(true)) && !cut.dropped && !raw.cut
        ),
    );
    Ok(DepthRead {
        state: shown,
        cut: Some(cut),
        structured,
    })
}
