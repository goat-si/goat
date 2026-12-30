//! The scripts a WebView gets for a visual. Each file in `assets/` is one function, called here with JSON literals.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::sanitize::sanitize_fragment;
use super::{
    LiveHtmlRenderMode, LiveHtmlSurface, LiveHtmlThemeTokens, LiveHtmlTooLarge,
    escape_for_inline_script, safe_theme_tokens,
};

/// The network lockdown and frame guard the host and the web put in front of author code.
pub(super) const LOCKDOWN: &str =
    include_str!("../../../goat2-host-assets/src/assets/sandbox_lockdown.js");
pub(super) const CHART_RUNTIME: &str = include_str!("assets/generated/chart_runtime.min.js");

const SVG_STAGE_OPEN: &str = r#"<div class="goat-svg-stage">"#;

/// A script an app runs in the WebView of a visual.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum LiveHtmlScript {
    /// Page world, before the document (iOS).
    Lockdown,
    /// `WKContentWorld.defaultClient`, where author code sees neither the nonce nor the message handlers (iOS).
    IsolatedBridge {
        bridge_nonce: String,
        #[serde(default)]
        relay_app_messages: bool,
    },
    /// Isolated world, from the first line of an artifact page on (iOS).
    EarlyErrors { bridge_nonce: String },
    /// New colors without a reload.
    Theme { theme: LiveHtmlThemeTokens },
    /// Pauses the animations of a [`LiveHtmlSurface::StreamShell`] that is off screen (Android).
    Visibility { visible: bool },
    /// Brings `#goat-viz-root` to the state of the fragment (iOS). `surface` decides the size limit.
    Patch {
        #[serde(default)]
        surface: LiveHtmlSurface,
        mode: LiveHtmlRenderMode,
        is_final: bool,
    },
    /// The same through the runtime of a [`LiveHtmlSurface::StreamShell`] (Android).
    ShellPatch {
        #[serde(default)]
        surface: LiveHtmlSurface,
        is_final: bool,
        seq: u32,
    },
}

/// Builds `script`. Only the patches read `fragment`, which is sanitized here and refused over the limit.
pub fn build_live_html_script(
    fragment: &str,
    script: &LiveHtmlScript,
) -> Result<String, LiveHtmlTooLarge> {
    Ok(match script {
        LiveHtmlScript::Lockdown => LOCKDOWN.to_owned(),
        LiveHtmlScript::IsolatedBridge {
            bridge_nonce,
            relay_app_messages,
        } => call(
            include_str!("assets/isolated_bridge.js"),
            &(bridge_nonce, relay_app_messages),
        ),
        LiveHtmlScript::EarlyErrors { bridge_nonce } => {
            call(include_str!("assets/early_errors.js"), &(bridge_nonce,))
        }
        LiveHtmlScript::Theme { theme } => theme_script(theme),
        LiveHtmlScript::Visibility { visible } => format!(
            r#"if(typeof window.__goatVizVisibility==="function")window.__goatVizVisibility({visible});"#
        ),
        LiveHtmlScript::Patch {
            surface,
            mode,
            is_final,
        } => {
            surface.check_size(fragment)?;
            let is_svg = *mode == LiveHtmlRenderMode::Svg;
            let mut html = sanitize_fragment(fragment, *mode, !is_final);
            if is_svg {
                html = format!("{SVG_STAGE_OPEN}{html}</div>");
            }
            let runs_scripts = *is_final && !is_svg;
            call(
                include_str!("assets/patch.js"),
                &(
                    html,
                    is_final,
                    runs_scripts,
                    chart_runtime_for(fragment, runs_scripts),
                ),
            )
        }
        LiveHtmlScript::ShellPatch {
            surface,
            is_final,
            seq,
        } => {
            surface.check_size(fragment)?;
            let html = sanitize_fragment(fragment, LiveHtmlRenderMode::LiveHtml, !is_final);
            let patch = json!({
                "html": html,
                "isFinal": is_final,
                "seq": seq,
                "runtimeJs": chart_runtime_for(fragment, *is_final),
            });
            format!(
                r#"if(typeof window.__goatVizPatch==="function")window.__goatVizPatch({});"#,
                literal(&patch)
            )
        }
    })
}

fn theme_script(theme: &LiveHtmlThemeTokens) -> String {
    let tokens = safe_theme_tokens(theme);
    call(
        include_str!("assets/theme.js"),
        &(
            json!({
                "type": "goat/theme",
                "mode": theme.mode,
                "highContrast": theme.high_contrast,
                "reducedMotion": theme.reduced_motion,
                "fontScale": theme.clamped_font_scale(),
                "tokens": tokens,
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "ui/notifications/host-context-changed",
                "params": {"theme": theme.mode, "styles": {"variables": tokens}},
            }),
        ),
    )
}

