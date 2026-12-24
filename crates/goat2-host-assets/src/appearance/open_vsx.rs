//! Color themes from Open VSX: search, and import of one extension. Limits, licenses and theme ids are those of the
//! web client (apps/web/src/openVsxThemes.ts, openVsxThemeLibrary.ts), so an extension installed by either side
//! replaces itself. Only open-vsx.org and its download host are ever asked, also after a redirect. A package is
//! checked against its checksum and read in memory; nothing is unpacked to disk.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::time::Duration;

use goat2_contracts::{
    EnvironmentThemeRecord, OpenVsxImportResult, OpenVsxSearchResult, OpenVsxSkippedTheme,
    OpenVsxThemeExtension,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;
use zip::ZipArchive;

use super::vscode_import::{self, ConvertedTheme, cut_utf16, humanize, parse_jsonc};

const REGISTRY: &str = "https://open-vsx.org";
const DOWNLOAD_HOST: &str = "openvsx.eclipsecontent.org";
const MAX_REDIRECTS: usize = 3;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const PAGE_SIZE: u32 = 16;
const MAX_OFFSET: u32 = 10_000;
const MAX_QUERY_CHARS: usize = 128;

const MAX_SEARCH_BYTES: usize = 512 * 1024;
const MAX_DETAIL_BYTES: usize = 256 * 1024;
const MAX_CHECKSUM_BYTES: usize = 256;
const MAX_PACKAGE_BYTES: usize = 20 * 1024 * 1024;
const MAX_ENTRIES: usize = 5_000;
const MAX_UNPACKED_BYTES: u64 = 100 * 1024 * 1024;
const MAX_RATIO: u64 = 200;
const MAX_FILE_BYTES: u64 = vscode_import::MAX_THEME_FILE_BYTES as u64;
const MAX_THEMES: usize = 40;
const MAX_INCLUDE_DEPTH: usize = 8;
const MAX_THEME_FILES: usize = MAX_THEMES * MAX_INCLUDE_DEPTH;
const MAX_PATH_BYTES: usize = 1_024;
const LICENSES: &[&str] = &[
    "0BSD",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "CC0-1.0",
    "ISC",
    "MIT",
    "MPL-2.0",
    "Unlicense",
];

/// Why a search or an import failed, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenVsxError {
    #[error("That is not a valid search or extension name.")]
    InvalidRequest,
    #[error("Open VSX has no such extension.")]
    NotFound,
    #[error("Open VSX is unavailable right now.")]
    Unavailable,
    #[error("Open VSX sent more than GOAT reads safely.")]
    TooLarge,
    #[error("That extension's license does not allow importing its themes.")]
    UnsupportedLicense,
    #[error("That extension failed its integrity check.")]
    ChecksumMismatch,
    #[error("That extension package is not safe to open: {0}.")]
    UnsafePackage(&'static str),
    #[error("That extension has no color theme GOAT can read.")]
    NoThemes,
}

pub struct OpenVsx {
    client: reqwest::Client,
    registry: Url,
    /// One import at a time: each may hold a whole package in memory.
    importing: tokio::sync::Mutex<()>,
}

fn is_trusted(url: &Url, registry: &Url) -> bool {
    let is_registry = url.origin() == registry.origin();
    let is_download_host = url.scheme() == "https"
        && url.host_str() == Some(DOWNLOAD_HOST)
        && url.port_or_known_default() == Some(443);
    (is_registry || is_download_host) && url.username().is_empty() && url.password().is_none()
}

/// A namespace, name or version as one path segment.
fn is_segment(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text.bytes().any(|b| b.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

struct Detail {
    extension: OpenVsxThemeExtension,
    package: Url,
    checksum: Url,
}

impl OpenVsx {
    pub fn new() -> Result<Self, String> {
        Self::at(REGISTRY)
    }

    fn at(registry: &str) -> Result<Self, String> {
        let registry = Url::parse(registry).map_err(|e| e.to_string())?;
        let trusted = registry.clone();
        let client = reqwest::Client::builder()
            .user_agent("GOAT")
            .connect_timeout(SEARCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > MAX_REDIRECTS || !is_trusted(attempt.url(), &trusted)
                {
                    attempt.error("redirect to another host")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            registry,
            importing: tokio::sync::Mutex::new(()),
        })
    }

    async fn fetch(
        &self,
        url: Url,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, OpenVsxError> {
        if !is_trusted(&url, &self.registry) {
            return Err(OpenVsxError::Unavailable);
        }
        let read = async {
            let mut response = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|_| OpenVsxError::Unavailable)?;
            match response.status().as_u16() {
                200 => {}
                404 => return Err(OpenVsxError::NotFound),
                _ => return Err(OpenVsxError::Unavailable),
            }
            if response.content_length().is_some_and(|n| n > limit as u64) {
                return Err(OpenVsxError::TooLarge);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| OpenVsxError::Unavailable)?
            {
                if bytes.len() + chunk.len() > limit {
                    return Err(OpenVsxError::TooLarge);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        };
        tokio::time::timeout(timeout, read)
            .await
            .unwrap_or(Err(OpenVsxError::Unavailable))
    }

    async fn fetch_json(&self, url: Url, limit: usize) -> Result<Value, OpenVsxError> {
        let bytes = self.fetch(url, limit, SEARCH_TIMEOUT).await?;
        serde_json::from_slice(&bytes).map_err(|_| OpenVsxError::Unavailable)
    }

    fn api(&self, segments: &[&str]) -> Result<Url, OpenVsxError> {
        let mut url = self.registry.clone();
        url.path_segments_mut()
            .map_err(|()| OpenVsxError::Unavailable)?
            .push("api")
            .extend(segments);
        Ok(url)
    }

    /// Theme extensions whose license allows an import, most downloaded first.
    pub async fn search(
        &self,
        query: &str,
        offset: u32,
    ) -> Result<OpenVsxSearchResult, OpenVsxError> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS || offset > MAX_OFFSET {
            return Err(OpenVsxError::InvalidRequest);
        }
        let mut url = self.api(&["-", "search"])?;
        url.query_pairs_mut()
            .append_pair("query", query)
            .append_pair("category", "Themes")
            .append_pair("sortBy", "downloadCount")
            .append_pair("sortOrder", "desc")
            .append_pair("size", &PAGE_SIZE.to_string())
            .append_pair("offset", &offset.to_string());
        let found = self.fetch_json(url, MAX_SEARCH_BYTES).await?;
        let entries = found
            .get("extensions")
            .and_then(Value::as_array)
            .ok_or(OpenVsxError::Unavailable)?;
        // The search result carries no license; each extension's own page does.
        let details = entries.iter().take(PAGE_SIZE as usize).filter_map(|entry| {
            let name = |key: &str| entry.get(key)?.as_str().filter(|s| is_segment(s));
            Some(self.detail(name("namespace")?, name("name")?, None))
        });
        let details = futures_util::future::join_all(details).await;
        if !details.is_empty()
            && details
                .iter()
                .all(|d| matches!(d, Err(OpenVsxError::Unavailable)))
        {
            return Err(OpenVsxError::Unavailable);
        }
        Ok(OpenVsxSearchResult {
            extensions: details
                .into_iter()
                .filter_map(|detail| Some(detail.ok()?.extension))
                .collect(),
            offset,
            total_size: found
                .get("totalSize")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or_default(),
        })
    }

    async fn detail(
        &self,
        namespace: &str,
        name: &str,
        version: Option<&str>,
    ) -> Result<Detail, OpenVsxError> {
        let segments: Vec<&str> = [namespace, name].into_iter().chain(version).collect();
        let detail = self
            .fetch_json(self.api(&segments)?, MAX_DETAIL_BYTES)
            .await?;
        let text = |key: &str| {
            let text = detail.get(key).and_then(Value::as_str).unwrap_or_default();
            text.trim().to_owned()
        };
        let license = text("license");
        if !LICENSES.contains(&license.as_str()) {
            return Err(OpenVsxError::UnsupportedLicense);
        }
        let file = |key: &str| {
            let url = Url::parse(detail.get("files")?.get(key)?.as_str()?).ok()?;
            is_trusted(&url, &self.registry).then_some(url)
        };
        let extension = OpenVsxThemeExtension {
            namespace: text("namespace"),
            name: text("name"),
            version: text("version"),
            display_name: Some(text("displayName"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| text("name")),
            description: text("description"),
            download_count: detail
                .get("downloadCount")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            license,
        };
        let same = extension.namespace.eq_ignore_ascii_case(namespace)
            && extension.name.eq_ignore_ascii_case(name)
            && version.is_none_or(|v| v == extension.version);
        match (file("download"), file("sha256")) {
            (Some(package), Some(checksum)) if same && is_segment(&extension.version) => {
                Ok(Detail {
                    extension,
                    package,
                    checksum,
                })
            }
            _ => Err(OpenVsxError::Unavailable),
        }
    }

    /// Downloads one extension and converts its color themes. Saves nothing.
    pub async fn import(
        &self,
        namespace: &str,
        name: &str,
        version: Option<&str>,
        now: &str,
    ) -> Result<OpenVsxImportResult, OpenVsxError> {
        if ![Some(namespace), Some(name), version]
            .into_iter()
            .flatten()
            .all(is_segment)
        {
            return Err(OpenVsxError::InvalidRequest);
        }
        let _one = self.importing.lock().await;
        let detail = self.detail(namespace, name, version).await?;
        let checksum = self
            .fetch(detail.checksum, MAX_CHECKSUM_BYTES, SEARCH_TIMEOUT)
            .await?;
        let checksum = String::from_utf8(checksum).unwrap_or_default();
        let expected = checksum
            .split_whitespace()
            .next()
            .filter(|sum| sum.len() == 64)
            .ok_or(OpenVsxError::ChecksumMismatch)?
            .to_ascii_lowercase();
        let package = self
            .fetch(detail.package, MAX_PACKAGE_BYTES, DOWNLOAD_TIMEOUT)
            .await?;
        if hex(&Sha256::digest(&package)) != expected {
            return Err(OpenVsxError::ChecksumMismatch);
        }
        let now = now.to_owned();
        tokio::task::spawn_blocking(move || read_package(package, &detail.extension, &now))
            .await
            .map_err(|_| OpenVsxError::Unavailable)?
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn short_hash(text: &str, bytes: usize) -> String {
    hex(&Sha256::digest(text)[..bytes])
}

struct Package {
    zip: ZipArchive<Cursor<Vec<u8>>>,
    files_read: usize,
}

impl Package {
    fn open(bytes: Vec<u8>) -> Result<Self, OpenVsxError> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))
            .map_err(|_| OpenVsxError::UnsafePackage("it cannot be read"))?;
        if zip.len() > MAX_ENTRIES {
            return Err(OpenVsxError::UnsafePackage("it has too many files"));
        }
        let mut total = 0u64;
        for index in 0..zip.len() {
            let entry = zip
                .by_index_raw(index)
                .map_err(|_| OpenVsxError::UnsafePackage("it cannot be read"))?;
            let (packed, unpacked) = (entry.compressed_size(), entry.size());
            total = total.saturating_add(unpacked);
            if total > MAX_UNPACKED_BYTES {
                return Err(OpenVsxError::UnsafePackage("it unpacks to too much"));
            }
            if unpacked > packed.saturating_mul(MAX_RATIO) {
                return Err(OpenVsxError::UnsafePackage("it is compressed too tightly"));
            }
        }
        Ok(Self { zip, files_read: 0 })
    }

    /// A JSON file of the package. The size is counted while unpacking, whatever the directory says.
    fn json(&mut self, path: &str) -> Result<Map<String, Value>, String> {
        self.files_read += 1;
        if self.files_read > MAX_THEME_FILES {
            return Err("the extension has too many theme files".into());
        }
        let file = self
            .zip
            .by_name(path)
            .map_err(|_| "its file is missing".to_owned())?;
        let mut text = Vec::new();
        file.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut text)
            .map_err(|_| "its file cannot be read".to_owned())?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err("its file is too large".into());
        }
        let text = String::from_utf8(text).map_err(|_| "its file is not text".to_owned())?;
        match parse_jsonc(&text) {
            Some(Value::Object(object)) => Ok(object),
            _ => Err("its file is not JSON".into()),
        }
    }

    /// A theme with the colors of the files it includes under its own.
    fn theme(&mut self, path: &str, above: &mut Vec<String>) -> Result<Map<String, Value>, String> {
        if above.len() >= MAX_INCLUDE_DEPTH || above.iter().any(|p| p == path) {
            return Err("its files include each other too deeply".into());
        }
        let mut theme = self.json(path)?;
        let Some(include) = theme.get("include").and_then(Value::as_str) else {
            return Ok(theme);
        };
        let include =
            package_path(include, path).ok_or("it includes a file outside the extension")?;
        above.push(path.to_owned());
        let base = self.theme(&include, above)?;
        above.pop();
        for (key, value) in base {
            match (theme.get_mut(&key), value) {
                (Some(Value::Object(own)), Value::Object(base)) => {
                    for (key, value) in base {
                        own.entry(key).or_insert(value);
                    }
                }
                (Some(_), _) => {}
                (None, value) => {
                    theme.insert(key, value);
                }
            }
        }
        Ok(theme)
    }
}

/// A path written in the package, as the name of the entry it means. None when it leaves the extension.
fn package_path(path: &str, from: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    if path.len() > MAX_PATH_BYTES
        || path.starts_with('/')
        || path.contains('\0')
        || path.as_bytes().get(1) == Some(&b':')
    {
        return None;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            // The first part is always "extension".
            ".." if parts.len() <= 1 => return None,
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

struct Found {
    theme: ConvertedTheme,
    /// The file's name, to tell themes of one name apart.
    stem: String,
    id: String,
}

fn read_package(
    bytes: Vec<u8>,
    extension: &OpenVsxThemeExtension,
    now: &str,
) -> Result<OpenVsxImportResult, OpenVsxError> {
    let mut package = Package::open(bytes)?;
    let manifest = package
        .json("extension/package.json")
        .map_err(|_| OpenVsxError::UnsafePackage("it has no readable manifest"))?;
    let is = |key: &str, want: &str| {
        manifest
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|have| have.trim().eq_ignore_ascii_case(want))
    };
    if !(is("publisher", &extension.namespace)
        && is("name", &extension.name)
        && is("version", &extension.version)
        && is("license", &extension.license))
    {
        return Err(OpenVsxError::UnsafePackage(
            "it is not the extension it was listed as",
        ));
    }
    let entries = manifest
        .get("contributes")
        .and_then(|c| c.get("themes"))
        .and_then(Value::as_array)
        .ok_or(OpenVsxError::NoThemes)?;
    if entries.len() > MAX_THEMES {
        return Err(OpenVsxError::UnsafePackage("it has too many themes"));
    }

    let extension_id = format!("{}.{}", extension.namespace, extension.name).to_ascii_lowercase();
    let theme_id = |source: &str| {
        format!(
            "ovx-theme-{}",
            short_hash(&format!("{extension_id}:{source}"), 6)
        )
    };
    let mut found = Vec::new();
    let mut skipped = Vec::new();
    let mut uses: BTreeMap<String, usize> = BTreeMap::new();
    for entry in entries {
        let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::trim);
        let label = text("label")
            .filter(|label| !label.is_empty())
            .unwrap_or(&extension.display_name);
        let converted = text("path")
            .and_then(|path| package_path(path, "extension/"))
            .ok_or_else(|| "its file is not in the extension".to_owned())
            .and_then(|path| {
                let mut theme = package.theme(&path, &mut Vec::new())?;
                theme.insert("displayName".into(), label.into());
                let kind = match text("uiTheme") {
                    Some("vs") => Some("light"),
                    Some("vs-dark") => Some("dark"),
                    other => other.filter(|t| t.starts_with("hc-")),
                };
                if let Some(kind) = kind {
                    theme.insert("type".into(), kind.into());
                }
                let theme = vscode_import::convert(&theme, None).map_err(|e| e.to_string())?;
                Ok((theme, path))
            });
        match converted {
            Ok((theme, path)) => {
                let nth = uses.entry(path.clone()).or_default();
                let source = if *nth == 0 {
                    path.clone()
                } else {
                    format!("{path}\0{nth}")
                };
                *nth += 1;
                let file = path.rsplit('/').next().unwrap_or_default();
                found.push(Found {
                    theme,
                    stem: humanize(file.rsplit_once('.').map_or(file, |(stem, _)| stem)),
                    id: theme_id(&source),
                });
            }
            Err(reason) => skipped.push(OpenVsxSkippedTheme {
                label: cut_utf16(label, 48),
                reason,
            }),
        }
    }

    name_apart(&mut found);
    let prefix = format!(
        "custom-ovx-{}-",
        short_hash(&format!("open-vsx:{extension_id}"), 5)
    );
    let host_id = |id: &str| format!("{prefix}{}", id.trim_start_matches("ovx-"));
    let mut themes: Vec<EnvironmentThemeRecord> = Vec::new();
    for group in families(found) {
        match <[Found; 2]>::try_from(group.themes) {
            Ok([light, dark]) => {
                let mut ids = [light.id, dark.id];
                ids.sort();
                let id = host_id(&theme_id(&ids.join(":")));
                themes.push(ConvertedTheme::pair(
                    light.theme,
                    dark.theme,
                    group.name,
                    id,
                    now,
                ));
            }
            Err(single) => themes.extend(
                single
                    .into_iter()
                    .map(|found| found.theme.into_record(host_id(&found.id), now)),
            ),
        }
    }
    let theme = themes.first().cloned().ok_or(OpenVsxError::NoThemes)?;
    Ok(OpenVsxImportResult {
        theme,
        themes,
        skipped,
    })
}

/// Gives themes of one name different names: the file's name, then a number.
fn name_apart(found: &mut [Found]) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in found.iter() {
        *counts.entry(f.theme.label.to_lowercase()).or_default() += 1;
    }
    let mut taken = BTreeSet::new();
    for f in found {
        if counts[&f.theme.label.to_lowercase()] > 1 && !f.stem.is_empty() {
            f.theme.label = cut_utf16(&f.stem, 48);
        }
        let base = f.theme.label.clone();
        let mut number = 2;
        while !taken.insert(f.theme.label.to_lowercase()) {
            let suffix = format!(" {number}");
            f.theme.label = cut_utf16(&base, 48 - suffix.len()) + &suffix;
            number += 1;
        }
    }
}

struct Family {
    name: String,
    /// Exactly one light and one dark theme, in that order, or one theme alone.
    themes: Vec<Found>,
}

/// Puts "Solar Light" and "Solar Dark" together when there is exactly one of each.
fn families(found: Vec<Found>) -> Vec<Family> {
    let stem = |label: &str| {
        label
            .split_whitespace()
            .filter(|word| {
                let word = word.trim_matches(|c: char| !c.is_alphanumeric());
                !word.eq_ignore_ascii_case("light") && !word.eq_ignore_ascii_case("dark")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut groups: Vec<Family> = Vec::new();
    for f in found {
        let name = stem(&f.theme.label);
        let can_pair = name != f.theme.label && name.chars().any(|c| c.is_ascii_alphanumeric());
        match groups.iter_mut().find(|g| can_pair && g.name == name) {
            Some(group) => group.themes.push(f),
            None => groups.push(Family {
                name: if can_pair {
                    name
                } else {
                    f.theme.label.clone()
                },
                themes: vec![f],
            }),
        }
    }
    let mut out = Vec::new();
    for mut group in groups {
        group.themes.sort_by_key(|f| f.theme.dark);
        let is_pair =
            matches!(&group.themes[..], [light, dark] if !light.theme.dark && dark.theme.dark);
        if is_pair {
            out.push(group);
        } else {
            out.extend(group.themes.into_iter().map(|f| Family {
                name: f.theme.label.clone(),
                themes: vec![f],
            }));
        }
    }
    out
}

#[cfg(test)]
#[path = "open_vsx_tests.rs"]
mod tests;
