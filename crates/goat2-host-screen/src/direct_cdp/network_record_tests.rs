use super::*;

const PAGE_URL: &str = "https://app.example/home";

fn page(frame_sessions: &HashMap<String, String>) -> PageFacts<'_> {
    PageFacts {
        main_frame_id: "main",
        url: PAGE_URL,
        frame_sessions,
        external: false,
    }
}

fn request(id: &str, url: &str, frame: &str, kind: &str) -> Value {
    json!({
        "requestId": id, "loaderId": "doc-1", "documentURL": PAGE_URL, "frameId": frame,
        "type": kind, "timestamp": 10.0,
        "request": {"url": url, "method": "GET", "headers": {}},
    })
}

fn feed(recorder: &mut NetworkRecorder, method: &str, params: &Value, now: Instant) {
    recorder.record(method, params, &page(&HashMap::new()), 1_000, now);
}

#[test]
fn a_request_keeps_no_query_value_credential_cookie_or_body() {
    let mut recorder = NetworkRecorder::default();
    let now = Instant::now();
    let mut started = request(
        "r1",
        "https://user:pw@app.example/api?token=abc123&page=2#frag",
        "main",
        "XHR",
    );
    started["request"] = json!({
        "url": started["request"]["url"], "method": "post", "postData": "password=hunter2",
        "headers": {"Cookie": "sid=s3cret", "Authorization": "Bearer t0ken", "Content-Type": "application/json"},
    });
    feed(&mut recorder, "Network.requestWillBeSent", &started, now);
    feed(
        &mut recorder,
        "Network.responseReceived",
        &json!({"requestId": "r1", "type": "XHR", "response": {
            "status": 201, "mimeType": "application/json", "fromDiskCache": false,
            "headers": {"Set-Cookie": "sid=s3cret", "Server": "x", "Cache-Control": "a".repeat(300)},
        }}),
        now,
    );
    feed(
        &mut recorder,
        "Network.loadingFinished",
        &json!({"requestId": "r1", "timestamp": 10.25, "encodedDataLength": 42.0}),
        now,
    );
    let entry = recorder.http().next().unwrap();
    assert_eq!(entry.url, "https://app.example/api?token=&page=");
    assert_eq!((entry.method, entry.resource_type), ("POST", "xhr"));
    assert_eq!((entry.status, entry.duration_ms), (Some(201), Some(250)));
    assert_eq!(entry.encoded_bytes, Some(42));
    assert_eq!(
        entry.request_headers.values,
        [("content-type".to_owned(), "application/json".to_owned())]
    );
    assert_eq!(entry.request_headers.names, ["authorization", "cookie"]);
    // An allowlisted value too long to show whole is a name.
    assert_eq!(
        entry.response_headers.as_ref().unwrap().names,
        ["cache-control", "set-cookie"]
    );
    let all = format!("{entry:?}");
    for hidden in ["abc123", "s3cret", "t0ken", "hunter2", "pw", "frag"] {
        assert!(!all.contains(hidden), "{hidden}: {all}");
    }
}

#[test]
fn a_redirect_ends_the_hop_before_it_and_the_ring_counts_what_it_drops() {
    let mut recorder = NetworkRecorder::default();
    let now = Instant::now();
    let first = request("r", "https://app.example/old", "main", "Document");
    feed(&mut recorder, "Network.requestWillBeSent", &first, now);
    let mut second = request("r", "https://app.example/new", "main", "Document");
    second["redirectResponse"] = json!({"status": 302, "headers": {"Location": "/new?code=1"}});
    feed(&mut recorder, "Network.requestWillBeSent", &second, now);
    let seen: Vec<_> = recorder.http().map(|e| (e.url.clone(), e.status)).collect();
    assert_eq!(
        seen,
        [
            ("https://app.example/old".to_owned(), Some(302)),
            ("https://app.example/new".to_owned(), None)
        ]
    );
    for n in 0..RING_LIMIT {
        let params = request(&format!("n{n}"), "https://app.example/x", "main", "Fetch");
        feed(&mut recorder, "Network.requestWillBeSent", &params, now);
    }
    assert_eq!(recorder.http().count(), RING_LIMIT);
    assert_eq!(recorder.dropped(), (2, 0));
    // A request whose entry fell out of the ring still ends for networkIdle.
    let end = json!({"requestId": "r", "timestamp": 11.0});
    feed(&mut recorder, "Network.loadingFinished", &end, now);
}

#[test]
fn urls_that_cannot_be_shown_keep_only_their_origin_or_scheme() {
    let long = format!("https://app.example:8443/a?q={}", "s".repeat(5_000));
    assert_eq!(
        recordable_url(&long).unwrap(),
        "https://app.example:8443/\u{2026}"
    );
    assert_eq!(recordable_url("data:text/plain,secret").unwrap(), "data:");
    assert_eq!(recordable_url("blob:https://a/1").unwrap(), "blob:");
    assert_eq!(recordable_url("not a url"), None);
}