/// `window.goat` for author code. It holds no nonce: the isolated bridge takes its messages (iOS).
pub(super) fn goat_bridge(appearance: &str) -> String {
    call(include_str!("assets/goat_bridge.js"), &(appearance,))
}

/// Takes the native bridge and its nonce away from an artifact page before the page's own code runs (Android).
pub(super) fn page_bridge(bridge_nonce: &str) -> String {
    call(include_str!("assets/page_bridge.js"), &(bridge_nonce,))
}

/// Patches, themes, height and links of a [`LiveHtmlSurface::StreamShell`] (Android).
pub(super) fn stream_runtime(bridge_nonce: &str) -> String {
    let source = concat!(
        "(function(secret){",
        include_str!("assets/stream_runtime.js"),
        include_str!("assets/stream_dom.js"),
        "})"
    );
    call(source, &(bridge_nonce,))
}

/// Calls the function in `source` with a tuple of arguments.
fn call(source: &str, args: &impl Serialize) -> String {
    let args = literal(args);
    let args = args
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or_default();
    format!("{source}({args});")
}

fn literal(value: &impl Serialize) -> String {
    escape_for_inline_script(&serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
}

fn chart_runtime_for(fragment: &str, runs_scripts: bool) -> Option<&'static str> {
    (runs_scripts && needs_chart_runtime(fragment)).then_some(CHART_RUNTIME)
}

const CHART_LIBRARY_FILES: [&str; 4] = [
    "chart.js",
    "chart.min.js",
    "chart.umd.js",
    "chart.umd.min.js",
];

/// Whether `html` uses `new Chart(...)`, `Chart.register`, `Chart.defaults`, `GoatViz` or a Chart.js file.
pub fn needs_chart_runtime(html: &str) -> bool {
    let text = html.to_ascii_lowercase();
    ["goatviz", "chart.register", "chart.defaults"]
        .iter()
        .chain(&CHART_LIBRARY_FILES)
        .any(|word| words(&text, word).next().is_some())
        || words(&text, "chart").any(|at| {
            let before = &text[..at];
            let before = before.strip_suffix("window.").unwrap_or(before);
            let keyword = before.trim_end();
            text[at + "chart".len()..].trim_start().starts_with('(')
                && keyword.len() < before.len()
                && keyword
                    .strip_suffix("new")
                    .is_some_and(|rest| !ends_in_word(rest))
        })
}

/// Whether a `<script src>` loads Chart.js, which [`CHART_RUNTIME`] stands in for.
pub(super) fn is_chart_library_url(src: &str) -> bool {
    let src = src.to_ascii_lowercase();
    CHART_LIBRARY_FILES
        .iter()
        .any(|file| words(&src, file).next().is_some())
}

/// Whether `html` calls the `goat` object and does not bring its own, as a saved visual does.
pub(super) fn needs_goat_bridge(html: &str) -> bool {
    !html.contains("__goatBridge")
        && words(html, "goat").any(|at| html[at + 4..].trim_start().starts_with('.'))
}

fn words<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(word)
        .map(|(at, _)| at)
        .filter(move |at| {
            !ends_in_word(&text[..*at])
                && !text[at + word.len()..]
                    .chars()
                    .next()
                    .is_some_and(is_word_char)
        })
}

