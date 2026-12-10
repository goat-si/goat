//! Mesh hello and host identity contracts.

use super::*;

/// Maximum capabilities advertised in a single `MeshHello` frame.
pub const MESH_HELLO_MAX_CAPABILITIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeshHello {
    #[schemars(range(min = 1))]
    pub protocol_version: u32,
    #[schemars(range(min = 1))]
    pub min_protocol_version: u32,
    #[schemars(with = "Vec<MeshText>", length(max = 256))]
    pub capabilities: Vec<String>,
    #[schemars(with = "MeshText")]
    pub host_version: String,
}

// Schema-only wrapper: serde normalizes the underlying strings in MeshHello.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct MeshText(
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    String,
);
fn clean_mesh_text(value: &str) -> Option<&str> {
    if value.chars().any(char::is_control) || value.contains(['\u{2028}', '\u{2029}']) {
        None
    } else {
        clean(value)
    }
}
impl<'de> Deserialize<'de> for MeshHello {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            protocol_version: u32,
            min_protocol_version: u32,
            capabilities: Vec<String>,
            host_version: String,
        }
        let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid mesh hello"))?;
        if r.protocol_version == 0
            || r.min_protocol_version == 0
            || r.min_protocol_version > r.protocol_version
            || r.capabilities.len() > MESH_HELLO_MAX_CAPABILITIES
            || r.capabilities.iter().any(|x| clean_mesh_text(x).is_none())
            || clean_mesh_text(&r.host_version).is_none()
        {
            return Err(serde::de::Error::custom("invalid mesh hello"));
        }
        Ok(Self {
            protocol_version: r.protocol_version,
            min_protocol_version: r.min_protocol_version,
            capabilities: r
                .capabilities
                .iter()
                .map(|s| clean_mesh_text(s).map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| serde::de::Error::custom("invalid mesh hello"))?,
            host_version: clean_mesh_text(&r.host_version)
                .ok_or_else(|| serde::de::Error::custom("invalid mesh hello"))?
                .to_owned(),
        })
    }
}
/// Disk-only token-bearing record. Never put this on a wire frame.
#[derive(Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostJsonFile {
    pub pid: u32,
    #[schemars(range(min = -2147483648, max = 2147483647))]
    pub pgid: i32,
    pub port: u16,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub token: Option<String>,
    /// The desktop tab relay credential (P3-S, [crate::screen_relay]): Electron main reads it to
    /// send desktop_screen_attach. Secret, like token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub screen_relay_credential: Option<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub instance: String,
    #[serde(default = "default_owner")]
    #[ts(optional, as = "Option<HostOwner>")]
    pub owner: HostOwner,
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub identity: Option<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<HostEngineGroup>>")]
    pub engine_groups: Vec<HostEngineGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub owner_id: Option<String>,
    #[serde(default, with = "crate::serde_util::safe_u64")]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub started_at_ms: u64,
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub data_dir: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for HostJsonFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pid: u32,
            pgid: i32,
            port: u16,
            #[serde(with = "crate::serde_util::safe_u64")]
            generation: u64,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            token: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            screen_relay_credential: Option<String>,
            #[serde(default)]
            instance: String,
            #[serde(default = "default_owner")]
            owner: HostOwner,
            #[serde(default)]
            version: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            identity: Option<String>,
            #[serde(default)]
            engine_groups: Vec<HostEngineGroup>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            owner_id: Option<String>,
            #[serde(default, with = "crate::serde_util::safe_u64")]
            started_at_ms: u64,
            #[serde(default)]
            data_dir: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid HostJsonFile"))?;
        Ok(Self {
            pid: r.pid,
            pgid: r.pgid,
            port: r.port,
            generation: r.generation,
            token: r.token,
            screen_relay_credential: r.screen_relay_credential,
            instance: r.instance,
            owner: r.owner,
            version: r.version,
            identity: r.identity,
            engine_groups: r.engine_groups,
            owner_id: r.owner_id,
            started_at_ms: r.started_at_ms,
            data_dir: r.data_dir,
            extra: r.extra,
        })
    }
}

fn default_owner() -> HostOwner {
    HostOwner::App
}
impl std::fmt::Debug for HostJsonFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostJsonFile(<redacted>)")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostEngineGroup {
    #[schemars(range(min = -2147483648, max = 2147483647))]
    pub pgid: i32,
    pub identity: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for HostEngineGroup {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pgid: i32,
            identity: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid HostEngineGroup"))?;
        Ok(Self {
            pgid: r.pgid,
            identity: r.identity,
            extra: r.extra,
        })
    }
}

/// A line of server-owner.log, never a wire frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServerOwnerLogLine {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    pub owner: String,
    pub instance: String,
    pub pid: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub started_at_ms: u64,
}
impl<'de> Deserialize<'de> for ServerOwnerLogLine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            #[serde(with = "crate::serde_util::safe_u64")]
            generation: u64,
            owner: String,
            instance: String,
            pid: u32,
            #[serde(with = "crate::serde_util::safe_u64")]
            started_at_ms: u64,
        }
        let r = Raw::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid ServerOwnerLogLine"))?;
        Ok(Self {
            generation: r.generation,
            owner: r.owner,
            instance: r.instance,
            pid: r.pid,
            started_at_ms: r.started_at_ms,
        })
    }
}

impl Serialize for MeshHello {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if self.protocol_version == 0
            || self.min_protocol_version == 0
            || self.min_protocol_version > self.protocol_version
            || self.capabilities.len() > MESH_HELLO_MAX_CAPABILITIES
            || self
                .capabilities
                .iter()
                .any(|x| clean_mesh_text(x).is_none())
            || clean_mesh_text(&self.host_version).is_none()
        {
            return Err(serde::ser::Error::custom("invalid mesh hello"));
        }
        let mut out = serializer.serialize_struct("MeshHello", 4)?;
        out.serialize_field("protocolVersion", &self.protocol_version)?;
        out.serialize_field("minProtocolVersion", &self.min_protocol_version)?;
        let capabilities = self
            .capabilities
            .iter()
            .map(|s| clean_mesh_text(s))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| serde::ser::Error::custom("invalid mesh hello"))?;
        out.serialize_field("capabilities", &capabilities)?;
        let host_version = clean_mesh_text(&self.host_version)
            .ok_or_else(|| serde::ser::Error::custom("invalid mesh hello"))?;
        out.serialize_field("hostVersion", host_version)?;
        out.end()
    }
}
