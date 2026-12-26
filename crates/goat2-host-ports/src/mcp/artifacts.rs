//! The durable-artifact MCP paths (GOAT Artifacts P1-B, `docs/design/artifacts-p1b.md`): the path
//! list and typed arguments the router validates with and the host handlers decode. Lane AT's
//! `artifact.pull` / `artifact.push` are not here.

use goat2_contracts::{
    ArtifactKind, ArtifactPurpose, ArtifactSearchIn, ArtifactSort, ArtifactView,
};
use serde::{Deserialize, Serialize};

pub const ARTIFACT_PATHS: &[&str] = &[
    "artifact.create",
    "artifact.update",
    "artifact.read",
    "artifact.list",
    "artifact.delete",
    "artifact.rename",
    "artifact.promote",
];

pub fn handles(path: &str) -> bool {
    ARTIFACT_PATHS.contains(&path)
}

/// Default and largest `artifact.read` `maxBytes`.
pub const ARTIFACT_READ_DEFAULT_BYTES: u32 = 8_192;
pub const ARTIFACT_READ_MAX_BYTES: u32 = 32_768;

/// `artifact.create`: pass either inline `text` or an absolute workspace/thread/scratch file `path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactCreateArgs {
    pub title: String,
    pub kind: ArtifactKind,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    /// What the artifact may do when it runs: `{storage: true}` for `window.goat.storage`, `{ai: true}`
    /// for `window.goat.ai`.
    #[serde(default)]
    pub capabilities: Option<goat2_contracts::ArtifactCapabilities>,
    /// What it is for; without it the host's rules decide.
    #[serde(default)]
    pub purpose: Option<ArtifactPurpose>,
    pub client_request_id: String,
}

/// `artifact.update`: `text` or `path` replaces the whole text; `oldText` + `newText` replace the
/// one exact occurrence of `oldText`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactUpdateArgs {
    pub artifact_id: String,
    pub expected_version: u32,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub old_text: Option<String>,
    #[serde(default)]
    pub new_text: Option<String>,
    pub client_request_id: String,
}

/// `artifact.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactReadArgs {
    pub artifact_id: String,
    #[serde(default)]
    pub version: Option<u32>,
    #[serde(default)]
    pub start_line: Option<u32>,
    /// Byte offset inside `startLine` that continues a line an earlier page cut
    /// (`range.nextStartByte`); default 0.
    #[serde(default)]
    pub start_byte: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

/// `artifact.list`. With any of `query`, `in`, `purpose`, `view` and `sort` it answers a library
/// page (`artifact_query`), otherwise the newest artifacts as it always did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactListArgs {
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub kind: Option<ArtifactKind>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default, rename = "in")]
    pub search_in: Option<ArtifactSearchIn>,
    #[serde(default)]
    pub purpose: Option<ArtifactPurpose>,
    #[serde(default)]
    pub view: Option<ArtifactView>,
    #[serde(default)]
    pub sort: Option<ArtifactSort>,
}

impl ArtifactListArgs {
    pub fn uses_library(&self) -> bool {
        self.query.is_some()
            || self.search_in.is_some()
            || self.purpose.is_some()
            || self.view.is_some()
            || self.sort.is_some()
    }
}

/// `artifact.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactDeleteArgs {
    pub artifact_id: String,
    pub expected_version: u32,
    pub client_request_id: String,
}

/// `artifact.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRenameArgs {
    pub artifact_id: String,
    pub title: String,
    pub client_request_id: String,
}

/// `artifact.promote`: one UTF-8 text file of the calling thread becomes an `imported` artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPromoteArgs {
    pub path: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<ArtifactKind>,
    #[serde(default)]
    pub project_id: Option<String>,
    /// What the artifact may do when it runs: `{storage: true}` for `window.goat.storage`, `{ai: true}`
    /// for `window.goat.ai`.
    #[serde(default)]
    pub capabilities: Option<goat2_contracts::ArtifactCapabilities>,
    /// What it is for; without it the host's rules decide.
    #[serde(default)]
    pub purpose: Option<ArtifactPurpose>,
    pub client_request_id: String,
}