fn ends_in_word(text: &str) -> bool {
    text.chars().next_back().is_some_and(is_word_char)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "</script><script>alert('nonce')";

    fn patch(fragment: &str, mode: LiveHtmlRenderMode, is_final: bool) -> String {
        let script = LiveHtmlScript::Patch {
            surface: LiveHtmlSurface::InlineFragment,
            mode,
            is_final,
        };
        build_live_html_script(fragment, &script).unwrap()
    }

    fn shell_patch(
        fragment: &str,
        surface: LiveHtmlSurface,
        is_final: bool,
    ) -> Result<String, LiveHtmlTooLarge> {
        let script = LiveHtmlScript::ShellPatch {
            surface,
            is_final,
            seq: 7,
        };
        build_live_html_script(fragment, &script)
    }

    #[test]
    fn both_patches_are_sanitized_and_cannot_leave_the_script() {
        let hostile = "<p onclick=\"steal()\">안녕\u{2028}</p><base href=x><iframe src=x></iframe><meta http-equiv=refresh><script>run()</script>";
        for is_final in [false, true] {
            for script in [
                patch(hostile, LiveHtmlRenderMode::LiveHtml, is_final),
                shell_patch(hostile, LiveHtmlSurface::InlineFragment, is_final).unwrap(),
            ] {
                for gone in ["iframe", "u003cbase", "http-equiv", "</", "\u{2028}"] {
                    assert!(!script.contains(gone), "{gone}");
                }
                assert!(script.contains("안녕\\u2028"));
                assert_eq!(script.contains("run()"), is_final);
                assert_eq!(script.contains("steal()"), is_final);
            }
        }
        let svg = patch(
            "<svg onload=steal()><script>run()</script><a href=\"javascript:x\"/><circle/></svg>",
            LiveHtmlRenderMode::Svg,
            true,
        );
        assert!(svg.contains("goat-svg-stage") && svg.contains("circle"));
        for gone in ["steal()", "run()", "javascript:"] {
            assert!(!svg.contains(gone), "{gone}");
        }
    }

    #[test]
    fn a_patch_over_the_limit_of_its_surface_is_refused_also_while_it_streams() {
        for surface in [
            LiveHtmlSurface::InlineFragment,
            LiveHtmlSurface::ArtifactDocument,
            LiveHtmlSurface::HostRender,
        ] {
            let source = "x".repeat(surface.max_bytes() + 1);
            for is_final in [false, true] {
                let refused = shell_patch(&source, surface, is_final).unwrap_err();
                assert_eq!(refused.max_bytes, surface.max_bytes());
                assert!(shell_patch(&source[1..], surface, is_final).is_ok());
                let script = LiveHtmlScript::Patch {
                    surface,
                    mode: LiveHtmlRenderMode::Svg,
                    is_final,
                };
                assert!(build_live_html_script(&source, &script).is_err());
                assert!(build_live_html_script(&source[1..], &script).is_ok());
            }
        }
    }

    #[test]
    fn the_nonce_is_a_plain_string_literal_in_every_bridge() {
        let bridge_nonce = NONCE.to_owned();
        for script in [
            page_bridge(NONCE),
            stream_runtime(NONCE),
            build_live_html_script(
                "",
                &LiveHtmlScript::IsolatedBridge {
                    bridge_nonce: bridge_nonce.clone(),
                    relay_app_messages: true,
                },
            )
            .unwrap(),
            build_live_html_script("", &LiveHtmlScript::EarlyErrors { bridge_nonce }).unwrap(),
        ] {
            assert!(!script.contains("</script"));
            assert!(script.contains(r"\u003c/script\u003e\u003cscript\u003ealert('nonce')"));
        }
        assert!(!goat_bridge("dark").contains("secret"));
    }

    /// On Android the bridge is in the page's own world, so it must be gone before author code can look for it.
    #[test]
    fn android_runtimes_remove_their_own_text_and_the_native_bridge_first() {
        for script in [page_bridge("n"), stream_runtime("n")] {
            let own = script.find("removeChild(own)").unwrap();
            let sealed = script.find("{value:undefined,writable:false,configurable:false}");
            assert!(own < 200 && sealed.is_some_and(|at| at < 1_500));
        }
    }

    #[test]
    fn the_chart_runtime_comes_only_with_a_final_patch_that_needs_it() {
        let cdn = "<script src=\"https://cdn.jsdelivr.net/npm/chart.js@4\"></script>";
        let chart = format!("{cdn}<canvas></canvas><script>new Chart(c,{{}})</script>");
        for (is_final, has_runtime) in [(false, false), (true, true)] {
            for script in [
                patch(&chart, LiveHtmlRenderMode::LiveHtml, is_final),
                shell_patch(&chart, LiveHtmlSurface::InlineFragment, is_final).unwrap(),
            ] {
                assert_eq!(script.contains("__goatChartRuntimeInit"), has_runtime);
                assert!(!script.contains("jsdelivr"));
            }
        }
        for uses in [
            "new Chart(a)",
            "new  window.Chart (a)",
            "Chart.register(x)",
            "Chart.defaults.color",
            "goatviz.icon('x')",
            "<script src=/lib/chart.umd.min.js>",
        ] {
            assert!(needs_chart_runtime(uses), "{uses}");
        }
        for plain in [
            "Chart",
            "renew Chart(a)",
            "newChart(a)",
            "myChart.json",
            "flowchart.js",
            "new Chartist(a)",
        ] {
            assert!(!needs_chart_runtime(plain), "{plain}");
        }
    }

    #[test]
    fn a_theme_carries_only_safe_names_and_values() {
        let mut theme = LiveHtmlThemeTokens::default();
        for (name, value) in [
            ("--card", "#fff;}</style>"),
            ("--font-sans", "\"SF Pro\", serif"),
            ("card", "red"),
        ] {
            theme.tokens.insert(name.to_owned(), value.to_owned());
        }
        let script = build_live_html_script("", &LiveHtmlScript::Theme { theme }).unwrap();
        assert!(script.contains(r##""--card":"#fff/style""##));
        assert!(script.contains(r#""--font-sans":"\"SF Pro\", serif""#));
        assert!(!script.contains(r#""card""#));
        assert!(script.contains("ui/notifications/host-context-changed"));
    }
}
