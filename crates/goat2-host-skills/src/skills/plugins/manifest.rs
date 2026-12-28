//! What a plugin's own files say about its skills: its manifest, and the marketplace that lists it.
//! Both are data. Nothing they name is ever run.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::MAX_SCAN;
use super::super::safe_fs::{
    Unusable, is_plain_component, plain_relative, read_confined_config, real_within,
};

/// Where the plugins of the harnesses keep their manifest. The first one there is the plugin's.
const MANIFESTS: &[&str] = &[
    "plugin.json",
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    ".grok-plugin/plugin.json",
    ".kimi-plugin/plugin.json",
    ".plugin/plugin.json",
    ".github/plugin/plugin.json",
    "kimi.plugin.json",
];

pub(super) const MARKETPLACES: &[&str] = &[
    ".agents/plugins/marketplace.json",
    ".claude-plugin/marketplace.json",
];

/// Parses JSON, also with comments and trailing commas.
pub(in super::super) fn parse_json(text: &str) -> Option<Value> {
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&plain_json(text)))
        .ok()
}

/// The text without comments and without a comma before a closing bracket.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            (']' | '}', _) => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The manifest of the plugin at dir, None when it has none.
pub(super) fn read(dir: &Path) -> Result<Option<Value>, Unusable> {
    let mut files = MANIFESTS.iter().map(|file| dir.join(file));
    match files.find(|file| file.symlink_metadata().is_ok()) {
        Some(file) => read_confined_config(&file, dir, parse_json),
        None => Ok(None),
    }
}

/// The folders of skills a plugin has: skills/, and what its manifest names in skills.
pub(super) fn skill_folders(dir: &Path, manifest: Option<&Value>) -> Vec<PathBuf> {
    let mut folders = vec![dir.join("skills")];
    let named = manifest.and_then(|m| m.get("skills"));
    let named: Vec<&str> = match named {
        Some(Value::String(one)) => vec![one],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for raw in named.into_iter().take(MAX_SCAN) {
        if let Some(path) = plain_relative(raw).map(|path| dir.join(path))
            && !folders.contains(&path)
        {
            folders.push(path);
        }
    }
    folders.retain(|f| f.is_dir() && real_within(f, dir).is_some());
    folders
}

/// The folder of a plugin that the marketplace at base keeps in its own folder. With name, only a
/// marketplace that calls itself so.
pub(super) fn marketplace_plugin(base: &Path, name: Option<&str>, plugin: &str) -> Option<PathBuf> {
    MARKETPLACES.iter().find_map(|file| {
        let market = read_confined_config(&base.join(file), base, parse_json).ok()??;
        if name.is_some() && market.get("name").and_then(Value::as_str) != name {
            return None;
        }
        let listed = market.get("plugins")?.as_array()?.iter().take(MAX_SCAN);
        let mut same = listed.filter(|p| p.get("name").and_then(Value::as_str) == Some(plugin));
        let source = same.next()?.get("source")?;
        // Any other source is fetched by the harness into its cache.
        let raw = match source {
            Value::String(path) => path,
            _ if source.get("source").and_then(Value::as_str) == Some("local") => {
                source.get("path")?.as_str()?
            }
            _ => return None,
        };
        let below = market.pointer("/metadata/pluginRoot");
        let below = match below.and_then(Value::as_str) {
            Some(root) if !raw.starts_with("./") => base.join(plain_relative(root)?),
            _ => base.to_path_buf(),
        };
        let dir = below.join(plain_relative(raw)?);
        (dir.is_dir() && real_within(&dir, base).is_some()).then_some(dir)
    })
}

/// The plugin's name for $<plugin>:<skill>: the manifest's, else its folder's.
pub(super) fn plugin_name(dir: &Path, manifest: Option<&Value>) -> Option<String> {
    let named = manifest.and_then(|m| m.get("name")).and_then(Value::as_str);
    let folder = dir.file_name().and_then(|name| name.to_str());
    [named, folder]
        .into_iter()
        .flatten()
        .find(|name| is_plain_component(name) && super::is_valid_plugin_component(name))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_with_comments_reads_like_json() {
        let text = r#"{ // one
            "a": "// kept, ]", /* two
            lines */ "b": [1, 2, ], "c": "\"/*",
        }"#;
        let read = parse_json(text).unwrap();
        assert_eq!(
            read,
            serde_json::json!({"a": "// kept, ]", "b": [1, 2], "c": "\"/*"})
        );
        assert_eq!(parse_json("{ /* open"), None);
    }
}