/// Checks that need no store: shapes the JSON schema cannot say. `Err` is a value-free message.
pub fn validate(path: &str, args: &serde_json::Value) -> Option<Result<(), String>> {
    fn decode<T: serde::de::DeserializeOwned>(args: &serde_json::Value) -> Result<T, String> {
        serde_json::from_value(args.clone()).map_err(|e| e.to_string())
    }
    let key_ok = |key: &str| {
        !key.is_empty()
            && key.len() <= goat2_contracts::ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    };
    let path_ok = |p: &str| !p.is_empty() && p.len() <= 4096;
    let capabilities_ok = |caps: Option<&goat2_contracts::ArtifactCapabilities>,
                           kind: Option<&ArtifactKind>|
     -> Result<(), String> {
        if let Some(caps) = caps
            && (caps.offline_snapshot
                || caps.share
                || (caps.ai && kind.is_some_and(|k| *k != ArtifactKind::Html)))
        {
            return Err("only storage, and ai for html, can be declared".into());
        }
        Ok(())
    };
    const KEY: &str = "clientRequestId must be 1 to 128 characters of A-Z a-z 0-9 . _ : -";
    const PATH_LEN: &str = "path must be 1 to 4096 characters";
    let checked = match path {
        "artifact.create" => decode::<ArtifactCreateArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            capabilities_ok(a.capabilities.as_ref(), Some(&a.kind))?;
            match (&a.text, &a.path) {
                (Some(_), None) => Ok(()),
                (None, Some(path)) if path_ok(path) => Ok(()),
                (None, Some(_)) => Err(PATH_LEN.into()),
                _ => Err("pass either text or path, not both".into()),
            }
        }),
        "artifact.update" => decode::<ArtifactUpdateArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            match (&a.text, &a.path, &a.old_text, &a.new_text) {
                (Some(_), None, None, None) | (None, None, Some(_), Some(_)) => Ok(()),
                (None, Some(path), None, None) if path_ok(path) => Ok(()),
                (None, Some(_), None, None) => Err(PATH_LEN.into()),
                _ => Err("pass either text, path, or oldText and newText".into()),
            }
        }),
        "artifact.read" => decode::<ArtifactReadArgs>(args).and_then(|a| {
            if a.max_bytes
                .is_some_and(|n| n == 0 || n > ARTIFACT_READ_MAX_BYTES)
            {
                return Err(format!(
                    "maxBytes must be between 1 and {ARTIFACT_READ_MAX_BYTES}"
                ));
            }
            if a.start_line == Some(0)
                || a.end_line == Some(0)
                || matches!((a.start_line, a.end_line), (Some(s), Some(e)) if e < s)
            {
                return Err("lines start at 1 and endLine is not before startLine".into());
            }
            Ok(())
        }),
        "artifact.list" => decode::<ArtifactListArgs>(args).and_then(|a| {
            let max = goat2_contracts::ARTIFACT_LIBRARY_MAX_LIMIT;
            if a.uses_library() && a.limit.is_some_and(|n| n > max) {
                return Err(format!(
                    "limit is at most {max} with query, in, purpose, view or sort"
                ));
            }
            Ok(())
        }),
        "artifact.delete" => decode::<ArtifactDeleteArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            Ok(())
        }),
        "artifact.rename" => decode::<ArtifactRenameArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            Ok(())
        }),
        "artifact.promote" => decode::<ArtifactPromoteArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            if !path_ok(&a.path) {
                return Err(PATH_LEN.into());
            }
            capabilities_ok(a.capabilities.as_ref(), a.kind.as_ref())
        }),
        _ => return None,
    };
    Some(checked)
}

/// The Markdown link an agent writes to mention an artifact (`packages/shared/src/artifactLinks.ts`
/// `formatArtifactLink`, same vectors). `host`: the mesh node id of the machine that keeps it.
pub fn artifact_link(title: &str, artifact_id: &str, host: Option<&str>) -> String {
    let label = link_label(title);
    let label = if label.is_empty() {
        artifact_id
    } else {
        &label
    };
    let query = host.map(|h| format!("?host={h}")).unwrap_or_default();
    format!("[{label}](goat-artifact://v1/{artifact_id}{query})")
}

/// A title as plain words: nothing in it can end the label, start code, markup or another link, or
/// turn the text's direction.
fn link_label(title: &str) -> String {
    let markup = |c: char| {
        c.is_control()
            || matches!(
                c,
                '[' | ']' | '\\' | '`' | '<' | '>' | '*' | '_' | '~' | '$' | '&' | '@' | '|' | '^'
                    | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}' | '\u{feff}'
            )
    };
    let mut plain: String = title
        .chars()
        .map(|c| if markup(c) { ' ' } else { c })
        .collect::<String>()
        .replace("://", " ");
    // ASCII case only, so byte offsets stay the text's own.
    while let Some(at) = plain.to_ascii_lowercase().find("www.") {
        plain.replace_range(at + 3..at + 4, " ");
    }
    plain
        .split(' ')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod link_tests {
    #[test]
    fn a_title_stays_inside_its_label() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../packages/shared/src/artifactLinks.vectors.json"
        ))
        .unwrap();
        for case in vectors["labels"].as_array().unwrap() {
            let title = case["title"].as_str().unwrap();
            assert_eq!(super::link_label(title), case["label"].as_str().unwrap());
        }
        assert_eq!(
            super::artifact_link("[]", "art_1", Some("peer-b")),
            "[art_1](goat-artifact://v1/art_1?host=peer-b)"
        );
    }
}
