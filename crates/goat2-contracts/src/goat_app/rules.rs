//! The rules a manifest, a source and a file of an app have to keep.

use std::collections::BTreeSet;

use super::*;

const MAX_TOOL_SCHEMA_BYTES: usize = 16 * 1024;
const MAX_VERSION_CHARS: usize = 64;
const IDLE_TIMEOUT_SECS: std::ops::RangeInclusive<u64> = 5..=3600;

/// The MIME type of a file an app may ship; none for every other kind.
pub fn goat_app_mime(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => return None,
    })
}

/// Files only a program reads. They never become part of a page.
fn is_program_file(path: &str) -> bool {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    matches!(extension, "py" | "mjs" | "cjs" | "json" | "toml" | "sh")
}

pub(super) fn is_page(path: &str) -> bool {
    goat_app_path_ok(path) && path.ends_with(".html")
}

/// Whether `path` stays inside the folder it is joined to, on every system GOAT runs on.
pub fn goat_app_path_ok(path: &str) -> bool {
    path.len() <= 256
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with(['.', ' '])
                && !part.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !part.contains(char::is_control)
                && !is_windows_device(part)
        })
}

/// `nul.js` is the device `NUL` on Windows, in every folder.
fn is_windows_device(name: &str) -> bool {
    let name = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(name.as_str(), "con" | "prn" | "aux" | "nul")
        || (name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && name.ends_with(|c: char| c.is_ascii_digit()))
}

/// `1.2.3` or `v1.2.3`, with or without a pre-release. Without the `v` it is the version in the manifest, so it is no
/// longer than one.
pub fn goat_app_release_tag_ok(tag: &str) -> bool {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let (numbers, pre) = match version.split_once('-') {
        Some((numbers, pre)) => (numbers, Some(pre)),
        None => (version, None),
    };
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let in_pre = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-');
    version.len() <= MAX_VERSION_CHARS
        && numbers.split('.').count() == 3
        && numbers.split('.').all(number)
        && pre.is_none_or(|pre| !pre.is_empty() && pre.bytes().all(in_pre))
}

/// A zip file by its name alone.
pub fn goat_app_release_asset_ok(name: &str) -> bool {
    goat_app_path_ok(name) && !name.contains('/') && name.ends_with(".zip")
}

pub(super) fn repository(owner: &str, repo: &str) -> Result<(), GoatAppInvalid> {
    let name = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !name(owner, 39) || !name(repo, 100) {
        return invalid("owner and repo must name a GitHub repository");
    }
    Ok(())
}

pub(super) fn commit_sha(sha: &str) -> Result<(), GoatAppInvalid> {
    if !is_lower_hex(sha, 40) {
        return invalid("commitSha must be the full 40-character lowercase commit SHA");
    }
    Ok(())
}

pub(super) fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `app.<slug>.<tool>` as its slug and tool.
pub fn split_app_tool(path: &str) -> Option<(&str, &str)> {
    let (slug, tool) = path.strip_prefix("app.")?.split_once('.')?;
    (is_snake(slug, 40) && is_snake(tool, 64)).then_some((slug, tool))
}

fn is_snake(s: &str, max: usize) -> bool {
    let part = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    !s.is_empty() && s.len() <= max && s.bytes().all(part)
}

fn is_kebab(s: &str) -> bool {
    let part = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    s.len() <= 64
        && s.split('-')
            .all(|word| !word.is_empty() && word.bytes().all(part))
}

/// The numbers of `major.minor.patch`, without a pre-release or build part.
fn release(version: &str) -> Option<(u32, u32, u32)> {
    let mut numbers = version.split(['-', '+']).next()?.split('.');
    let mut next = || numbers.next()?.parse().ok();
    let release = (next()?, next()?, next()?);
    numbers.next().is_none().then_some(release)
}

pub(super) fn plain(field: &str, text: &str, max_chars: usize) -> Result<(), GoatAppInvalid> {
    if text.chars().count() > max_chars || text.contains(char::is_control) {
        return invalid(format!(
            "{field} must be one line of at most {max_chars} characters"
        ));
    }
    Ok(())
}

