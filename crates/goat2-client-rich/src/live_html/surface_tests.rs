use super::*;

fn options(surface: LiveHtmlSurface) -> LiveHtmlDocumentOptions {
    LiveHtmlDocumentOptions {
        mode: LiveHtmlRenderMode::LiveHtml,
        surface,
        theme: LiveHtmlThemeTokens::default(),
        bridge_nonce: String::new(),
        title: None,
        fullscreen: false,
        compact: false,
        is_final: true,
    }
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
fn artifact_document_is_the_authors_own_page_behind_the_host_head() {
    let mut opts = options(LiveHtmlSurface::ArtifactDocument);
    opts.fullscreen = true;
    opts.compact = true;
    opts.theme
        .tokens
        .insert("--color-foreground".to_owned(), "#f5f5f5".to_owned());
    let page = "<html class=\"story\" data-theme=\"light\"><head><title>t</title></head><body class=\"page\"><main>x</main></body></html>";
    let doc = build_live_html_document(&format!("<!doctype html>{page}"), &opts).unwrap();
    let (head, body) = doc.split_once("</head>\n").unwrap();
    assert_eq!(body, page);
    assert!(head.starts_with("<!doctype html>\n<html data-goat-live-visual=\"1\">"));
    assert!(head.contains(STRICT_INTERACTIVE_CSP));
    assert!(head.contains("__goatSandboxEgressLocked"));
    let (_, css) = head.split_once("<style id=\"goat-document\">").unwrap();
    let (css, _) = css.split_once("</style>").unwrap();
    assert!(css.starts_with("@layer goat-host{body{margin:0;padding:0}"));
    for host_styling in ["hidden", "color", "font", "16px", ".card"] {
        assert!(!css.contains(host_styling), "{host_styling}");
    }

    opts.surface = LiveHtmlSurface::InlineFragment;
    let inline = build_live_html_document("<p>x</p>", &opts).unwrap();
    assert!(
        inline.contains("<html class=\"dark\" data-theme=\"dark\" data-goat-live-visual=\"1\">")
    );
    assert!(inline.contains(
        "<body class=\"goat-fullscreen\"><div id=\"goat-viz-root\" data-density=\"compact\"><p>x</p></div></body>"
    ));
}

#[test]
fn artifact_document_keeps_the_rendering_mode_and_drops_a_byte_order_mark() {
    let opts = options(LiveHtmlSurface::ArtifactDocument);
    for (source, standards) in [
        ("<!DOCTYPE html><p>x</p>", true),
        ("\u{feff}\n<!-- saved --><!doctype html><p>x</p>", true),
        ("<html><body><p>x</p></body></html>", false),
        ("안녕하세요", false),
    ] {
        let doc = build_live_html_document(source, &opts).unwrap();
        assert_eq!(
            doc.starts_with("<!doctype html>\n<html"),
            standards,
            "{source}"
        );
        assert!(standards || doc.starts_with("<html"), "{source}");
        assert!(!doc.contains('\u{feff}'));
    }
}

#[test]
fn an_artifact_page_gets_only_the_runtime_and_bridge_it_needs() {
    let mut opts = options(LiveHtmlSurface::ArtifactDocument);
    let build = |page: &str, opts: &LiveHtmlDocumentOptions| {
        let doc = build_live_html_document(page, opts).unwrap();
        let (head, _) = doc.split_once("</head>\n").unwrap();
        head.to_owned()
    };
    let plain = build("<body>trygoat.ai</body>", &opts);
    assert!(!plain.contains("__goatBridge") && !plain.contains("__goatChartRuntimeInit"));
    let saved = "<script>var p={__goatBridge:true}</script><button onclick=\"goat.openLink()\">";
    assert!(!build(saved, &opts).contains("__goatBridge"));

    let page = "<body><script src=\"https://unpkg.com/chart.js@4\"></script><script>new Chart(c,{});goat.openLink('x')</script>";
    let ios = build(page, &opts);
    assert!(ios.contains("__goatBridge") && ios.contains("--card:#fdfdfe"));
    assert!(ios.find("__goatSandboxEgressLocked") < ios.find("__goatChartRuntimeInit"));
    assert!(
        !build_live_html_document(page, &opts)
            .unwrap()
            .contains("unpkg")
    );

    opts.bridge_nonce = "nonce-1".to_owned();
    let android = build(page, &opts);
    assert!(android.contains("nonce-1") && android.contains("GoatLiveVisualBridge"));
    assert!(!android.contains("__goatBridge"));
}

#[test]
fn an_svg_has_the_static_script_policy_on_every_surface() {
    let source = "<svg onload=\"steal()\"><script>steal()</script><circle r=\"4\"/></svg>";
    for surface in [
        LiveHtmlSurface::InlineFragment,
        LiveHtmlSurface::ArtifactDocument,
    ] {
        let mut opts = options(surface);
        opts.mode = LiveHtmlRenderMode::Svg;
        opts.fullscreen = true;
        opts.bridge_nonce = "nonce-1".to_owned();
        let doc = build_live_html_document(source, &opts).unwrap();
        assert!(doc.contains(STRICT_STATIC_SVG_CSP) && doc.contains("goat-theme"));
        assert!(
            doc.contains("<body class=\"goat-fullscreen\">")
                && doc.contains("goat-svg-stage\"><svg")
        );
        assert!(!doc.contains("<script") && !doc.contains("steal()") && !doc.contains("nonce-1"));
    }
}

#[test]
fn frames_are_stripped_because_they_open_a_window_without_the_lockdown() {
    let page = "<html><frameset cols=\"50%,50%\"><frame src=\"about:blank\"></frameset></html>";
    let doc = build_live_html_document(page, &options(LiveHtmlSurface::ArtifactDocument)).unwrap();
    let (_, body) = doc.split_once("</head>").unwrap();
    assert!(!body.contains("<frame"));
}

/// Each source hides live markup from the sanitizer in a place a browser reads differently.
#[test]
fn stripped_output_has_no_markup_hidden_in_quotes_styles_or_bogus_comments() {
    let img = "<img src=x onerror=steal()>";
    for source in [
        format!("</p \"><script>steal()</script>{img}"),
        format!("<!x \"><p title=\"><script>steal()</script>{img}\">"),
        format!("<?x \"><p title=\">{img}\">"),
        format!("</3 \"><p title=\">{img}\">"),
        format!("<textarea><p title=\"</textarea><script>steal()</script>{img}\">"),
        format!("<textarea><style></textarea>{img}</style>"),
        format!("<svg><foreignObject><style><p title=\"</style>{img}\">"),
        format!("<svg><foreignObject><div></svg></div></foreignObject><style>{img}</style>"),
        format!("<style>a{{}}</style \"><p title=\">{img}\">"),
    ] {
        let out = sanitize_fragment(&source, LiveHtmlRenderMode::LiveHtml, true);
        assert!(!out.contains("<script"), "{source} -> {out}");
        assert!(!out.contains("<img src=x onerror"), "{source} -> {out}");
    }
    for name in ["noscript", "noembed", "noframes"] {
        let source = format!("<p>a</p><{name}><p title=\"</{name}><iframe src=x></iframe>\">");
        let out = sanitize_fragment(&source, LiveHtmlRenderMode::LiveHtml, false);
        assert_eq!(out, "<p>a</p>\">");
    }
}

#[test]
fn valid_markup_keeps_its_meaning() {
    for (source, expected) in [
        // A browser decodes the attribute back to the same value.
        (
            "<button onclick=\"if(a<b)go()\">x</button>",
            "<button onclick=\"if(a&lt;b)go()\">x</button>",
        ),
        (
            "<style>@media (width<600px){a::before{content:\"<b>\"}}</style>",
            "<style>@media (width<600px){a::before{content:\"<b>\"}}</style>",
        ),
        (
            "<svg><style><![CDATA[a>b{fill:red}]]></style></svg>",
            "<svg><style>a>b{fill:red}</style></svg>",
        ),
        ("<p>1 < 2</p>", "<p>1 < 2</p>"),
        (
            "<a href=\"java&#9;script:x()\" id=a>1</a><button formaction=vbscript:x>2</button>",
            "<a id=a>1</a><button>2</button>",
        ),
        (
            "<xmp>if (a <b) c</xmp><i>x</i>",
            "<xmp>if (a <b) c</xmp><i>x</i>",
        ),
        // The slash after an unquoted value closes the tag only behind a space.
        (
            "<svg><rect fill=red /><circle r=\"4\"/></svg><a href=foo/>x</a>",
            "<svg><rect fill=red /><circle r=\"4\"/></svg><a href=foo/>x</a>",
        ),
        ("<p>x</p><p title=\"y\" on", "<p>x</p>"),
        (
            "<div><template ShadowRootMode=closed>a</template></div>",
            "<div><template shadowrootmodx=closed>a</template></div>",
        ),
        (
            "<title>a <b></title><textarea><!doctype html><p>hi</p></textarea>",
            "<title>a &lt;b></title><textarea>&lt;!doctype html>&lt;p>hi&lt;/p></textarea>",
        ),
        // An unclosed tag is text up to the next visible tag.
        (
            "<p title=\"a <b>bold</b>\" <i>z</i>",
            "&lt;p title=\"a &lt;b>bold&lt;/b>\" <i>z</i>",
        ),
    ] {
        assert_eq!(
            sanitize_fragment(source, LiveHtmlRenderMode::LiveHtml, false),
            expected
        );
    }
    // While scripts are stripped, markup in a stylesheet string is written as a CSS escape.
    assert_eq!(
        sanitize_fragment(
            "<style>a::before{content:\"<b>\"}</style>",
            LiveHtmlRenderMode::LiveHtml,
            true
        ),
        "<style>a::before{content:\"\\3C b>\"}</style>"
    );
    let legacy_comment = "<style><!-- .a{color:red} --></style>";
    assert_eq!(
        sanitize_fragment(legacy_comment, LiveHtmlRenderMode::LiveHtml, true),
        legacy_comment
    );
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

/// Engines that do not know the directive ignore it: there only the egress lockdown script stands in for it.
#[test]
fn every_offline_policy_names_webrtc_as_blocked() {
    for mode in [
        LiveHtmlRenderMode::Svg,
        LiveHtmlRenderMode::LiveHtml,
        LiveHtmlRenderMode::HtmlRender,
        LiveHtmlRenderMode::McpApp,
    ] {
        let csp = csp_for_mode(mode);
        assert!(
            csp.split("; ")
                .any(|directive| directive == "webrtc 'block'"),
            "{csp}"
        );
    }
}
