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
    let partial = library_http::file(State(state.clone()), AxumPath(token), range).await;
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
        library_http::file(State(state.clone()), AxumPath(token), invalid_range)
            .await
            .status(),
        StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        library_http::file(
            State(state.clone()),
            AxumPath("unknown".into()),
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
        headers,
        Body::from(r#"{"prompt":"test","outputPath":"/tmp/out.png"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
