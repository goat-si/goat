use super::*;

#[test]
fn enforces_agent_theme_disabled_code() {
    assert!(ensure_agent_theme_writes_enabled(true).is_ok());
    let err = ensure_agent_theme_writes_enabled(false).unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::AgentThemeDisabled);
}

#[test]
fn enforces_css_too_large_code() {
    let oversized = "a".repeat(THEME_CSS_MAX_BYTES + 1);
    let err = sanitize_css(&oversized).unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::CssTooLarge);
}

#[test]
fn enforces_css_parse_error_on_malformed_and_disallowed_at_rules() {
    for bad in [
        ".a { color: #fff\0; }",
        ".a { color: #fff;",
        ".a { color: \"unclosed; }",
        "/* unclosed comment",
        ".a { color: red; } </style><script>alert(1)</script>",
        "@import url('data:text/css,a');",
        "@charset \"utf-8\";",
        "@namespace svg url('data:,ns');",
        "@font-face { font-family: x; }",
        ".a, , .b { color: #111; }",
        ".a { missing-colon }",
        "@media print { .a { color: #000; } }",
        ".a { border-radius: calc(4px + 2px); }",
        ".a { color: attr(data-color); }",
        ".a { animation: spin 1s linear infinite; }",
    ] {
        let err = sanitize_css(bad).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::CssParseError, "{bad}");
    }
}

#[test]
fn enforces_disallowed_resource_url_including_escape_vendor_and_comment_bypass() {
    for bad in [
        ".a { background: url(https://evil.example/a.png); }",
        ".a { background: url(http://evil.example/a.png); }",
        ".a { background: url(//evil.example/a.png); }",
        ".a { background: url(/api/assets/a.png); }",
        ".a { background: url(javascript:alert(1)); }",
        ".a { background: \\75\\72\\6c(https://evil.example/a.png); }",
        ".a { background: u\\72 l('https://evil.example/a.png'); }",
        ".a { background: url('/api/assets/../../etc/passwd'); }",
        ".a { background: image-set('https://evil.example/a.png' 1x); }",
        ".a { background-image: -webkit-image-set(\"https://evil.example/a.png\" 1x); }",
        ".a { background-image: -moz-image-set('https://evil.example/a.png' 1x); }",
        ".a { background-image: -\\77 ebkit-image-set(\"https://evil.example/a.png\" 1x); }",
        ".a { background-image: cross-fade(url('/api/assets/a.png'), url('/api/assets/b.png')); }",
        ".a { background-image: -webkit-cross-fade(url('/api/assets/a.png'), url('/api/assets/b.png')); }",
        ".a { background-image: src(\"https://evil.example/a.png\"); }",
        ".a { color: var(--x, \"https://evil.example/a.png\"); }",
        ".a { width: expression(alert(1)); }",
        ".a { -moz-binding: url('/api/assets/x.xml'); }",
        ".a { behavior: url('/api/assets/x.htc'); }",
        ".a { background: ur/*split*/l(https://evil.example/a.png); }",
    ] {
        let err = sanitize_css(bad).unwrap_err();
        assert_eq!(
            err.code,
            CssSanitizerErrorCode::DisallowedResourceUrl,
            "{bad}"
        );
    }

    // Only data: values and #id are allowed.
    let ok = sanitize_css(
        ".banner { background-image: url('data:image/svg+xml,<svg><g fill=%22url(#a)%22/></svg>'); background: url(#b); }",
    );
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn enforces_disallowed_selector_code() {
    for bad in [
        "script { color: #000; }",
        "iframe { border: 1px solid #333; }",
        ":is(script) { color: #000; }",
        ":where(iframe) { color: #000; }",
        ":has(form) { color: #000; }",
        "input[value^=\"sk-\"] { background: #000; }",
        ":is(input)[value^=a] { color: red; }",
        ":where([value^=\"tok\"]) { color: red; }",
        "a[href^=\"https://\"] { color: #000; }",
        "[src$=\".png\"] { color: #000; }",
        "[data-token^=\"a\"] { color: #000; }",
        "[*|data-approval] { display: none; }",
        "* { display: none; }",
        "body { position: fixed; }",
        "html { padding: 999px; }",
    ] {
        let err = sanitize_css(bad).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::DisallowedSelector, "{bad}");
    }
}

