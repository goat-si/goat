use super::*;

fn options(surface: LiveHtmlSurface) -> LiveHtmlDocumentOptions {
    LiveHtmlDocumentOptions {
        mode: LiveHtmlRenderMode::LiveHtml,
        surface,
        theme: LiveHtmlThemeTokens::default(),
        bridge_nonce: String::new(),
        fullscreen: false,
        compact: false,
        is_final: true,
    }
}

#[test]
fn artifact_document_limit_is_the_artifact_store_limit() {
    assert_eq!(MAX_ARTIFACT_DOCUMENT_BYTES, 1_048_576);
    assert_eq!(LiveHtmlSurface::default(), LiveHtmlSurface::InlineFragment);
    assert_eq!(LiveHtmlSurface::InlineFragment.max_bytes(), 256 * 1024);
}

#[test]
fn each_surface_accepts_its_limit_and_refuses_one_byte_more() {
    for surface in [
        LiveHtmlSurface::InlineFragment,
        LiveHtmlSurface::ArtifactDocument,
    ] {
        let max_bytes = surface.max_bytes();
        // Three-byte characters: the limit counts UTF-8 bytes.
        let mut source = "안".repeat(max_bytes / 3);
        source.push_str(&"x".repeat(max_bytes - source.len()));
        let doc = build_live_html_document(&source, &options(surface)).unwrap();
        assert!(doc.contains(&source));

        source.push('x');
        assert_eq!(
            build_live_html_document(&source, &options(surface)),
            Err(LiveHtmlTooLarge {
                actual_bytes: max_bytes + 1,
                max_bytes,
            })
        );
    }
}

#[test]
fn artifact_document_keeps_late_scripts_and_still_strips_unsafe_tags_there() {
    let filler = "<p>scene</p>".repeat(23_000);
    assert!(filler.len() > 260 * 1024);
    let script = "<script>const ok=(1<<2)<10;/*end*/</script>";
    let page = format!(
        "<!doctype html><html><body>{filler}<base href=\"https://evil.example\"><iframe src=\"https://evil.example\"></iframe>{script}</body></html>"
    );
    let doc = build_live_html_document(&page, &options(LiveHtmlSurface::ArtifactDocument)).unwrap();
    assert!(doc.contains(&filler));
    assert!(doc.contains(script));
    assert!(!doc.contains("<base"));
    assert!(!doc.contains("<iframe"));
    assert!(doc.contains(STRICT_INTERACTIVE_CSP));
    assert!(doc.contains("__goatSandboxEgressLocked"));
}

#[test]
fn artifact_document_leaves_layout_and_page_attributes_to_the_author() {
    let mut opts = options(LiveHtmlSurface::ArtifactDocument);
    opts.fullscreen = true;
    let page = "<html class=\"story\" data-theme=\"light\"><body class=\"page\">x</body></html>";
    let doc = build_live_html_document(page, &opts).unwrap();
    let (head, _) = doc.split_once("</head>").unwrap();
    for clipping in [
        "overflow-y:hidden",
        "overflow-x:hidden",
        "padding:16px",
        ".card",
    ] {
        assert!(!head.contains(clipping), "{clipping}");
    }
    assert!(head.contains("@layer goat-host{:root{color-scheme:dark;"));
    assert!(head.contains("body{margin:0;padding:0}"));
    // The parser drops an author attribute the host tag already has.
    assert!(doc.contains("<html data-goat-live-visual=\"1\">"));
    assert!(doc.contains("<body><div id=\"goat-viz-root\">"));

    opts.surface = LiveHtmlSurface::InlineFragment;
    let inline = build_live_html_document(page, &opts).unwrap();
    assert!(
        inline.contains("<html class=\"dark\" data-theme=\"dark\" data-goat-live-visual=\"1\">")
    );
    assert!(inline.contains("<body class=\"goat-fullscreen\"><div id=\"goat-viz-root\">"));
}

/// Every tag here hides the next ones inside its attribute quotes and then meets a bare `<`, so a
/// tokenizer that restarts at the next character scans to the end once per tag (hours at 1 MiB).
#[test]
fn a_full_size_document_of_tags_hidden_in_quotes_is_sanitized_in_linear_time() {
    let unit = "<a x=\"\" y=\"";
    let mut source = unit.repeat(MAX_ARTIFACT_DOCUMENT_BYTES / unit.len() - 8);
    source.push_str("\"<script>steal()</script>");
    let out = sanitize_fragment(&source, LiveHtmlRenderMode::LiveHtml, true);
    assert!(!out.contains("<a"));
    assert!(!out.contains("<script"));
}
