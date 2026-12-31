//! Which site a credential fill belongs to when its field is inside a frame of the page.
//!
//! The frames come from the tab's last observation, which the browser backend sent to this host; the
//! cell only names one of them. The origin found here picks the credential, and the backend proves it
//! again in an isolated world on the field's own document before anything is typed.

use super::*;

/// Frames around a frame that are looked at for an address.
const MAX_FRAMES_UP: usize = 16;

/// Where the field a fill names is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FieldFrame {
    /// In the page itself, or in a frame the last observation does not list.
    Page,
    /// In a child frame, whose document has this address.
    Child { url: String },
    /// In a child frame the browser keeps closed to agents, or one without an address of its own.
    Closed,
}

fn inherits_parent(url: &str) -> bool {
    url.is_empty() || url.starts_with("about:blank") || url.starts_with("about:srcdoc")
}

/// The frame `frame_id` of the observed `frames`.
pub(super) fn field_frame(frames: Option<&Value>, frame_id: Option<&str>) -> FieldFrame {
    let (Some(frames), Some(frame_id)) = (frames.and_then(Value::as_array), frame_id) else {
        return FieldFrame::Page;
    };
    let entry = |id: &str| frames.iter().find(|f| f["frameId"].as_str() == Some(id));
    let Some(mut frame) = entry(frame_id) else {
        return FieldFrame::Page;
    };
    if frame["parentFrameId"].is_null() {
        return FieldFrame::Page;
    }
    for _ in 0..MAX_FRAMES_UP {
        if frame.get("omitted").is_some_and(|o| !o.is_null()) {
            return FieldFrame::Closed;
        }
        // A sandboxed document says "null": it has no site a credential could be saved for.
        let address = match (frame["origin"].as_str(), frame["url"].as_str()) {
            (Some("null"), _) => return FieldFrame::Closed,
            (_, Some(url)) if !inherits_parent(url) => Some(url),
            (Some(origin), _) if !inherits_parent(origin) => Some(origin),
            _ => None,
        };
        if let Some(url) = address {
            return FieldFrame::Child {
                url: url.to_owned(),
            };
        }
        // The document runs with the origin of the one around it.
        match frame["parentFrameId"].as_str().and_then(entry) {
            Some(parent) => frame = parent,
            None => return FieldFrame::Closed,
        }
    }
    FieldFrame::Closed
}

/// The refusal for a page or frame address credentials are never filled on, or None.
pub(super) fn address_refusal(url: &str, hosts: &[String]) -> Option<Value> {
    if let crate::secrets::HostAccessDecision::Blocked(signal) =
        crate::secrets::evaluate_url(url, crate::secrets::BlockedActionKind::SecretFill)
    {
        return Some(refused(
            crate::secrets::BLOCKED_HOST_CODE,
            &signal.reason,
            "Ask the person to sign in or complete this step directly with goat_handoff_create.",
        ));
    }
    goat2_contracts::blocked_browser_hosts::url_is_blocked(url, hosts)
        .then(|| super::super::blocked_host::blocked(url, hosts))
}

/// A sign-in frame inside a page of another site. A page made to deceive looks the same around a real sign-in, so
/// the person decides there.
pub(super) fn top_origin_mismatch(frame_origin: &str, page_origin: &str) -> Value {
    let mut body = refused(
        "top_origin_mismatch",
        &format!(
            "This field is in a frame from {frame_origin}, inside the page {page_origin}. GOAT fills a frame only when it and every page around it use https and belong to one site, so nothing was filled. The secretRef still works."
        ),
        &format!(
            "For a sign-in, open {frame_origin} in the tab itself and fill it there. Otherwise ask the person with goat_handoff_create and a reason such as \"Complete the {frame_origin} frame\"."
        ),
    );
    body["error"]["detail"] = json!({"frameOrigin": frame_origin, "pageOrigin": page_origin});
    body
}

/// A credential of another site, refused for a field in a frame. The message names both sites: a
/// credential asked for again has to be saved for the frame's, which the address bar does not show.
pub(super) fn frame_origin_mismatch(frame_origin: &str, page_origin: &str) -> Value {
    let mut body = refused(
        "origin_mismatch",
        &format!(
            "This field is in a frame from {frame_origin}, inside the page {page_origin}, and that secretRef is for another site, so nothing was filled. It still works on its own site."
        ),
        &format!(
            "Use a credential saved for {frame_origin}, or ask the person for one with goat_handoff_create and siteOrigin {frame_origin}."
        ),
    );
    body["error"]["detail"] = json!({"frameOrigin": frame_origin, "pageOrigin": page_origin});
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_belongs_to_the_nearest_document_with_an_address() {
        let frames = json!([
            {"frameId": "main", "parentFrameId": null, "url": "https://app.example/"},
            {"frameId": "a", "parentFrameId": "main", "url": "https://idp.example/x"},
            {"frameId": "b", "parentFrameId": "a", "url": "about:blank"},
            {"frameId": "c", "parentFrameId": "a", "omitted": "cross_origin"},
            {"frameId": "d", "parentFrameId": "main", "url": "https://idp.example/", "origin": "null"},
            {"frameId": "e", "parentFrameId": "gone", "url": ""},
            {"frameId": "loop", "parentFrameId": "loop", "url": ""},
        ]);
        let at = |id: &str| field_frame(Some(&frames), Some(id));
        let idp = FieldFrame::Child {
            url: "https://idp.example/x".to_owned(),
        };
        assert_eq!(at("main"), FieldFrame::Page);
        assert_eq!(at("unknown"), FieldFrame::Page);
        assert_eq!(at("a"), idp);
        assert_eq!(at("b"), idp);
        for closed in ["c", "d", "e", "loop"] {
            assert_eq!(at(closed), FieldFrame::Closed, "{closed}");
        }
        assert_eq!(field_frame(None, Some("a")), FieldFrame::Page);
        assert_eq!(field_frame(Some(&frames), None), FieldFrame::Page);
    }
}