#[test]
fn network_idle_waits_for_the_main_frame_and_the_pages_own_origin_only() {
    let start = Instant::now();
    let later = |ms: u64| start + Duration::from_millis(ms);
    // (url, frame, type) of requests that never end, and whether they hold networkIdle back.
    for (url, frame, kind, holds) in [
        ("https://cdn.example/app.js", "main", "Script", true),
        ("https://app.example/api", "child", "Fetch", true),
        ("https://ads.example/pixel", "child", "Image", false),
        ("https://app.example/live", "main", "EventSource", false),
        ("https://app.example/beacon", "main", "Ping", false),
        // Worker requests name no frame.
        ("https://app.example/sync", "", "Fetch", false),
        ("data:text/plain,x", "main", "Image", false),
    ] {
        let mut recorder = NetworkRecorder::default();
        assert!(recorder.is_quiet(start));
        let params = request("r", url, frame, kind);
        feed(&mut recorder, "Network.requestWillBeSent", &params, start);
        assert_eq!(!recorder.is_quiet(later(60_000)), holds, "{url} {kind}");
    }

    for (id, doc, frame, hk, hv) in [
        ("sw", PAGE_URL, "main", "Service-Worker", "script"),
        ("shw", PAGE_URL, "main", "Sec-Fetch-Dest", "sharedworker"),
        ("w", PAGE_URL, "main", "Sec-Fetch-Dest", "worker"),
        ("pf", PAGE_URL, "main", "Sec-Purpose", "prefetch"),
        ("x", "https://ads.example/e", "oopif-child", "X", "1"),
    ] {
        let mut recorder = NetworkRecorder::default();
        let mut params = request(id, "https://app.example/w.js", frame, "Fetch");
        params["documentURL"] = json!(doc);
        params["request"]["headers"] = json!({ hk: hv });
        feed(&mut recorder, "Network.requestWillBeSent", &params, start);
        assert!(recorder.is_quiet(later(60_000)), "{id}");
    }
}

#[test]
fn network_idle_needs_a_quiet_half_second_after_the_last_request() {
    let start = Instant::now();
    let later = |ms: u64| start + Duration::from_millis(ms);
    for end in ["Network.loadingFinished", "Network.loadingFailed"] {
        let mut recorder = NetworkRecorder::default();
        let params = request("r", "https://app.example/api", "main", "Fetch");
        feed(&mut recorder, "Network.requestWillBeSent", &params, start);
        let ended = json!({"requestId": "r", "timestamp": 11.0});
        feed(&mut recorder, end, &ended, later(1_000));
        assert!(!recorder.is_quiet(later(1_499)), "{end}");
        assert!(recorder.is_quiet(later(1_500)), "{end}");
        // The agent acted: what it started may not have reached the network yet.
        recorder.touch(later(2_000));
        assert!(!recorder.is_quiet(later(2_100)));
    }
}

/// A sandboxed frame of the page's own origin moves to a process of its own while its document loads: the
/// tab's session hears the start of that request and never its end.
#[test]
fn a_frame_that_leaves_the_process_takes_its_open_requests_along() {
    let start = Instant::now();
    let much_later = start + Duration::from_secs(60);
    let mut recorder = NetworkRecorder::default();
    let inner = request("f", "https://app.example/inner", "child", "Document");
    feed(&mut recorder, "Network.requestWillBeSent", &inner, start);
    recorder.frame_left("another");
    assert!(!recorder.is_quiet(much_later));
    recorder.frame_left("child");
    assert!(recorder.is_quiet(much_later));
    // It navigates again: the start may still be reported here.
    let sessions = HashMap::from([("child".to_owned(), "s".to_owned())]);
    let again = request("g", "https://app.example/inner", "child", "Document");
    recorder.record(
        "Network.requestWillBeSent",
        &again,
        &page(&sessions),
        1_000,
        start,
    );
    assert!(recorder.is_quiet(much_later));
}

#[test]
fn cookies_are_remembered_with_their_names_after_they_are_replaced() {
    let mut recorder = NetworkRecorder::default();
    let now = Instant::now();
    let sent = json!({"requestId": "r", "associatedCookies": [{"cookie": {"name": "sid", "value": "first-value"}}]});
    feed(
        &mut recorder,
        "Network.requestWillBeSentExtraInfo",
        &sent,
        now,
    );
    let set = json!({"requestId": "r", "headers": {"set-cookie": "sid=second=value; Path=/\nflag=1; Secure"}});
    feed(
        &mut recorder,
        "Network.responseReceivedExtraInfo",
        &set,
        now,
    );
    let known: Vec<_> = recorder.cookies().cloned().collect();
    let sid = |value: &str| ("sid".to_owned(), value.to_owned());
    assert_eq!(known, [sid("first-value"), sid("second=value")]);
    // Every reply is masked with all of them, so neither their number nor their size grows for good.
    for n in 0..200 {
        recorder.remember_cookie("sid", &format!("value-{n}"));
    }
    assert_eq!(recorder.cookies().count(), MAX_COOKIE_VALUES);
    for n in 0..20 {
        recorder.remember_cookie("sid", &format!("{n:04}{}", "x".repeat(4_000)));
    }
    let bytes: usize = recorder.cookies().map(|(n, v)| n.len() + v.len()).sum();
    assert!(bytes <= MAX_COOKIE_BYTES, "{bytes}");
    assert!(recorder.cookies().last().unwrap().1.starts_with("0019"));
}

