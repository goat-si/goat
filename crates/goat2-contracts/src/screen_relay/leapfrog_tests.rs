use super::super::ScreenTabRequest;
use serde_json::json;

fn tab() -> serde_json::Value {
    json!({"threadId":"t","tabId":"a","generation":1})
}

fn parses(value: serde_json::Value) -> bool {
    serde_json::from_value::<ScreenTabRequest>(value.clone())
        .map(|r| !matches!(r, ScreenTabRequest::Unknown(_)))
        .unwrap_or(false)
}

fn roundtrips(op: serde_json::Value) {
    let parsed: ScreenTabRequest =
        serde_json::from_value(op.clone()).unwrap_or_else(|e| panic!("{op}: {e}"));
    assert!(!matches!(parsed, ScreenTabRequest::Unknown(_)), "{op}");
    assert_eq!(serde_json::to_value(&parsed).unwrap(), op);
}

#[test]
fn browser_41_ops_roundtrip_with_bounded_options() {
    for op in [
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"profileId":"work-2"}}),
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"incognito":true}}),
        json!({"op":"dom_settle","tabRef":tab()}),
        json!({"op":"dom_settle","tabRef":tab(),"quietMs":20,"noisyCeilingMs":50,"timeoutMs":10000}),
        json!({"op":"wait_for_function","tabRef":tab(),"expression":"window.ready === true"}),
        json!({"op":"wait_for_function","tabRef":tab(),"expression":"1","timeoutMs":30000,"pollingMs":50}),
        json!({"op":"wait_for_download","tabRef":tab()}),
        json!({"op":"wait_for_download","tabRef":tab(),"filename":".csv","urlIncludes":"/export","timeoutMs":120000}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{}}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{"landscape":true,"printBackground":true,"scale":0.5,"paper":"a4","pageRanges":"1-3, 5"}}),
        json!({"op":"export_har","tabRef":tab(),"query":{}}),
        json!({"op":"export_har","tabRef":tab(),"query":{"url":"/api/","limit":200}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"**/api/*","action":{"kind":"abort"}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*/api/user","action":{"kind":"fulfill","status":200,"headers":[{"name":"x-mock","value":"1"}],"body":"{\"ok\":true}","contentType":"application/json"},"times":1}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"x-trace","value":"abc"}],"removeHeaders":["x-debug"]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*.png","action":{"kind":"delay","ms":10000}}}),
        json!({"op":"unroute","tabRef":tab()}),
        json!({"op":"unroute","tabRef":tab(),"pattern":"**/api/*"}),
    ] {
        roundtrips(op);
    }
}

#[test]
fn browser_41_ops_refuse_out_of_bounds_and_unsafe_values() {
    let long_pattern = "a".repeat(513);
    for op in [
        // Profiles: exactly one choice, a safe id.
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{}}),
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"incognito":false}}),
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"profileId":"work","incognito":true}}),
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"profileId":"../default"}}),
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"profileId":""}}),
        json!({"op":"open_with_profile","url":"https://example.com/","profile":{"partition":"persist:x"}}),
        // Waits.
        json!({"op":"dom_settle","tabRef":tab(),"quietMs":19}),
        json!({"op":"dom_settle","tabRef":tab(),"noisyCeilingMs":5001}),
        json!({"op":"dom_settle","tabRef":tab(),"timeoutMs":10001}),
        json!({"op":"dom_settle","tabRef":tab(),"timeoutMs":null}),
        json!({"op":"dom_settle","tabRef":tab(),"selector":"#a"}),
        json!({"op":"wait_for_function","tabRef":tab(),"expression":"1","timeoutMs":30001}),
        json!({"op":"wait_for_function","tabRef":tab(),"expression":"1","pollingMs":10}),
        json!({"op":"wait_for_function","tabRef":tab(),"expression":"1","polling":"raf"}),
        json!({"op":"wait_for_download","tabRef":tab(),"timeoutMs":120001}),
        json!({"op":"wait_for_download","tabRef":tab(),"saveAs":"/etc/passwd"}),
        // PDF.
        json!({"op":"pdf","tabRef":tab(),"pdf":{"scale":3}}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{"paper":"a0"}}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{"pageRanges":"1; 2"}}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{"displayHeaderFooter":true}}),
        json!({"op":"pdf","tabRef":tab(),"pdf":{"headerTemplate":"<span class=url></span>"}}),
        // HAR.
        json!({"op":"export_har","tabRef":tab(),"query":{"limit":0}}),
        json!({"op":"export_har","tabRef":tab(),"query":{"includeBodies":true}}),
        // Routes: credentials, cookies and transport headers are never set; no url rewriting.
        json!({"op":"route","tabRef":tab(),"route":{"pattern":long_pattern,"action":{"kind":"abort"}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"Cookie","value":"sid=1"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"authorization","value":"Bearer x"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"Proxy-Foo","value":"1"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"X-Api-Key","value":"k"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"Origin","value":"https://evil.example"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"Referer","value":"https://evil.example/"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","removeHeaders":["Sec-Fetch-Site"]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","removeHeaders":["origin"]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","removeHeaders":["Cookie"]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"X-CSRF-Token","value":"k"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"fulfill","status":200,"headers":[{"name":"x-session-id","value":"s"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":[{"name":"x-a","value":"1\r\nx-b: 2"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","url":"https://evil.example/"}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"fulfill","status":200,"headers":[{"name":"Set-Cookie","value":"sid=1"}]}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"fulfill","status":101}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"delay","ms":10001}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"abort","errorReason":"dns"}}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"abort"},"times":0}}),
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"redirect"}}}),
        json!({"op":"unroute","tabRef":tab(),"pattern":""}),
        // Rows and the inbox. An empty id list must not read as "every item".
        json!({"op":"extract","tabRef":tab(),"items":"li","fields":{}}),
        json!({"op":"extract","tabRef":tab(),"items":"li","fields":{"":"h2"}}),
        json!({"op":"extract","tabRef":tab(),"items":"li","fields":{"a":"h2"},"limit":501}),
        json!({"op":"collect","tabRef":tab(),"items":"li","fields":{"a":"h2"},"limit":2001}),
        json!({"op":"collect","tabRef":tab(),"items":"li","fields":{"a":"h2"},"scrolls":101}),
        json!({"op":"read_inbox","limit":51}),
        json!({"op":"clear_inbox","ids":[]}),
        json!({"op":"clear_inbox","ids":vec!["i"; 51]}),
        json!({"op":"human_navigate","tabRef":tab()}),
    ] {
        assert!(!parses(op.clone()), "{op}");
    }
    let too_many: Vec<_> = (0..17)
        .map(|i| json!({"name": format!("x-h{i}"), "value": "1"}))
        .collect();
    assert!(!parses(
        json!({"op":"route","tabRef":tab(),"route":{"pattern":"*","action":{"kind":"continue","setHeaders":too_many}}})
    ));
}

#[test]
fn renderer_profile_id_maps_incognito_to_the_in_memory_profile() {
    let incognito: super::ScreenTabProfile =
        serde_json::from_value(json!({"incognito":true})).unwrap();
    assert_eq!(incognito.renderer_profile_id(), "incognito");
    let named: super::ScreenTabProfile =
        serde_json::from_value(json!({"profileId":"work","incognito":false})).unwrap();
    assert_eq!(named.renderer_profile_id(), "work");
}
