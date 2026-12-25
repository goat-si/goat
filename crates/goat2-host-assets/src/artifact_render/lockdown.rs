//! The script text every artifact and html.render page starts with, and the page text rewrite that belongs to it.
use std::borrow::Cow;

/// Zero-exfil runtime lockdown script prepended to every rendered artifact HTML document ahead of
/// author code. Neutralizes WebRTC, Workers, WebSocket, EventSource, sendBeacon, serviceWorker,
/// mediaDevices, window.open, and network fetch/XHR egress while keeping inline data:/blob: and
/// MessageChannel/postMessage storage bridges intact. Its second part, the frame guard, removes
/// child frames before they run, because a child frame has a fresh window with WebRTC. Both parts
/// are idempotent.
///
/// The file is a generated copy of `SANDBOX_EGRESS_LOCKDOWN_SNIPPET`
/// (`packages/goat2-client/src/sandboxHardening.ts`, whose test compares them).
pub fn egress_lockdown_bootstrap() -> &'static str {
    concat!(
        "<script>",
        include_str!("../assets/sandbox_lockdown.js"),
        "</script>"
    )
}

/// `html` with every `shadowrootmode` renamed to `shadowrootmodx` (same length, same case, still a
/// valid identifier in a script). The parser then creates no declarative shadow root, which the
/// frame guard could not see into when closed; the guard attaches the roots itself after parsing.
/// The same rule as `neutralizeDeclarativeShadow` in `sandboxHardening.ts`.
pub fn neutralize_declarative_shadow(html: &str) -> Cow<'_, str> {
    const NAME: &[u8] = b"shadowrootmode";
    let mut out = String::new();
    let mut copied = 0;
    for (at, window) in html.as_bytes().windows(NAME.len()).enumerate() {
        if window.eq_ignore_ascii_case(NAME) {
            let last = at + NAME.len() - 1;
            out.push_str(&html[copied..last]);
            out.push('x');
            copied = last + 1;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(html);
    }
    out.push_str(&html[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarative_shadow_is_renamed_in_place_and_everything_else_is_kept() {
        for (page, expected) in [
            (
                "<div><template shadowrootmode=closed>한</template></div>",
                "<div><template shadowrootmodx=closed>한</template></div>",
            ),
            (
                "<template SHADOWROOTMODE = \"open\"><template ShadowRootMode='open'>",
                "<template SHADOWROOTMODx = \"open\"><template ShadowRootModx='open'>",
            ),
            (
                "shadowrootmodeshadowrootmode",
                "shadowrootmodxshadowrootmodx",
            ),
        ] {
            let renamed = neutralize_declarative_shadow(page);
            assert_eq!(renamed, expected);
            assert_eq!(renamed.len(), page.len());
            assert_eq!(neutralize_declarative_shadow(&renamed), renamed);
        }
        for kept in ["", "shadowroot", "<p>그림자 shadowrootmod e</p>"] {
            assert!(
                matches!(neutralize_declarative_shadow(kept), Cow::Borrowed(text) if text == kept)
            );
        }
    }

    #[test]
    fn the_lockdown_carries_the_frame_guard_in_one_script_element() {
        let script = egress_lockdown_bootstrap();
        let lockdown = script.find("__goatSandboxEgressLocked");
        let guard = script.find("__goatSandboxFrameGuard");
        assert!(lockdown.is_some() && lockdown < guard);
        assert_eq!(script.matches("</script").count(), 1);
        assert_eq!(script.matches("<script").count(), 1);
        assert!(!script.contains("<!--"));
    }
}
