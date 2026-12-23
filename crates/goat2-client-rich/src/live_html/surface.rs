//! Where a LiveHTML document is shown, its byte limit, and the page CSS of artifact documents.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::MAX_FRAGMENT_BYTES;

/// Largest HTML artifact document in UTF-8 bytes (1 MiB). Equals the artifact store's
/// `ARTIFACT_MAX_TEXT_BYTES`, so every stored HTML artifact can be previewed.
pub const MAX_ARTIFACT_DOCUMENT_BYTES: usize = 1_048_576;

/// The surface a LiveHTML document is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveHtmlSurface {
    /// A visual inside a chat message or card, with GOAT's kit CSS.
    #[default]
    InlineFragment,
    /// A stored HTML artifact shown as its own page: full bleed, scrolled by the page itself.
    ArtifactDocument,
}

impl LiveHtmlSurface {
    /// Largest source this surface renders, in UTF-8 bytes.
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::InlineFragment => MAX_FRAGMENT_BYTES,
            Self::ArtifactDocument => MAX_ARTIFACT_DOCUMENT_BYTES,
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

/// Host CSS of an artifact document. The web renders the same artifact without any host CSS, so this
/// has no kit, no page padding, and no clipping: an `overflow` other than `visible` on the body or the
/// root can make it a scroll container, which stops the page's own `position: sticky` scenes.
/// `height:100%` lets `html,body{height:100%}` pages reach through the root element.
pub(super) const ARTIFACT_DOCUMENT_CSS: &str = concat!(
    ":root{--hairline-width:1px}",
    "@media (resolution >= 1.5x){:root{--hairline-width:0.5px}}",
    "html{background:transparent;color:var(--color-foreground);font-family:var(--font-sans);-webkit-text-size-adjust:100%}",
    "body{margin:0;padding:0}",
    "#goat-viz-root{width:100%;height:100%;min-width:0;overflow-y:visible}",
    ".goat-svg-stage{width:100%;display:flex;align-items:center;justify-content:center}",
    ".goat-svg-stage svg{max-width:100%;height:auto;display:block}"
);
