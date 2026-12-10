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
    assert_eq!(closed_shadow_hosts(&root), Some(vec![2, 5]));
}

#[test]
fn strings_include_attributes_text_and_pseudo_ids() {
    let root = json!({"nodeType": 9, "children": [
        {"nodeType": 1, "attributes": ["title", "hint words"], "pseudoElements": [{"nodeId": 77, "pseudoType": "before"}],
         "shadowRoots": [{"shadowRootType": "closed", "children": [{"nodeType": 3, "nodeValue": "inside closed"}]}]},
    ]});
    let (text, pseudos) = strings_and_pseudos(&root, 10_000).unwrap();
    assert!(text.contains("hint words") && text.contains("inside closed"));
    assert_eq!(pseudos, vec![77]);
    assert!(strings_and_pseudos(&root, 3).is_none());
    let mut deep = json!({"nodeType": 3});
    for _ in 0..600 {
        deep = json!({"nodeType": 1, "children": [deep]});
    }
    assert!(closed_shadow_hosts(&deep).is_none());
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