#[test]
fn a_new_document_forgets_the_open_requests_of_the_old_one() {
    let start = Instant::now();
    let mut recorder = NetworkRecorder::default();
    let old = request("old", "https://app.example/stuck", "main", "Fetch");
    feed(&mut recorder, "Network.requestWillBeSent", &old, start);
    let mut new = request("new", "https://app.example/next", "main", "Document");
    new["loaderId"] = json!("doc-2");
    feed(&mut recorder, "Network.requestWillBeSent", &new, start);
    recorder.document_changed(Some("doc-2"), start);
    let much_later = start + Duration::from_secs(60);
    assert!(!recorder.is_quiet(much_later), "the new page still loads");
    let end = json!({"requestId": "new", "timestamp": 11.0});
    feed(&mut recorder, "Network.loadingFinished", &end, start);
    assert!(recorder.is_quiet(much_later));
}

#[test]
fn websocket_frames_keep_a_scrubbed_preview_and_their_size() {
    let mut recorder = NetworkRecorder::default();
    let now = Instant::now();
    let created = json!({"requestId": "w", "url": "wss://app.example/live?ticket=t1"});
    feed(&mut recorder, "Network.webSocketCreated", &created, now);
    let text = r#"{"type":"login","auth":{"user":"a"},"deep":[{"access_token":"tok-1"}],"n":1}"#;
    let sent = json!({"requestId": "w", "response": {"opcode": 1.0, "payloadData": text}});
    feed(&mut recorder, "Network.webSocketFrameSent", &sent, now);
    let binary = json!({"requestId": "w", "response": {"opcode": 2, "payloadData": "AAAAAAAA"}});
    feed(
        &mut recorder,
        "Network.webSocketFrameReceived",
        &binary,
        now,
    );
    let closed = json!({"requestId": "w"});
    feed(&mut recorder, "Network.webSocketClosed", &closed, now);
    feed(&mut recorder, "Network.webSocketFrameSent", &sent, now);
    let frames: Vec<&WsEntry> = recorder.ws().collect();
    let kinds: Vec<_> = frames.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, ["open", "frame", "frame", "closed"]);
    assert_eq!(frames[0].url, "wss://app.example/live?ticket=");
    assert_eq!(frames[1].direction, Some("sent"));
    assert_eq!(frames[1].size, Some(text.len() as u64));
    let preview = &frames[1].preview.as_ref().unwrap().text;
    let preview: Value = serde_json::from_str(&preview.to_lowercase()).unwrap();
    assert_eq!(
        preview,
        json!({"type": "login", "auth": "[redacted]", "deep": [{"access_token": "[redacted]"}], "n": 1})
    );
    assert_eq!((frames[2].size, &frames[2].preview), (Some(6), &None));
}

#[test]
fn previews_of_plain_text_end_at_their_first_sensitive_key() {
    for (payload, hidden) in [
        ("hello password: hunter2 and more", "hunter2"),
        ("a=1&session=abcdef", "abcdef"),
        ("use Bearer abc.def-ghi now", "abc.def"),
        ("jwt eyJhbGciOi.eyJzdWIiOi.c2lnbmF0 end", "eyJzdWIiOi"),
        (r#"{"token":"half a json"#, "half"),
    ] {
        let preview = scrub_preview(payload);
        assert!(!preview.text.contains(hidden), "{}", preview.text);
    }
    let long = scrub_preview(&"x".repeat(2_000));
    assert!(long.cut);
    assert_eq!(long.text.len(), PREVIEW_CHARS + PREVIEW_LOOKAHEAD);
    assert!(!scrub_preview("short").cut);
}

/// What is not known about a frame counts as a navigation under way.
#[test]
fn a_frame_is_left_until_its_navigation_is_known_to_be_over() {
    let mut recorder = NetworkRecorder::default();
    recorder.frame_leaves("child", "a", false);
    recorder.navigation_failed("a");
    assert!(!recorder.is_leaving("child", None));

    // The frames of a page go with it, and a navigation that began after the commit's stays.
    recorder.frame_leaves("child", "b", false);
    recorder.frame_leaves("main", "next", false);
    recorder.frame_leaves("main", "later", false);
    recorder.frame_shows("main", "next", false, true);
    assert!(!recorder.is_leaving("child", None));
    assert!(recorder.is_leaving("main", None));
    assert!(!recorder.is_leaving("main", Some("later")));

    // A navigation over the cap is not recorded, so it cannot be known to be over.
    for n in 0..MAX_LEAVING_FRAMES {
        recorder.frame_leaves(&format!("frame-{n}"), &format!("loader-{n}"), false);
    }
    for n in 0..MAX_LEAVING_FRAMES {
        recorder.navigation_failed(&format!("loader-{n}"));
    }
    recorder.navigation_failed("later");
    assert!(recorder.is_leaving("another", None));
}
