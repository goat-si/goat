use super::tests::make_state;
use super::*;

#[tokio::test]
async fn library_auth_files_ranges_and_mutations() {
    use axum::extract::{Path as AxumPath, RawQuery};
    use goat2_contracts::{MediaKind, MediaLibraryItem, MediaLibraryOrigin, MediaOperation};
    use goat2_host_media_gen::{file_tokens::FileTokens, library::MediaLibrary};
    let (_tmp, state) = make_state(false);
    let lib = MediaLibrary::new(&state.data_dir).unwrap();
    let id = format!("ml_{:032x}", 1);
    let bytes = b"\x89PNG\r\n\x1a\n12345678";
    let blob = lib.write_blob(&id, "png", bytes).unwrap();
    let item = MediaLibraryItem {
        id: id.clone(),
        kind: MediaKind::Image,
        operation: MediaOperation::GenerateImage,
        origin: MediaLibraryOrigin::Studio,
        provider: "test".into(),
        model: "test".into(),
        prompt: "test".into(),
        revised_prompt: None,
        aspect_ratio: None,
        width: None,
        height: None,
        duration_ms: None,
        has_audio: None,
        resolution: None,
        quality: None,
        output_format: None,
        transparent_background: None,
        mime_type: "image/png".into(),
        size_bytes: bytes.len() as u64,
        sha256: "test".into(),
        created_at_ms: 1,
        saved: false,
        thread_id: None,
        attachment_id: None,
        source_item_id: None,
        input_path: blob.to_string_lossy().into_owned(),
        file_name: "goat-image.png".into(),
        url: None,
        thumb_url: None,
        urls_expire_at_ms: None,
    };
    let mut item = lib.record(item, None).unwrap();
    FileTokens::new(&state.data_dir).decorate(&mut item);
    let token = item
        .url
        .as_deref()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(
        library_http::list(State(state.clone()), HeaderMap::new(), RawQuery(None))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        library_http::upload(State(state.clone()), HeaderMap::new(), Body::empty())
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let full = library_http::file(
        State(state.clone()),
        AxumPath(token.clone()),
        RawQuery(None),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(
        axum::body::to_bytes(full.into_body(), 100)
            .await
            .unwrap()
            .as_ref(),
        bytes
    );
    let mut range = HeaderMap::new();
    range.insert("range", "bytes=1-3".parse().unwrap());
    let partial =
        library_http::file(State(state.clone()), AxumPath(token), RawQuery(None), range).await;
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(partial.headers()["content-range"], "bytes 1-3/16");
    let mut invalid_range = HeaderMap::new();
    invalid_range.insert("range", "bytes=100-200".parse().unwrap());
    let token = item
        .url
        .as_deref()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(
        library_http::file(
            State(state.clone()),
            AxumPath(token),
            RawQuery(None),
            invalid_range
        )
        .await
        .status(),
        StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        library_http::file(
            State(state.clone()),
            AxumPath("unknown".into()),
            RawQuery(None),
            HeaderMap::new()
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    let mut auth = HeaderMap::new();
    auth.insert("authorization", "Bearer secret-tok".parse().unwrap());
    let update = library_http::patch(
        State(state.clone()),
        AxumPath(id.clone()),
        auth.clone(),
        Body::from(r#"{"saved":true}"#),
    )
    .await;
    assert_eq!(update.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(update.into_body(), 10000)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["saved"], true);
    assert!(body["url"].as_str().is_some());
    let mut thread_item = item.clone();
    thread_item.id = format!("ml_{:032x}", 2);
    thread_item.origin = MediaLibraryOrigin::Thread;
    thread_item.thread_id = Some("thr_1".into());
    thread_item.attachment_id = Some("att_1".into());
    let thread_path = std::fs::canonicalize(&state.data_dir)
        .unwrap()
        .join("threads/thr_1/blobs/att_1.png");
    std::fs::create_dir_all(thread_path.parent().unwrap()).unwrap();
    std::fs::write(&thread_path, bytes).unwrap();
    thread_item.input_path = thread_path.to_string_lossy().into_owned();
    lib.record(thread_item, None).unwrap();
    let matched = library_http::list(
        State(state.clone()),
        auth.clone(),
        RawQuery(Some("attachmentId=att_1&threadId=thr_1".into())),
    )
    .await;
    let matched: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(matched.into_body(), 10000)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(matched["total"], 1);
    assert!(matched["items"][0]["url"].as_str().is_some());
    async fn dispatch<S>(mut router: S, request: axum::http::Request<Body>) -> Response
    where
        S: axum::ServiceExt<
                axum::http::Request<Body>,
                Response = Response,
                Error = std::convert::Infallible,
            >,
    {
        router.call(request).await.unwrap()
    }
    let thread_id = format!("ml_{:032x}", 2);
    let delete_alias = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/media-gen/library/{thread_id}/delete"))
        .header("authorization", "Bearer secret-tok")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        dispatch(build_routes(state.clone()), delete_alias)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert!(thread_path.exists());
    let empty = library_http::list(
        State(state.clone()),
        auth.clone(),
        RawQuery(Some("attachmentId=missing&threadId=thr_1".into())),
    )
    .await;
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(empty.into_body(), 10000)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["total"], 0);
    let delete = axum::http::Request::builder()
        .method("DELETE")
        .uri(format!("/api/media-gen/library/{id}"))
        .header("authorization", "Bearer secret-tok")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        dispatch(build_routes(state.clone()), delete).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        library_http::delete(State(state.clone()), AxumPath(id.clone()), auth.clone())
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        library_http::patch(
            State(state),
            AxumPath(id),
            auth,
            Body::from(r#"{"saved":false}"#)
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn omitted_thread_id_resolves_studio_and_denies_output_path() {
    let (_tmp, state) = make_state(false);
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret-tok".parse().unwrap());
    let context = resolve_exec_ctx(&state, None).await.unwrap();
    assert!(context.thread_id.is_none());
    assert!(context.workspace_root.is_none());
    let response = handle_generate_image(
        State(state),
        RawQuery(None),
        headers,
        Body::from(r#"{"prompt":"test","outputPath":"/tmp/out.png"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

fn library_video_item(
    lib: &goat2_host_media_gen::library::MediaLibrary,
    data_dir: &std::path::Path,
    n: u32,
    bytes: &[u8],
    file_name: &str,
) -> goat2_contracts::MediaLibraryItem {
    use goat2_contracts::{MediaKind, MediaLibraryItem, MediaLibraryOrigin, MediaOperation};
    let id = format!("ml_{n:032x}");
    let blob = lib.write_blob(&id, "mp4", bytes).unwrap();
    let item = MediaLibraryItem {
        id,
        kind: MediaKind::Video,
        operation: MediaOperation::GenerateVideo,
        origin: MediaLibraryOrigin::Studio,
        provider: "test".into(),
        model: "test".into(),
        prompt: "test".into(),
        revised_prompt: None,
        aspect_ratio: None,
        width: None,
        height: None,
        duration_ms: None,
        has_audio: None,
        resolution: None,
        quality: None,
        output_format: None,
        transparent_background: None,
        mime_type: "video/mp4".into(),
        size_bytes: bytes.len() as u64,
        sha256: "test".into(),
        created_at_ms: u64::from(n),
        saved: false,
        thread_id: None,
        attachment_id: None,
        source_item_id: None,
        input_path: blob.to_string_lossy().into_owned(),
        file_name: file_name.into(),
        url: None,
        thumb_url: None,
        urls_expire_at_ms: None,
    };
    let mut item = lib.record(item, None).unwrap();
    goat2_host_media_gen::file_tokens::FileTokens::new(data_dir).decorate(&mut item);
    item
}

fn fake_mp4(len: usize) -> Vec<u8> {
    let mut bytes = b"\0\0\0\x18ftypmp42".to_vec();
    bytes.extend((0..len - bytes.len()).map(|i| (i % 251) as u8));
    bytes
}

fn file_token(item: &goat2_contracts::MediaLibraryItem) -> String {
    item.url
        .as_deref()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn library_file_is_served_with_nosniff_sandbox_and_a_safe_file_name() {
    use axum::extract::Path as AxumPath;
    let (_tmp, state) = make_state(false);
    let lib = goat2_host_media_gen::library::MediaLibrary::new(&state.data_dir).unwrap();
    let item = library_video_item(
        &lib,
        &state.data_dir,
        1,
        &fake_mp4(64),
        "evil\"name\\x;y\u{e9}.mp4",
    );
    for range in [None, Some("bytes=2-5"), Some("bytes=900-999")] {
        let mut headers = HeaderMap::new();
        if let Some(range) = range {
            headers.insert("range", range.parse().unwrap());
        }
        let response = library_http::file(
            State(state.clone()),
            AxumPath(file_token(&item)),
            RawQuery(None),
            headers,
        )
        .await;
        assert_eq!(
            response.headers()["x-content-type-options"],
            "nosniff",
            "{range:?}"
        );
        assert_eq!(
            response.headers()["content-security-policy"],
            "default-src 'none'; sandbox",
            "{range:?}"
        );
        if response.status().is_success() {
            assert_eq!(
                response.headers()["content-disposition"],
                "inline; filename=\"evil_name_x_y_.mp4\"",
                "{range:?}"
            );
        }
    }
}

#[tokio::test]
async fn library_video_range_reads_only_the_requested_bytes() {
    use axum::extract::Path as AxumPath;
    let (_tmp, state) = make_state(false);
    let lib = goat2_host_media_gen::library::MediaLibrary::new(&state.data_dir).unwrap();
    let bytes = fake_mp4(4 * 1024 * 1024);
    let item = library_video_item(&lib, &state.data_dir, 1, &bytes, "goat-video.mp4");
    let mut headers = HeaderMap::new();
    headers.insert("range", "bytes=2048000-2049023".parse().unwrap());
    library_http::reset_file_bytes_loaded();
    let response = library_http::file(
        State(state.clone()),
        AxumPath(file_token(&item)),
        RawQuery(None),
        headers,
    )
    .await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()["content-range"],
        format!("bytes 2048000-2049023/{}", bytes.len())
    );
    let content_length = response.headers().get("content-length").cloned();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body.as_ref(), &bytes[2_048_000..=2_049_023]);
    let loaded = library_http::file_bytes_loaded();
    assert!(
        loaded <= 64 * 1024,
        "a 1 KiB range loaded {loaded} bytes of a {} byte video",
        bytes.len()
    );
    assert_eq!(
        content_length.as_ref().map(|v| v.to_str().unwrap()),
        Some("1024")
    );

    // A full request streams the whole file and still matches it byte for byte.
    let response = library_http::file(
        State(state.clone()),
        AxumPath(file_token(&item)),
        RawQuery(None),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-length"],
        bytes.len().to_string()
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body.as_ref(), bytes.as_slice());

    // Suffix and open-ended ranges answer the right slice.
    for (range, start, end) in [
        ("bytes=-10", bytes.len() - 10, bytes.len() - 1),
        ("bytes=4194000-", 4_194_000, bytes.len() - 1),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert("range", range.parse().unwrap());
        let response = library_http::file(
            State(state.clone()),
            AxumPath(file_token(&item)),
            RawQuery(None),
            headers,
        )
        .await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT, "{range}");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), &bytes[start..=end], "{range}");
    }
}

#[tokio::test]
async fn capabilities_handler_serves_the_option_lists() {
    async fn dispatch<S>(mut router: S, request: axum::http::Request<Body>) -> Response
    where
        S: axum::ServiceExt<
                axum::http::Request<Body>,
                Response = Response,
                Error = std::convert::Infallible,
            >,
    {
        router.call(request).await.unwrap()
    }
    let (_tmp, state) = make_state(false);
    let request = axum::http::Request::builder()
        .method("GET")
        .uri("/api/media-gen/capabilities")
        .header("authorization", "Bearer secret-tok")
        .body(Body::empty())
        .unwrap();
    let response = dispatch(build_routes(state), request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let model = |id: &str| {
        body["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["modelId"] == id)
            .unwrap_or_else(|| panic!("{id} missing"))
            .clone()
    };
    let openai = model("gpt-image-2.6-sunburst");
    assert_eq!(
        openai["outputFormats"],
        serde_json::json!(["png", "jpeg", "webp"])
    );
    assert_eq!(
        openai["qualities"],
        serde_json::json!(["auto", "low", "medium", "high"])
    );
    assert_eq!(
        openai["aspectRatios"],
        serde_json::json!(["1:1", "3:2", "2:3"])
    );
    assert_eq!(
        openai["outputSizes"],
        serde_json::json!([
            {"aspectRatio": "1:1", "width": 1024, "height": 1024},
            {"aspectRatio": "3:2", "width": 1536, "height": 1024},
            {"aspectRatio": "2:3", "width": 1024, "height": 1536}
        ])
    );
    assert!(openai.get("outputSizesApproximate").is_none());
    // A model with no choice omits the lists, which clients read as empty.
    let google = model("gemini-nano-banana-3");
    for key in [
        "outputFormats",
        "qualities",
        "outputSizes",
        "outputSizesApproximate",
    ] {
        assert!(google.get(key).is_none(), "{key}");
    }
    assert_eq!(google["resolutions"], serde_json::json!(["1K", "2K", "4K"]));
    // codex_cli publishes prompt targets the result may miss.
    let codex = model("codex-cli-image");
    assert_eq!(codex["outputSizesApproximate"], true);
    assert_eq!(codex["outputSizes"].as_array().map(Vec::len), Some(7));
    assert_eq!(codex["resolutions"], serde_json::json!([]));
    for cli in ["antigravity-cli-image", "grok-cli-image"] {
        let m = model(cli);
        assert_eq!(m["resolutions"], serde_json::json!([]), "{cli}");
        assert!(m.get("outputSizes").is_none(), "{cli}");
    }
}

#[tokio::test]
async fn generate_handler_refuses_an_unoffered_quality_before_spending() {
    let (_tmp, state) = make_state(false);
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret-tok".parse().unwrap());
    let response = handle_generate_image(
        State(state.clone()),
        RawQuery(None),
        headers.clone(),
        Body::from(r#"{"prompt":"cup","provider":"google","model":"gemini-nano-banana-3","quality":"high"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = handle_generate_image(
        State(state),
        RawQuery(None),
        headers,
        Body::from(
            r#"{"prompt":"cup","provider":"openai","aspectRatio":"3:2","resolution":"1024x1024"}"#,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn library_handler_lists_the_recorded_options() {
    use goat2_host_media_gen::library::MediaLibrary;
    let (_tmp, state) = make_state(false);
    let lib = MediaLibrary::new(&state.data_dir).unwrap();
    let mut item = library_video_item(
        &lib,
        &state.data_dir,
        3,
        b"\0\0\0\x18ftypmp42abcdefgh",
        "goat-video.mp4",
    );
    item.id = format!("ml_{:032x}", 4);
    item.resolution = Some("1536x1024".into());
    item.quality = Some("high".into());
    item.output_format = Some("webp".into());
    item.transparent_background = Some(true);
    item.url = None;
    item.thumb_url = None;
    item.urls_expire_at_ms = None;
    lib.record(item, None).unwrap();
    let mut auth = HeaderMap::new();
    auth.insert("authorization", "Bearer secret-tok".parse().unwrap());
    let listed = library_http::list(State(state), auth, RawQuery(None)).await;
    assert_eq!(listed.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(listed.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let recorded = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["resolution"] == "1536x1024")
        .expect("item with options");
    assert_eq!(recorded["quality"], "high");
    assert_eq!(recorded["outputFormat"], "webp");
    assert_eq!(recorded["transparentBackground"], true);
}
