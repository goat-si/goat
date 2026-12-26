//! Shared OpenCode helper behavior.
pub(crate) mod approval_text;
pub(crate) mod billing_retry;
pub(crate) mod catalog;
pub(crate) mod failures;
pub(crate) mod items;
pub(crate) mod runtime_mode;
pub(crate) mod screen_approval;
pub(crate) mod step_end;
#[cfg(test)]
#[path = "common_tests.rs"]
mod tests;
pub(crate) mod text_generation;
pub(crate) mod thinking_titles;
pub(crate) mod tool_images;
pub(crate) mod usage_limits;
