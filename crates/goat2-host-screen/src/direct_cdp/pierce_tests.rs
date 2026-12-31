use super::*;

#[test]
fn closed_hosts_are_found_through_frames_and_open_roots() {
    let root = json!({"nodeType": 9, "children": [
        {"nodeType": 1, "backendNodeId": 1, "shadowRoots": [{"shadowRootType": "open", "children": [
            {"nodeType": 1, "backendNodeId": 2, "shadowRoots": [{"shadowRootType": "closed"}]},
        ]}]},
        {"nodeType": 1, "backendNodeId": 3, "shadowRoots": [{"shadowRootType": "user-agent"}]},
        {"nodeType": 1, "backendNodeId": 4, "contentDocument": {"nodeType": 9, "children": [
            {"nodeType": 1, "backendNodeId": 5, "shadowRoots": [{"shadowRootType": "closed"}]},
        ]}},
    ]});
    assert_eq!(closed_root_nodes(&root, false), Some(vec![2, 5]));
}

#[test]
fn strings_include_attributes_text_and_pseudo_ids() {
    let root = json!({"nodeType": 9, "children": [
        {"nodeType": 1, "attributes": ["title", "hint words"], "pseudoElements": [{"nodeId": 77, "pseudoType": "before"}],
         "shadowRoots": [{"shadowRootType": "closed", "children": [{"nodeType": 3, "nodeValue": "inside closed"}]}]},
    ]});
    let (text, attrs, pseudos) = strings_and_pseudos(&root, 10_000).unwrap();
    assert!(attrs.contains("hint words") && !text.contains("hint words"));
    assert!(text.contains("inside closed"));
    assert_eq!(pseudos, vec![77]);
    assert!(strings_and_pseudos(&root, 3).is_none());
    let mut deep = json!({"nodeType": 3});
    for _ in 0..600 {
        deep = json!({"nodeType": 1, "children": [deep]});
    }
    assert!(closed_root_nodes(&deep, false).is_none());
}