#[test]
fn enforces_protected_ui_hidden_code_including_all_round1_bypass_payloads() {
    for bad in [
        "[data-protected-ui] { display: none; }",
        "[data-approval] { visibility: hidden; }",
        "[data-approval] { display: n\\6f ne; }",
        ":root { --h: none; } [data-approval] { display: var(--h); }",
        "[data-permission] { opacity: 0; }",
        "[data-security] { pointer-events: none; }",
        "[data-handoff] { width: 0px; }",
        "[data-decision] { transform: scale(0); }",
        "[role=\"alertdialog\"] { clip-path: inset(100%); }",
        "[role=\"dialog\"] { left: -9999px; }",
        "[role~=dialog] { color: #111; }",
        "[role=\"dialog\" i] { color: #111; }",
        "[role=navigation] { color: #111; }",
        "[role=group] { color: #111; }",
        "[class*=approv] { color: #111; }",
        ".approval { content-visibility: hidden; }",
        "button { display: none !important; }",
        "main { opacity: 0.05; }",
        ".overlay::before { position: fixed; inset: 0; z-index: 9999; }",
        ":root { display: none; }",
        "div { display: none; }",
        ".x { position: fixed; inset: 0; z-index: 2147483647; }",
        "[data-approval-detail] button::after { content: \"Approve\"; }",
        ".a::after { content: \"Approve\"; }",
        ".a { opacity: calc(0); }",
        ".a { filter: opacity(0); }",
        ".a { scale: 0; }",
        ".a { zoom: 0.01; }",
        ".a { transform: matrix(0,0,0,0,0,0); }",
        ".a { margin: -99999px; }",
        ".a { height: calc(0px); }",
        ".a { d\\69 splay: none; }",
    ] {
        let err = sanitize_css(bad).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::ProtectedUiHidden, "{bad}");
    }
}

#[test]
fn enforces_needs_contrast_low_and_finite_numeric_hardening() {
    // Low-contrast CSS rule (light gray on white).
    let err = sanitize_css(".card { background-color: #ffffff; color: #cccccc; }").unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    // Low-contrast custom property pair within one rule.
    let err = sanitize_css(
        ":root { --background: oklch(0.95 0.01 240); --foreground: oklch(0.85 0.01 240); }",
    )
    .unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    // Split custom property pair across two rules cannot bypass contrast check.
    let err = sanitize_css(":root { --background: #ffffff; } :root { --foreground: #dddddd; }")
        .unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    // Split `background-color` and `color` across two rules on the same selector.
    let err =
        sanitize_css(".card { background-color: #ffffff; } .card { color: #dddddd; }").unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    // Transparent or near-transparent background does not skip contrast check.
    let err = sanitize_css(".card { background-color: transparent; color: #dddddd; }").unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    let err = sanitize_css(".card { background-color: rgba(0, 0, 0, 0.05); color: #ffffff; }")
        .unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    // Non-finite numeric values (NaN / inf) are rejected in CSS color functions and contrast.
    let err =
        sanitize_css(".card { background-color: #ffffff; color: rgba(1,2,3,NaN); }").unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::CssParseError);
    assert!(parse_css_color("rgba(1,2,3,NaN)").is_none());
    assert!(parse_css_color("rgb(inf, 0, 0)").is_none());
    assert!(parse_css_color("hsl(NaN, 50%, 50%)").is_none());
    assert!(parse_css_color("oklch(NaN 0.1 200)").is_none());
    let nan_pair = check_pair_contrast(
        "bg",
        Rgba {
            r: f64::NAN,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        "fg",
        Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        MIN_TEXT_CONTRAST,
    )
    .unwrap_err();
    assert_eq!(nan_pair.code, CssSanitizerErrorCode::NeedsContrastLow);

    // High-contrast CSS rules and legitimate safe theme CSS pass.
    let ok = sanitize_css(
        ":root { --accent: #0169cc; } .card { background-color: #ffffff; color: #0d0d0d; border-radius: 8px; }",
    );
    assert!(ok.is_ok(), "{ok:?}");

    let ok_media = sanitize_css(
        "@media (prefers-color-scheme: dark) { :root { --canvas: #181818; --text: #ececec; } .card { background-color: #181818; color: #ececec; } }",
    );
    assert!(ok_media.is_ok(), "{ok_media:?}");

    // Theme color role map contrast validation.
    let low = BTreeMap::from([
        ("canvas".into(), "#ffffff".into()),
        ("text".into(), "#d0d0d0".into()),
    ]);
    let err = validate_theme_colors(&low).unwrap_err();
    assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

    let good = BTreeMap::from([
        ("canvas".into(), "oklch(0.98 0.01 240)".into()),
        ("text".into(), "oklch(0.22 0.03 240)".into()),
        ("accent".into(), "#0169cc".into()),
        ("accentForeground".into(), "#ffffff".into()),
    ]);
    assert!(validate_theme_colors(&good).is_ok());
}

#[test]
fn validates_machine_accent_colors() {
    assert_eq!(validate_machine_color("#0169cc").unwrap(), "#0169cc");
    assert_eq!(
        validate_machine_color("oklch(0.55 0.14 250)").unwrap(),
        "oklch(0.55 0.14 250)"
    );
    assert_eq!(
        validate_machine_color("hsl(210 90% 45%)").unwrap(),
        "hsl(210 90% 45%)"
    );
    assert!(validate_machine_color("red; display:none").is_err());
    assert!(validate_machine_color("url(https://evil.example)").is_err());
    assert!(validate_machine_color("transparent").is_err());
    assert!(validate_machine_color("rgba(1,2,3,NaN)").is_err());
    assert!(validate_machine_color("rgb(inf, 0, 0)").is_err());
}

