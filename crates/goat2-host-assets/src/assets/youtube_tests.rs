use super::*;
use crate::files::file_io::{self, FileFailure, ReadTargetError, ReadTargetOutcome};
use goat2_contracts::workspace_files::WorkspaceFileRange;

#[test]
fn validates_supported_public_and_unlisted_youtube_url_forms() {
    let cases = [
        (
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "dQw4w9WgXcQ",
            YouTubeUrlForm::Watch,
        ),
        (
            "https://youtube.com/watch?v=aB3_dE-6gH9",
            "aB3_dE-6gH9",
            YouTubeUrlForm::Watch,
        ),
        (
            "http://m.youtube.com/watch?v=dQw4w9WgXcQ&t=42s&si=track123",
            "dQw4w9WgXcQ",
            YouTubeUrlForm::Watch,
        ),
        (
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=PL12345",
            "dQw4w9WgXcQ",
            YouTubeUrlForm::Watch,
        ),
        (
            "https://youtu.be/dQw4w9WgXcQ",
            "dQw4w9WgXcQ",
            YouTubeUrlForm::ShortLink,
        ),
        (
            "https://youtu.be/aB3_dE-6gH9?t=15&si=xyz",
            "aB3_dE-6gH9",
            YouTubeUrlForm::ShortLink,
        ),
        (
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "dQw4w9WgXcQ",
            YouTubeUrlForm::Shorts,
        ),
        (
            "https://youtube.com/shorts/aB3_dE-6gH9/",
            "aB3_dE-6gH9",
            YouTubeUrlForm::Shorts,
        ),
    ];

    for (raw, expected_id, expected_form) in cases {
        assert!(is_youtube_candidate(raw), "candidate: {raw}");
        let parsed = validate_youtube_url(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(parsed.video_id, expected_id, "{raw}");
        assert_eq!(parsed.form, expected_form, "{raw}");
        assert_eq!(
            parsed.canonical_url,
            format!("https://www.youtube.com/watch?v={expected_id}"),
            "{raw}"
        );
        assert_eq!(parsed.mime_type, YOUTUBE_MULTIMODAL_MIME);
    }
}

#[test]
fn rejects_spoofed_credentialed_non_http_ssrf_and_playlist_only_urls() {
    let cases: &[(&str, &str)] = &[
        // Spoofed hosts
        (
            "https://notyoutube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        (
            "https://youtube.com.evil.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        (
            "https://evil.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        (
            "https://accounts.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        (
            "https://studio.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        (
            "https://youtu.be.evil.com/dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        (
            "https://youtube.com./watch?v=dQw4w9WgXcQ",
            "youtube_url_disallowed_host",
        ),
        // Credentialed URLs
        (
            "https://user:pass@www.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_credentials_not_allowed",
        ),
        (
            "https://user@youtu.be/dQw4w9WgXcQ",
            "youtube_url_credentials_not_allowed",
        ),
        (
            "https://@youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_credentials_not_allowed",
        ),
        (
            "https:@youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_credentials_not_allowed",
        ),
        (
            "https:///@youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_credentials_not_allowed",
        ),
        (
            "https://youtube.com@evil.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_credentials_not_allowed",
        ),
        // Non-http(s) schemes
        ("file:///etc/passwd", "youtube_url_unsupported_scheme"),
        (
            "ftp://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_unsupported_scheme",
        ),
        (
            "javascript:alert('https://youtube.com/watch?v=dQw4w9WgXcQ')",
            "youtube_url_unsupported_scheme",
        ),
        (
            "data:text/html,https://youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_unsupported_scheme",
        ),
        (
            "ws://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube_url_unsupported_scheme",
        ),
        // SSRF / private / IP hosts
        (
            "http://127.0.0.1/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "https://169.254.169.254/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://10.0.0.1/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://[::1]/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://[::ffff:127.0.0.1]/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://localhost/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://youtube.localhost/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://metadata.google.internal/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        (
            "http://2130706433/watch?v=dQw4w9WgXcQ",
            "youtube_url_ssrf_blocked",
        ),
        // Explicit non-default ports
        (
            "https://www.youtube.com:8080/watch?v=dQw4w9WgXcQ",
            "youtube_url_explicit_port_not_allowed",
        ),
        // Playlists-only
        (
            "https://www.youtube.com/playlist?list=PL1234567890",
            "youtube_url_playlist_only",
        ),
        (
            "https://www.youtube.com/watch?list=PL1234567890",
            "youtube_url_playlist_only",
        ),
        (
            "https://www.youtube.com/watch?v=&list=PL1234567890",
            "youtube_url_playlist_only",
        ),
        (
            "https://youtu.be/playlist?list=PL1234567890",
            "youtube_url_playlist_only",
        ),
        // Unsupported paths & malformed IDs
        (
            "https://www.youtube.com/watch",
            "youtube_url_missing_video_id",
        ),
        (
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&v=aB3_dE-6gH9",
            "youtube_url_ambiguous_video_id",
        ),
        (
            "https://www.youtube.com/watch?v=too_short",
            "youtube_url_invalid_video_id",
        ),
        (
            "https://www.youtube.com/shorts/dQw4w9WgXcQ/extra",
            "youtube_url_unsupported_path",
        ),
        (
            "https://youtu.be/dQw4w9WgXcQ/extra",
            "youtube_url_unsupported_path",
        ),
        (
            "https://www.youtube.com/@channelname",
            "youtube_url_unsupported_path",
        ),
        (
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ\\evil",
            "youtube_url_invalid_chars",
        ),
    ];

    for (raw, expected_code) in cases {
        let err = validate_youtube_url(raw).expect_err(raw);
        assert_eq!(err.code(), *expected_code, "url={raw} err={err:?}");
    }
}

#[test]
fn rejects_file_only_slice_options_and_routes_compatible_passthrough() {
    let url = "https://youtu.be/dQw4w9WgXcQ";
    let ok = resolve_youtube_multimodal_passthrough(
        url,
        &FileSliceOptions::default(),
        MultimodalRouteKind::MultimodalRead,
    )
    .expect("compatible route passes through canonical YouTube URL");
    assert_eq!(
        ok.canonical_url,
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
    );
    assert!(!ok.requires_download);
    let roundtrip: YouTubeMultimodalPassThrough =
        serde_json::from_str(&serde_json::to_string(&ok).unwrap()).unwrap();
    assert_eq!(roundtrip, ok);

    // Local paths and non-YouTube names must not be captured as YouTube URLs.
    for local_path in [
        "C://Users/x/a.txt",
        "C:\\Users\\x\\a.txt",
        "C:/Users/x/a.txt",
        "\\\\srv\\share\\file.txt",
        "~/notes.md",
        "data:export.csv",
        "javascript:notes.md",
        "docs/data:export.csv",
    ] {
        assert!(
            !is_youtube_candidate(local_path),
            "local path: {local_path}"
        );
        assert!(
            !is_youtube_host_http_url(local_path),
            "local path host check: {local_path}"
        );
    }
    assert!(!is_youtube_host_http_url("https://example.com/a"));

    let slice_cases = [
        (
            FileSliceOptions {
                start_line: Some(1),
                ..Default::default()
            },
            vec!["startLine"],
        ),
        (
            FileSliceOptions {
                end_line: Some(20),
                ..Default::default()
            },
            vec!["endLine"],
        ),
        (
            FileSliceOptions {
                byte_offset: Some(128),
                ..Default::default()
            },
            vec!["byteOffset"],
        ),
        (
            FileSliceOptions {
                start_line: Some(1),
                end_line: Some(50),
                byte_offset: Some(0),
                start_byte: Some(4),
                max_bytes: Some(1024),
                max_lines: Some(10),
                byte_length: Some(512),
            },
            vec![
                "startLine",
                "endLine",
                "byteOffset",
                "startByte",
                "maxBytes",
                "maxLines",
                "byteLength",
            ],
        ),
    ];

    for (opts, expected_fields) in slice_cases {
        let err =
            resolve_youtube_multimodal_passthrough(url, &opts, MultimodalRouteKind::MultimodalRead)
                .unwrap_err();
        assert_eq!(err.code(), "youtube_slice_options_unsupported");
        assert_eq!(
            err,
            YouTubeMultimodalError::FileSliceOptionsUnsupported {
                fields: expected_fields.clone(),
            }
        );
        let cmd_err = err.to_command_error();
        assert_eq!(cmd_err.reason, "youtube_slice_options_unsupported");
        assert_eq!(
            cmd_err
                .details
                .as_ref()
                .and_then(|d| d.get("rejectedFields")),
            Some(&serde_json::json!(expected_fields))
        );
    }

    let incompat = resolve_youtube_multimodal_passthrough(
        url,
        &FileSliceOptions::default(),
        MultimodalRouteKind::WorkspaceWrite,
    )
    .unwrap_err();
    assert_eq!(incompat.code(), "youtube_route_incompatible");

    // Narrow file_io route wiring: compatible multimodal read passes through; slice range rejects.
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let passthrough =
        file_io::read_or_youtube_passthrough(cwd, url, false, None, None, None, None, 1024 * 1024)
            .expect("multimodal read route accepts YouTube URL");
    assert!(matches!(
        passthrough,
        ReadTargetOutcome::YouTubePassThrough(p) if p.video_id == "dQw4w9WgXcQ"
    ));

    let range_err = file_io::read_or_youtube_passthrough(
        cwd,
        url,
        false,
        Some(WorkspaceFileRange {
            offset: 0,
            length: 64,
        }),
        None,
        None,
        None,
        1024 * 1024,
    )
    .unwrap_err();
    assert!(matches!(
        range_err,
        ReadTargetError::YouTube(YouTubeMultimodalError::FileSliceOptionsUnsupported { .. })
    ));

    let text_route_range = file_io::read_with_scope(
        cwd,
        url,
        false,
        Some(WorkspaceFileRange {
            offset: 0,
            length: 64,
        }),
        None,
        None,
        1024 * 1024,
    )
    .unwrap_err();
    assert_eq!(
        text_route_range,
        FileFailure::YouTubeSliceOptionsUnsupported
    );

    // Local POSIX filenames containing `data:`/`javascript:` still open cleanly via read_with_scope.
    #[cfg(unix)]
    {
        std::fs::write(dir.path().join("data:export.csv"), "a,b\n1,2\n").unwrap();
        std::fs::write(dir.path().join("javascript:notes.md"), "hello\n").unwrap();
        let csv =
            file_io::read_with_scope(cwd, "data:export.csv", false, None, None, None, 1024 * 1024)
                .expect("workspace file named data:export.csv remains readable");
        assert_eq!(csv.contents, "a,b\n1,2\n");
        let notes = file_io::read_with_scope(
            cwd,
            "javascript:notes.md",
            false,
            None,
            None,
            None,
            1024 * 1024,
        )
        .expect("workspace file named javascript:notes.md remains readable");
        assert_eq!(notes.contents, "hello\n");
        let missing_non_yt = file_io::read_with_scope(
            cwd,
            "https://example.com/a",
            true,
            None,
            None,
            None,
            1024 * 1024,
        )
        .expect("non-YouTube URL with allow_missing keeps existing missing behavior");
        assert_eq!(missing_non_yt.exists, Some(false));
    }

    // Narrow AssetService::resolve_multimodal_url wiring.
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let assets = crate::assets::AssetService::new(
        dir.path().join("threads"),
        std::sync::Arc::new(store),
        Some(dir.path().to_path_buf()),
    );
    let via_assets = assets
        .resolve_multimodal_url("https://www.youtube.com/shorts/aB3_dE-6gH9", None)
        .expect("AssetService passes through validated YouTube URL");
    assert_eq!(via_assets.route, MultimodalRouteKind::AssetReference);
    assert_eq!(
        via_assets.canonical_url,
        "https://www.youtube.com/watch?v=aB3_dE-6gH9"
    );
    let slice_via_assets = assets
        .resolve_multimodal_url(
            url,
            Some(&FileSliceOptions {
                start_line: Some(1),
                byte_offset: Some(16),
                ..Default::default()
            }),
        )
        .unwrap_err();
    assert_eq!(slice_via_assets.code(), "youtube_slice_options_unsupported");
}
