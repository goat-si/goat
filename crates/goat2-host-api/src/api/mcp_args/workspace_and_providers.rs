use goat2_contracts::ThreadId;
use serde::{Deserialize, Serialize};

use super::threads::ListDetail;

fn deserialize_with_client_request_id<'de, T, D>(deserializer: D) -> Result<(T, String), D::Error>
where
    T: serde::de::DeserializeOwned,
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let mut value = serde_json::Value::deserialize(deserializer)?;
    let fields = value
        .as_object_mut()
        .ok_or_else(|| D::Error::custom("expected an object"))?;
    let key = fields
        .remove("clientRequestId")
        .ok_or_else(|| D::Error::missing_field("clientRequestId"))?;
    let client_request_id = serde_json::from_value(key).map_err(D::Error::custom)?;
    let input = serde_json::from_value(value).map_err(D::Error::custom)?;
    Ok((input, client_request_id))
}

/// Project create input with the required MCP retry key.
/// `project.list` MCP arguments: `goat2_contracts::ProjectListInput` plus optional `detail`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectListInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ListDetail>,
}

impl From<goat2_contracts::ProjectListInput> for ProjectListArgs {
    fn from(input: goat2_contracts::ProjectListInput) -> Self {
        Self {
            input,
            detail: None,
        }
    }
}

impl<'de> serde::Deserialize<'de> for ProjectListArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let detail = match fields.remove("detail") {
            Some(serde_json::Value::Null) => {
                return Err(D::Error::custom("detail must be \"summary\" or \"full\""));
            }
            Some(raw) => Some(serde_json::from_value(raw).map_err(D::Error::custom)?),
            None => None,
        };
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self { input, detail })
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectCreateInput,
    pub client_request_id: String,
}

impl<'de> serde::Deserialize<'de> for ProjectCreateArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (input, client_request_id) = deserialize_with_client_request_id(deserializer)?;
        Ok(Self {
            input,
            client_request_id,
        })
    }
}

/// Project update input with the required MCP retry key.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectUpdateInput,
    pub client_request_id: String,
}

impl<'de> serde::Deserialize<'de> for ProjectUpdateArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (input, client_request_id) = deserialize_with_client_request_id(deserializer)?;
        Ok(Self {
            input,
            client_request_id,
        })
    }
}

/// `attachment.prepare_upload` (v1 tools.ts:41-46 @916b5ccc1b2: `{upload, clientRequestId}`). The
/// upload is always the calling thread's: v1 has no target and neither does GOAT 2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentPrepareUploadArgs {
    pub upload: goat2_contracts::AttachmentUploadRequest,
    pub client_request_id: String,
}

/// `attachment.pending_list` (v1 `Tool.EmptyParams`, tools.ts:47-50).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentPendingListArgs {}

/// `attachment.discard` (v1 `AttachmentDeleteInput`, assets.ts:148-150).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDiscardArgs {
    pub attachment_id: String,
}

/// `attachment.deliver`: files on this machine that go with the calling run's reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDeliverArgs {
    /// Absolute paths, 1 to 8.
    pub paths: Vec<String>,
    pub client_request_id: String,
}

/// One attachment of `thread.send_attachments` (v1 `McpAttachmentInput`, toolkits/attachment/
/// input.ts: a chat image or file attachment without screenshot provenance). `blob` may be left
/// out, as in send_input; the host sends its own record of the upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpAttachmentInput {
    #[serde(rename = "type")]
    pub kind: goat2_contracts::ChatAttachmentTypeKnown,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<goat2_contracts::BlobRef>,
    /// Optional echoed video metadata from upload/pending responses; ignored in favor of the
    /// host's own sniffed upload record.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "goat2_contracts::serde_util::safe_u64_opt"
    )]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl From<McpAttachmentInput> for goat2_contracts::ChatAttachment {
    fn from(v: McpAttachmentInput) -> Self {
        Self {
            kind: v.kind.into(),
            id: v.id,
            name: v.name,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
            blob: v.blob,
            duration_ms: None,
            width: None,
            height: None,
        }
    }
}

/// Placement constraints for `host.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStatusPlacementArgs {
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

/// `host.status` (`goat_host_status`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStatusArgs {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub local: Option<bool>,
    #[serde(default)]
    pub placement: Option<HostStatusPlacementArgs>,
    /// Load, free memory and disk, and thread counts only.
    #[serde(default)]
    pub compact: Option<bool>,
}

/// `thread.send_attachments` (v1 tools.ts:73-93). An absent `threadId` targets the caller's own
/// thread; another local thread is admitted under the same rules as `thread.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSendAttachmentsArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub message: Option<String>,
    pub attachments: Vec<McpAttachmentInput>,
    pub client_request_id: String,
}

/// `environment.settings_read` (`goat_environment_settings_read`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsReadArgs {
    #[serde(default)]
    pub keys: Option<Vec<String>>,
    #[serde(default)]
    pub host: Option<String>,
}

/// `environment.usage` (`goat_environment_usage`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentUsageArgs {
    #[serde(default)]
    pub window: Option<goat2_contracts::UsageLedgerWindow>,
    #[serde(default)]
    pub refresh: Option<bool>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub fleet: Option<bool>,
}

/// `environment.settings_update` (`goat_environment_settings_update`) arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsUpdateArgs {
    pub patch: serde_json::Map<String, serde_json::Value>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.set_enabled` (`goat_provider_set_enabled`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSetEnabledArgs {
    pub instance_id: String,
    pub enabled: bool,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.update` (`goat_provider_update`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderUpdateArgs {
    pub instance_id: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub code_mode: Option<goat2_contracts::ProviderCodeMode>,
    /// The account's name. Empty clears it.
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub paused: Option<bool>,
    /// The order the accounts of the instance's driver are tried in, whole. Empty clears it.
    #[serde(default)]
    pub account_order: Option<Vec<String>>,
    /// Aside only: whether Aside's goat2 MCP server acts as the running GOAT thread. Turning it on asks a person.
    #[serde(default)]
    pub share_active_thread_mcp: Option<bool>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// provider.use (goat_provider_use) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderUseArgs {
    pub driver: String,
    pub instance_id: String,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.set_default` (`goat_provider_set_default`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSetDefaultArgs {
    pub instance_id: String,
    #[serde(default)]
    pub model: Option<String>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.check` (`goat_provider_check`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderCheckArgs {
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub refresh_models: Option<bool>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}
