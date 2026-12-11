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
    assert_eq!(closed_root_nodes(&root), Some(vec![2, 5]));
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
    assert!(closed_root_nodes(&deep).is_none());
}

#[test]
fn css_content_values_decode_to_the_printed_text() {
    assert_eq!(
        css_content_text(r#""card " "4111 1111 " "1111 1111""#),
        "card 4111 1111 1111 1111"
    );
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
    assert_eq!(closed_root_nodes(&root), Some(vec![1, 2, 3]));
    let many: Vec<Value> = (0..2_100)
        .map(|i| json!({"nodeType": 1, "backendNodeId": 10 + i}))
        .collect();
    let big = json!({"nodeType": 1, "backendNodeId": 1, "shadowRoots": [{"shadowRootType": "closed", "children": many}]});
    assert!(closed_root_nodes(&big).is_none());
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
fn closed_shadow_origin_sensitivity_and_subtree_masking() {
    assert!(is_sensitive_origin("https://pay.example/checkout"));
    assert!(is_sensitive_origin("https://accounts.google.com/signin"));
    assert!(is_sensitive_origin("https://js.stripe.com/v3/"));
    assert!(is_sensitive_origin("about:blank"));
    assert!(!is_sensitive_origin("https://app.example/dashboard"));
    assert!(!is_sensitive_origin("http://127.0.0.1:8080/widget"));

    let shadow = json!({
        "nodeType": 11,
        "shadowRootType": "closed",
        "children": [
            {
                "nodeType": 1,
                "nodeName": "BUTTON",
                "backendNodeId": 41,
                "attributes": ["aria-label", "Apply Filter", "aria-expanded", "false"],
                "children": [{"nodeType": 3, "backendNodeId": 42, "nodeValue": "Apply Filter"}]
            },
            {
                "nodeType": 1,
                "nodeName": "INPUT",
                "backendNodeId": 43,
                "attributes": ["type", "password", "name", "secret_pw", "value", "S3cr3tP4ss"]
            }
        ]
    });
    let mut elements = Vec::new();
    let mut secrets = Vec::new();
    collect_closed_subtree_elements(&shadow, Some(10), false, &mut elements, &mut secrets);
    assert!(elements.iter().any(|e| {
        e["role"] == "button"
            && e["name"] == "Apply Filter"
            && e["states"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v == "collapsed"))
    }));
    assert!(
        elements
            .iter()
            .any(|e| e["sensitive"] == true && e["field"]["kind"] == "password")
    );
    assert_eq!(secrets, vec!["S3cr3tP4ss".to_owned()]);
}