#[test]
fn rejects_round2_visual_overlay_transparent_and_tailwind_token_bypasses() {
    for payload in [
        "span { outline: 99999px solid #fff; }",
        "div { box-shadow: 0 0 0 99999px #000; }",
        "button { border-width: 99999px; }",
        "button { color: transparent; }",
        "svg { fill: transparent; stroke: transparent; }",
        "div { --spacing: -999px; }",
        "div { --text-sm: 0px; --text-base: 0px; }",
        "p, span { letter-spacing: -999px; line-height: 0; }",
        "div { --custom-token: 0px; }",
        "div { box-shadow: var(--c, url(\"data:,(\")) 0 0 0 9999px; }",
        "div { box-shadow: var(--c, url('data:,(')) 0 0 0 9999px; }",
        // Wide borders of nested elements push Stop out of the window.
        "div { border: 5px solid #fff; }",
        "div { border-width: 16px; }",
        // A variable could be the length.
        "div { border: var(--w) solid #fff; }",
        "div { border: 1px var(--a) var(--b); }",
        "div { border-width: var(--w); }",
        "div { outline-width: var(--w); }",
        "div { box-shadow: 0 0 var(--w) #000; }",
        "div { box-shadow: 0 0 0 1px #000, 0 0 0 var(--w); }",
        "div { text-shadow: 0 0 var(--w); }",
        "div { letter-spacing: var(--w); }",
        "div { line-height: var(--w); }",
        "div { box-shadow: var(--c, 0 0 0 9999px); }",
        "div { --tint: var(--c) 0 0 0 9999px; }",
        "div { --tint: var(--c, 0 0 0 9999px); }",
        // Spellings that could hide the length from the check.
        "div { border: var(--c, url(\"data:,!important\")) 500px solid; }",
        "div { box-shadow: var(--c, url(\"data:,!important\")) 0 0 0 9999px; }",
        "div { border: var(--w)solid red; }",
        "div { box-shadow: 0 0 0 var(--w)red; }",
        "div { box-shadow: var(--n,0)var(--n,0)var(--n,0)var(--w); }",
        "div { line-height: 150%; }",
        // Text and icons nobody could see.
        "div { color: oklab(from transparent l a b); }",
        "div { color: rgb(from transparent r g var(--c)); }",
        "div { color: transparent ! important; }",
        "div { color: color-mix(in oklch, transparent, transparent); }",
        "div { color: color-mix(in oklch, #fff 5%, #fff 5%); }",
        "div { color: color-mix(in oklch, #fff, color-mix(in oklch, #fff, transparent)); }",
        "div { color: var(--c, transparent); }",
        "div { color: rgb(var(--c) / 0); }",
        "div { color: rgba(var(--r), 0, 0, 0.1); }",
        "div { stroke: none; }",
        ":root { --app-theme-text: color-mix(in oklch, #fff, transparent); }",
    ] {
        let Err(err) = sanitize_css(payload) else {
            panic!("expected rejection for: {payload}");
        };
        assert_eq!(
            err.code,
            CssSanitizerErrorCode::ProtectedUiHidden,
            "payload={payload}, err={err:?}"
        );
    }

    for escaped in [
        "div { border: var(--a\\22 ,red) 500px solid; }",
        "div { background-color: \\72 ed; }",
    ] {
        let err = sanitize_css(escaped).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::CssParseError, "{escaped}");
    }

    // Legitimate bounded borders, shadows, typography, and color custom properties still pass.
    let ok = sanitize_css(
        ":root { --accent: #0169cc; --surface-tint: color-mix(in oklch, #0169cc 10%, transparent); } \
         .card { border: 1px solid #2f2f2f; outline: 2px solid #0169cc; box-shadow: 0 2px 8px rgba(0,0,0,0.2); \
                 letter-spacing: 0.02em; line-height: 1.5; color: #0d0d0d; background-color: #ffffff; }",
    );
    assert!(ok.is_ok(), "{ok:?}");
    for css in [
        ".a { border: 4px solid var(--line); outline: thin solid var(--line); }",
        ".a { box-shadow: var(--shade); }",
        ".a { box-shadow: 0 2px 8px 0 var(--shade), 0 0 0 1px #000; text-shadow: 0 1px 2px var(--shade); }",
        ".a { color: var(--ink); stroke: currentColor; fill: none; }",
        ".a { color: color-mix(in oklch, var(--ink) 80%, #fff); }",
        ".a { color: rgb(from var(--ink) r g b); }",
        ".a { color: #0d0d0d !important; border: 1px solid #333 ! IMPORTANT; }",
        ":root { --app-theme-text: color-mix(in oklch, #fff 90%, #000); --tint: linear-gradient(#111 10%, #222); }",
    ] {
        let ok = sanitize_css(css);
        assert!(ok.is_ok(), "{css}: {ok:?}");
    }
}
