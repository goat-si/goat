//! Where a LiveHTML document is shown, its byte limit, and the page CSS of artifact documents.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::MAX_FRAGMENT_BYTES;

/// Largest HTML artifact document in UTF-8 bytes (1 MiB). Equals the artifact store's
/// `ARTIFACT_MAX_TEXT_BYTES`, so every stored HTML artifact can be previewed.
pub const MAX_ARTIFACT_DOCUMENT_BYTES: usize = 1_048_576;

/// Largest `html.render` page the Android app patches into its shell (4 MiB). The host inlines the images of such a page.
pub const MAX_HOST_RENDER_BYTES: usize = 4 * 1024 * 1024;

/// The surface a LiveHTML document is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveHtmlSurface {
    /// A visual inside a chat message or card, with GOAT's kit CSS.
    #[default]
    InlineFragment,
    /// A stored HTML artifact shown as its own page: the source keeps its `<html>`, `<head>` and
    /// `<body>`, behind the host's CSP and egress lockdown. The WebView must draw an opaque white
    /// canvas, as a browser does.
    ArtifactDocument,
    /// The page Android keeps loaded and patches, with the runtime behind the native bridge.
    StreamShell,
    /// The content of an `html.render` page the host stored, patched into a [`Self::StreamShell`].
    HostRender,
}

impl LiveHtmlSurface {
    /// Largest source this surface renders, in UTF-8 bytes.
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::InlineFragment | Self::StreamShell => MAX_FRAGMENT_BYTES,
            Self::ArtifactDocument => MAX_ARTIFACT_DOCUMENT_BYTES,
            Self::HostRender => MAX_HOST_RENDER_BYTES,
        }
    }

    /// Refuses a source over the limit. A source is never cut to fit.
    pub const fn check_size(self, raw: &str) -> Result<(), LiveHtmlTooLarge> {
        let actual_bytes = raw.len();
        let max_bytes = self.max_bytes();
        if actual_bytes > max_bytes {
            return Err(LiveHtmlTooLarge {
                actual_bytes,
                max_bytes,
            });
        }
        Ok(())
    }
}

/// The source is over its surface's limit, so no document was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("HTML is too large to preview: {actual_bytes} bytes, limit {max_bytes} bytes")]
pub struct LiveHtmlTooLarge {
    pub actual_bytes: usize,
    pub max_bytes: usize,
}

/// Host CSS of an artifact document. The web renders the same artifact without host CSS, so there are no
/// theme variables, kit styles, or colors here: a dark theme must not recolor a page written for a
/// browser's white canvas. Nothing sets `overflow` on the page, which would stop its `position: sticky`.
/// The layer lets every author rule win. The exception is the clipping of a page saved from a chat
/// visual, which brings the chat's own `#goat-viz-root` rules. SVG artifacts use the root and the stage.
pub(super) const ARTIFACT_DOCUMENT_CSS: &str = concat!(
    "@layer goat-host{",
    "body{margin:0;padding:0}",
    "#goat-viz-root{width:100%;min-width:0;overflow-y:visible!important}",
    ".goat-svg-stage{width:100%;display:flex;align-items:center;justify-content:center}",
    ".goat-svg-stage svg{max-width:100%;height:auto;display:block}",
    "}"
);

/// The chart runtime reads these and takes the colors of a dark theme without them. An artifact is on a white canvas.
pub(super) const ARTIFACT_CHART_CSS: &str = "@layer goat-host{:root{--foreground:#15171b;--muted-foreground:#363e49;--border:#dcdfe5;--card:#fdfdfe}}";

/// Whether a page starts with a doctype, after white space and comments as HTML allows. A page without
/// one renders in quirks mode in a browser, so it does the same as an artifact document.
pub(super) fn has_doctype(raw: &str) -> bool {
    let mut rest = raw.trim_ascii_start();
    while let Some(comment) = rest.strip_prefix("<!--") {
        let Some(end) = comment.find("-->") else {
            return false;
        };
        rest = comment[end + 3..].trim_ascii_start();
    }
    rest.get(..9)
        .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"))
}
