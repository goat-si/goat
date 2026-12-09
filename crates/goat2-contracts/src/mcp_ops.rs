//! MCP types lifted from GOAT v1 at 916b5ccc1b2.
use crate::project::text_type;
use crate::{KeyedClientRequestId, McpHost, ProjectId, ProjectText, ThreadId};
use schemars::JsonSchema;
use serde::de;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::LazyLock;
use ts_rs::TS;

// The operation types live in cohesive submodules; every public item is re-exported here so
// `crate::mcp_ops::X` and `crate::X` paths stay unchanged. Submodules share this module's imports
// and the private decode helpers below through `use super::*`.
mod launch;
mod launch_input;
mod organize;
mod review;
mod scalars;
mod thread_search;
mod thread_start;
mod worktree;

pub use launch::*;
pub use launch_input::*;
pub use organize::*;
pub use review::*;
pub use scalars::*;
pub use thread_search::*;
pub use thread_start::*;
pub use worktree::*;

fn checked_launch_model(model: &crate::ModelSelection) -> Option<crate::ModelSelection> {
    let value = serde_json::to_value(model).ok()?;
    let mut closed =
        serde_json::from_value::<crate::project_ops::ClosedModelSelection>(value).ok()?;
    let instance = ProjectText::parse(closed.instance_id.as_str()).ok()?;
    closed.instance_id = crate::ProviderInstanceId::new(instance.as_str());
    Some(closed.into())
}
fn read_optional_launch_model<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::ModelSelection>, D::Error> {
    let raw = crate::project_ops::ClosedModelSelection::deserialize(d)
        .map_err(|_| de::Error::custom("invalid thread launch input"))?;
    let model: crate::ModelSelection = raw.into();
    checked_launch_model(&model)
        .map(Some)
        .ok_or_else(|| de::Error::custom("invalid thread launch input"))
}
fn read_launch_model<'de, D: Deserializer<'de>>(d: D) -> Result<crate::ModelSelection, D::Error> {
    let raw = crate::project_ops::ClosedModelSelection::deserialize(d)
        .map_err(|_| de::Error::custom("invalid thread launch result"))?;
    let model: crate::ModelSelection = raw.into();
    checked_launch_model(&model).ok_or_else(|| de::Error::custom("invalid thread launch result"))
}
fn write_launch_model<S: serde::Serializer>(
    model: &crate::ModelSelection,
    s: S,
) -> Result<S::Ok, S::Error> {
    checked_launch_model(model)
        .ok_or_else(|| serde::ser::Error::custom("invalid thread launch result"))?
        .serialize(s)
}

fn read_nullable_host<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<McpHost>>, D::Error> {
    Option::<McpHost>::deserialize(d).map(Some)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn read_thread_id<'de, D: Deserializer<'de>>(d: D) -> Result<ThreadId, D::Error> {
    ProjectText::deserialize(d).map(|id| ThreadId::new(id.as_str()))
}
fn read_project_id<'de, D: Deserializer<'de>>(d: D) -> Result<ProjectId, D::Error> {
    ProjectText::deserialize(d).map(|id| ProjectId::new(id.as_str()))
}
fn read_nullable_thread_id<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<ThreadId>>, D::Error> {
    Option::<ProjectText>::deserialize(d).map(|v| Some(v.map(|id| ThreadId::new(id.as_str()))))
}
