//! Source validation and preparation for the HTML preview browser.
//!
//! The browser itself must isolate the page from local files and private networks, as v1's
//! `htmlRender/headlessChrome.ts` and `publicProxy.ts` do. These helpers do not launch it.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{HtmlRenderError, MAX_HTML_LENGTH, MAX_PATH_LENGTH, Reach, Source, scan};

/// v1 `mcp/toolkits/html/tools.ts`: preview's optional arguments.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewArgs {
    pub html: Option<String>,
    pub path: Option<String>,
    pub width: Option<i64>,
    pub appearance: Option<Appearance>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PreviewInputError {
    #[error("Pass exactly one of html or path.")]
    Source,
    #[error("Pass html instead of path: only full-access threads may pass a path.")]
    PathDenied,
    #[error("Inline HTML must be between 1 and 262144 bytes (256 KiB).")]
    HtmlLength,
    #[error("The path is too long.")]
    PathLength,
}

impl PreviewArgs {
    /// v1 handlers.ts `pageSource`: check access before reading a path.
    pub fn source(&self, full_access: bool) -> Result<Source, PreviewInputError> {
        match (&self.html, &self.path) {
            (Some(html), None) => {
                if html.is_empty() || html.len() > MAX_HTML_LENGTH {
                    return Err(PreviewInputError::HtmlLength);
                }
                Ok(Source::Html(html.clone()))
            }
            (None, Some(path)) => {
                if !full_access {
                    return Err(PreviewInputError::PathDenied);
                }
                if path.encode_utf16().count() > MAX_PATH_LENGTH {
                    return Err(PreviewInputError::PathLength);
                }
                Ok(Source::Path(path.clone()))
            }
            _ => Err(PreviewInputError::Source),
        }
    }

    /// v1 HtmlRender.ts:625-629 clamps the requested width, rather than rejecting it.
    pub fn width(&self) -> i64 {
        self.width.unwrap_or(728).clamp(240, 1600)
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance.unwrap_or(Appearance::Dark)
    }
}

/// Prepare a preview like v1 HtmlRender.ts:630-632: missing images are reported, not refused.
pub fn prepare(
    source: Source,
    internal: Option<&Path>,
    allow_local_images: bool,
) -> Result<(String, Vec<String>), HtmlRenderError> {
    prepare_for(source, Reach::unfenced(internal), allow_local_images)
}

/// [prepare] with the files that the caller can reach.
pub fn prepare_for(
    source: Source,
    reach: Reach<'_>,
    allow_local_images: bool,
) -> Result<(String, Vec<String>), HtmlRenderError> {
    let html = match source {
        Source::Html(html) => {
            if html.len() > MAX_HTML_LENGTH {
                return Err(HtmlRenderError::TooLarge { size: html.len() });
            }
            html
        }
        Source::Path(path) => super::read_page_file_for(&path, reach)?,
    };
    // Metric-compatible fallback font stack for headless screenshot capture.
    let bootstrap = format!(
        "{}<style>:root{{--font-sans:\"Liberation Sans\",Arimo,Arial,Helvetica,sans-serif;--font-mono:\"Liberation Mono\",Cousine,Menlo,Consolas,monospace}}</style>",
        super::BOOTSTRAP
    );
    let page = scan::inject_bootstrap(&html, &bootstrap);
    if allow_local_images {
        super::inline_local_images(&page, reach)
    } else {
        let mut seen = std::collections::HashSet::new();
        let missing = scan::find_local_images(&page)
            .into_iter()
            .map(|(start, end)| page[start..end].to_string())
            .filter(|path| seen.insert(path.clone()))
            .collect();
        Ok((page, missing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(json: &str) -> PreviewArgs {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn requires_one_source_and_full_access_for_path() {
        assert_eq!(args("{}").source(true), Err(PreviewInputError::Source));
        assert_eq!(
            args(r#"{"html":"x","path":"/x.html"}"#).source(true),
            Err(PreviewInputError::Source)
        );
        assert_eq!(
            args(r#"{"path":"/x.html"}"#).source(false),
            Err(PreviewInputError::PathDenied)
        );
        assert_eq!(
            args(r#"{"path":"/x.html"}"#).source(true),
            Ok(Source::Path("/x.html".into()))
        );
    }

    #[test]
    fn clamps_width_and_defaults_appearance() {
        assert_eq!(args("{}").width(), 728);
        assert_eq!(args(r#"{"width":1}"#).width(), 240);
        assert_eq!(args(r#"{"width":2000}"#).width(), 1600);
        assert_eq!(args("{}").appearance(), Appearance::Dark);
        assert_eq!(
            args(r#"{"appearance":"light"}"#).appearance(),
            Appearance::Light
        );
    }

    #[test]
    fn inline_html_size_uses_utf8_byte_budget() {
        let empty = args(r#"{"html":""}"#);
        assert_eq!(empty.source(true), Err(PreviewInputError::HtmlLength));
        let mut input = args(r#"{"html":"ok"}"#);
        input.html = Some("a".repeat(MAX_HTML_LENGTH));
        assert!(input.source(false).is_ok());
        input.html.as_mut().unwrap().push('x');
        assert_eq!(input.source(false), Err(PreviewInputError::HtmlLength));
    }

    #[test]
    fn path_limit_uses_utf16_units_and_unknown_fields_are_rejected() {
        let mut input = args(r#"{"path":"/x.html"}"#);
        input.path = Some("😀".repeat(MAX_PATH_LENGTH / 2));
        assert!(input.source(true).is_ok());
        input.path.as_mut().unwrap().push('x');
        assert_eq!(input.source(true), Err(PreviewInputError::PathLength));
        assert!(serde_json::from_str::<PreviewArgs>(r#"{"html":"x","extra":true}"#).is_err());
        assert!(serde_json::from_str::<PreviewArgs>(r#"{"width":1.5}"#).is_err());
        assert!(serde_json::from_str::<PreviewArgs>(r#"{"appearance":"sepia"}"#).is_err());
    }

    #[test]
    fn preparation_reports_missing_images_and_accepts_viewport_heights() {
        let (_, missing) = prepare(
            Source::Html("<img src=\"/nonexistent-goat-preview-test.png\">".into()),
            None,
            true,
        )
        .unwrap();
        assert_eq!(missing, ["/nonexistent-goat-preview-test.png"]);
        let (page, missing_vh) = prepare(
            Source::Html("<style>div{height:10vh}</style><div>ok</div>".into()),
            None,
            true,
        )
        .expect("viewport height units are clamped at runtime, not rejected");
        assert!(missing_vh.is_empty());
        assert!(page.contains("tracksViewportHeight"));
    }

    #[test]
    fn supervised_preview_does_not_inline_local_images_even_in_scripts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let dir = tempfile::tempdir_in(root).unwrap();
        let path = dir.path().join("private.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\ncontents").unwrap();
        let path = path.to_str().unwrap();
        let html = format!("<img src=\"{path}\"><script>const image='{path}'</script>");
        let (page, missing) = prepare(Source::Html(html), None, false).unwrap();
        assert_eq!(missing, [path]);
        assert!(page.contains(path));
        assert!(!page.contains("data:image/png;base64,"));
    }
}