impl GoatAppManifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, GoatAppInvalid> {
        if bytes.len() > GOAT_APP_MAX_MANIFEST_BYTES {
            return invalid("goat-app.json is too large");
        }
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|e| GoatAppInvalid(format!("goat-app.json is not valid: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), GoatAppInvalid> {
        if self.schema_version != GOAT_APP_SCHEMA_VERSION {
            return invalid("schemaVersion must be 1");
        }
        if !is_kebab(&self.id) {
            return invalid("id must be kebab-case, at most 64 characters");
        }
        if !is_snake(&self.slug, 40) {
            return invalid("slug must be a-z, 0-9 and _, at most 40 characters");
        }
        if self.name.trim().is_empty() {
            return invalid("name is empty");
        }
        plain("name", &self.name, 80)?;
        plain("description", &self.description, 1000)?;
        plain("version", &self.version, MAX_VERSION_CHARS)?;
        if self
            .min_goat_version
            .as_deref()
            .is_some_and(|v| release(v).is_none())
        {
            return invalid("minGoatVersion must be major.minor.patch");
        }
        if let Some(from) = &self.remix_of {
            let repo = format!("https://github.com/{}", from.repo);
            GoatAppSource::from_url(&repo, &from.commit_sha)
                .map_err(|e| GoatAppInvalid(format!("remixOf: {e}")))?;
        }
        self.validate_runtime()?;
        self.validate_bridge()?;
        if let Some(mcp) = &self.mcp {
            self.validate_mcp(mcp)?;
        }
        self.ui.as_ref().map_or(Ok(()), |ui| self.validate_ui(ui))
    }

    fn validate_ui(&self, ui: &GoatAppUi) -> Result<(), GoatAppInvalid> {
        plain("ui.icon", &ui.icon, 64)?;
        let slots: BTreeSet<_> = ui.slots.iter().collect();
        if slots.len() != ui.slots.len() || !slots.contains(&ui.default_slot) {
            return invalid("ui.slots must be distinct and hold ui.defaultSlot");
        }
        let sidebar = ui.sidebar.as_ref();
        sidebar.map_or(Ok(()), |sidebar| self.validate_sidebar(sidebar))
    }

    fn validate_runtime(&self) -> Result<(), GoatAppInvalid> {
        let runtime = &self.runtime;
        if !(1..=GOAT_APP_MAX_BUNDLE_BYTES).contains(&runtime.bundle_max_bytes) {
            return invalid("runtime.bundleMaxBytes must be at most 33554432 (32 MiB)");
        }
        if let Some(entry) = &runtime.entry {
            if !is_page(entry) {
                return invalid("runtime.entry must be a relative path to an .html file");
            }
            if self.ui.is_none() {
                return invalid("an app with runtime.entry needs ui, which says where it opens");
            }
        }
        match (self.level, &runtime.sidecar) {
            (1, Some(_)) => invalid("only a level 2 app may have runtime.sidecar"),
            (2, Some(sidecar)) => sidecar.validate(),
            (2, None) if runtime.remote_mcp.is_some() => Ok(()),
            (1, None) if runtime.entry.is_some() || self.is_bridge() => Ok(()),
            (1, None) => invalid(
                "a level 1 app needs runtime.entry, runtime.remoteMcp, a remote_mcp_bearer secret or a webhook",
            ),
            (2, None) => invalid("a level 2 app needs runtime.sidecar or runtime.remoteMcp"),
            _ => invalid("level must be 1 or 2"),
        }
    }

    fn validate_mcp(&self, mcp: &GoatAppMcp) -> Result<(), GoatAppInvalid> {
        if mcp.namespace != format!("app.{}", self.slug) {
            return invalid(format!("mcp.namespace must be app.{}", self.slug));
        }
        if mcp.tools.len() > GOAT_APP_MAX_TOOLS {
            return invalid(format!("an app has at most {GOAT_APP_MAX_TOOLS} tools"));
        }
        let mut names = BTreeSet::new();
        for tool in &mcp.tools {
            if !is_snake(&tool.name, 64) || !names.insert(&tool.name) {
                return invalid("tool names must be distinct, in a-z, 0-9 and _");
            }
            plain("a tool description", &tool.description, 1000)?;
            if let Some(schema) = &tool.input_schema
                && (!schema.is_object() || schema.to_string().len() > MAX_TOOL_SCHEMA_BYTES)
            {
                return invalid("a tool's inputSchema must be an object of at most 16 KiB");
            }
        }
        Ok(())
    }

    /// Whether the GOAT release `version` is new enough. A build without a release number runs everything.
    pub fn runs_on(&self, version: &str) -> bool {
        let needed = self.min_goat_version.as_deref().and_then(release);
        let have = release(version.strip_prefix("goat2-v").unwrap_or(version));
        match (needed, have) {
            (Some(needed), Some(have)) => have == (0, 0, 0) || have >= needed,
            _ => true,
        }
    }

    pub fn tools(&self) -> &[GoatAppTool] {
        self.mcp.as_ref().map_or(&[], |mcp| &mcp.tools)
    }

    /// The pages of the app: its own and the one in the sidebar.
    pub fn pages(&self) -> impl Iterator<Item = &str> {
        let entry = self.runtime.entry.as_deref();
        entry.into_iter().chain(self.sidebar_page())
    }

    /// Whether `path` is of a kind this app may hold.
    pub fn may_hold(&self, path: &str) -> bool {
        path != GOAT_APP_MANIFEST_FILE
            && goat_app_path_ok(path)
            && (goat_app_mime(path).is_some()
                || (self.runtime.sidecar.is_some() && is_program_file(path)))
    }
}

impl GoatAppSidecar {
    fn validate(&self) -> Result<(), GoatAppInvalid> {
        let command = &self.command;
        let named = !command.is_empty()
            && command.len() <= 64
            && !command.starts_with(['.', '-'])
            && command
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !named {
            return invalid("runtime.sidecar.command must be a program name, not a path");
        }
        let long = |arg: &String| arg.len() > 1024 || arg.contains(char::is_control);
        if self.args.len() > 32 || self.args.iter().any(long) {
            return invalid("runtime.sidecar.args are too many or too long");
        }
        if !IDLE_TIMEOUT_SECS.contains(&self.idle_timeout_secs) {
            return invalid("runtime.sidecar.idleTimeoutSecs must be 5 to 3600");
        }
        Ok(())
    }
}