#[test]
fn css_content_values_decode_to_the_printed_text() {
    let split = css_content_text(r#""card " "4111 1111 " "1111 1111""#);
    assert_eq!(split, "card 4111 1111 1111 1111");
    assert_eq!(css_content_text(r#""a\31 b" 'c'"#), "a1bc");
    assert_eq!(css_content_text("counter(page)"), "counter(page)");
    assert_eq!(css_content_text("none"), "none");
}

#[test]
fn closed_root_nodes_cover_hosts_and_everything_inside() {
    let root = json!({"nodeType": 9, "children": [
        {"nodeType": 1, "backendNodeId": 1, "shadowRoots": [{"shadowRootType": "closed", "children": [
            {"nodeType": 1, "backendNodeId": 2, "children": [{"nodeType": 3, "backendNodeId": 3}]},
            {"nodeType": 8, "backendNodeId": 4},
        ]}]},
        {"nodeType": 1, "backendNodeId": 5, "shadowRoots": [{"shadowRootType": "open", "children": [
            {"nodeType": 1, "backendNodeId": 6},
        ]}]},
    ]});
    assert_eq!(closed_root_nodes(&root, false), Some(vec![1, 2, 3]));
    let many: Vec<Value> = (0..2_100)
        .map(|i| json!({"nodeType": 1, "backendNodeId": 10 + i}))
        .collect();
    let big = json!({"nodeType": 1, "backendNodeId": 1, "shadowRoots": [{"shadowRootType": "closed", "children": many}]});
    assert!(closed_root_nodes(&big, false).is_none());
    assert!(quad_rect(&[0.0, 0.0, 10.0, 0.0, 10.0, 5.0, 0.0, 5.0]).is_some());
    assert!(quad_rect(&[0.0, f64::NAN, 10.0, 0.0, 10.0, 5.0, 0.0, 5.0]).is_none());
}

#[test]
fn only_the_no_layout_answer_lets_a_node_go_unmasked() {
    let protocol = |message: &str| CdpError::Protocol {
        code: -32000,
        message: message.to_owned(),
    };
    assert!(paints_nothing(&protocol(NO_LAYOUT)));
    assert!(!paints_nothing(&protocol("No node with given id found")));
    assert!(!paints_nothing(&protocol("")));
    assert!(!paints_nothing(&CdpError::Timeout));
    assert!(!paints_nothing(&CdpError::Closed));
}

#[test]
fn closed_shadow_origin_sensitivity_and_snapshot_masking() {
    // A trailing dot in a host name must not get past the fence.
    let fenced = "https://pay.example/checkout|https://accounts.google.com/signin|https://accounts.google.com./signin|\
        https://stripe.com./v3/|https://js.stripe.com/v3/|https://vault.nordpass.com/|https://client.arkoselabs.com/|about:blank";
    for url in fenced.split('|') {
        assert!(is_sensitive_origin(url, &[]), "{url}");
    }
    let blocked = ["custom-blocked.example".to_owned()];
    let url = "https://custom-blocked.example/app";
    assert!(is_sensitive_origin(url, &blocked));
    for url in "https://app.example/dashboard|http://127.0.0.1:8080/widget".split('|') {
        assert!(!is_sensitive_origin(url, &[]), "{url}");
    }

    // Build a DOMSnapshot with:
    // - doc0 (main frame): closed shadow root containing:
    //   1) visible button ("Apply Filter", collapsed)
    //   2) password input with LIVE inputValue ("LiveS3cr3t!", empty HTML value attr)
    //   3) CSS-masked (-webkit-text-security: disc) input with live value ("CssMask999")
    //   4) hidden password input (hidden attr) with live value ("HiddenPw777") -> must feed secrets, NOT emit
    //   5) display:none button -> must NOT emit
    //   6) <label for="ko-field">카드번호</label> + <input id="ko-field"> with live value ("KoreanCard12")
    // - doc1 (same-process iframe): closed shadow root -> MUST NEVER be pierced!
    let snapshot = json!({
        "strings": [
            "", "https://app.example/", "#document", "DIV", "#document-fragment", "closed", "BUTTON", "aria-label", "Apply Filter", "aria-expanded", // from 0
            "false", "INPUT", "type", "password", "LiveS3cr3t!", "visible", "block", "none", "disc", "CssMask999", // from 10
            "hidden", "HiddenPw777", "LABEL", "for", "ko-field", "카드번호", "id", "KoreanCard12", "HiddenBtn", "https://accounts.google.com/embed", // from 20
            "IframeSecretBtn", // from 30
        ],
        "documents": [
            {
                "documentURL": 1,
                "nodes": {
                    "parentIndex":    [-1,  0,  1,  2,  2,  2,  2,  2,  2,  8,  2],
                    "nodeType":       [ 9,  1, 11,  1,  1,  1,  1,  1,  1,  3,  1],
                    "nodeName":       [ 2,  3,  4,  6, 11, 11, 11,  6, 22,  0, 11],
                    "nodeValue":      [ 0,  0,  0,  0,  0,  0,  0,  0,  0, 25,  0],
                    "backendNodeId":  [ 1, 10, 11, 41, 43, 44, 45, 46, 47, 48, 49],
                    "attributes": [
                        [], [], [], [7, 8, 9, 10], [12, 13], [], [12, 13, 20, 0], [7, 28], [23, 24], [], [26, 24],
                    ],
                    "shadowRootType": { "index": [2], "value": [5] },
                    "inputValue": { "index": [4, 5, 6, 10], "value": [14, 19, 21, 27] },
                },
                "layout": {
                    // Note: node 6 (hidden password) and node 7 (display:none button) have NO layout entry,
                    // matching real Chromium DOMSnapshot.captureSnapshot behavior for display:none subtrees.
                    "nodeIndex": [3, 4, 5, 10],
                    "bounds": [[10, 20, 100, 30], [10, 60, 120, 24], [10, 90, 120, 24], [10, 120, 120, 24]],
                    "styles": [[15, 16, 17, 0], [15, 16, 17, 0], [15, 16, 18, 0], [15, 16, 17, 0]],
                    "text": [0, 0, 0, 0],
                }
            },
            {
                "documentURL": 29,
                "nodes": {
                    "parentIndex":   [-1,  0,  1,  2],
                    "nodeType":      [ 9,  1, 11,  1],
                    "nodeName":      [ 2,  3,  4,  6],
                    "nodeValue":     [ 0,  0,  0,  0],
                    "backendNodeId": [90, 91, 92, 93],
                    "attributes":    [[], [], [], [7, 30]],
                    "shadowRootType": { "index": [2], "value": [5] },
                },
                "layout": { "nodeIndex": [], "bounds": [], "styles": [], "text": [] }
            }
        ]
    });

    let res = parse_closed_shadow_snapshot(&snapshot, "https://app.example/", &[], 1.0).unwrap();
    // Visible button emitted with offset + bounds + collapsed state.
    assert!(res.elements.iter().any(|e| {
        e["role"] == "button"
            && e["name"] == "Apply Filter"
            && e["backendNodeId"] == CLOSED_SHADOW_ID_OFFSET + 41
            && e["bounds"]["width"] == 100.0
            && e["states"].to_string().contains("\"collapsed\"")
    }));
    // Password, CSS-masked, and Korean-labelled fields are marked sensitive and feed secrets.
    for secret in ["LiveS3cr3t!", "CssMask999", "HiddenPw777", "KoreanCard12"] {
        let known = &res.secrets;
        assert!(known.iter().any(|s| s == secret), "{secret} in {known:?}");
    }
    // Hidden password (45) and display:none button (46) are NOT emitted.
    let hidden = [45, 46].map(|id| json!(CLOSED_SHADOW_ID_OFFSET + id));
    let mut ids = res.elements.iter().map(|e| &e["backendNodeId"]);
    assert!(!ids.any(|id| hidden.contains(id)));
    // Same-process iframe document[1] (93) is NEVER pierced!
    assert!(!res.elements.iter().any(|e| e["name"] == "IframeSecretBtn"));
    assert!(!res.admitted_backend_ids.contains(&93));
    assert!(res.admitted_backend_ids.contains(&41));

    // Sensitive origin emits only offset omitted: closed_shadow, zero secrets, zero admitted ids.
    let fenced =
        parse_closed_shadow_snapshot(&snapshot, "https://accounts.google.com./", &[], 1.0).unwrap();
    assert_eq!(fenced.elements.len(), 1);
    assert_eq!(fenced.elements[0]["omitted"], "closed_shadow");
    let id = &fenced.elements[0]["backendNodeId"];
    assert_eq!(*id, CLOSED_SHADOW_ID_OFFSET + 11);
    assert!(fenced.secrets.is_empty());
    assert!(fenced.admitted_backend_ids.is_empty());
}

#[test]
fn listed_hosts_and_their_subdomains_are_fenced() {
    for host in ["js.stripe.network", "api.checkout.com", "pay.kakao.com"] {
        let url = format!("https://{host}/");
        assert!(is_sensitive_origin(&url, &[]), "{host}");
    }
}

/// A secret can be split over generated texts that stand next to each other on screen.
#[test]
fn generated_texts_come_in_the_order_they_are_drawn() {
    let pseudo = |id: i64, kind: &str| json!({"nodeType": 1, "nodeId": id, "backendNodeId": id, "pseudoType": kind});
    let root = json!({"nodeType": 9, "children": [
        {"nodeType": 1, "nodeId": 1, "backendNodeId": 1,
         "pseudoElements": [pseudo(10, "before"), pseudo(40, "after")],
         "children": [{"nodeType": 1, "nodeId": 2, "backendNodeId": 2, "pseudoElements": [pseudo(20, "before")]}],
         "shadowRoots": [{"nodeType": 11, "children": [{"nodeType": 1, "nodeId": 3, "backendNodeId": 3, "pseudoElements": [pseudo(30, "after")]}]}]},
    ]});
    let drawn = pseudo_elements(&root, &|_| true).unwrap();
    let ids: Vec<i64> = drawn.into_iter().filter_map(Result::ok).collect();
    assert_eq!(ids, [10, 20, 30, 40]);
    assert_eq!(strings_and_pseudos(&root, 100).unwrap().2, [10, 20, 30, 40]);
}
