use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use goat2_contracts::{BlobRef, ChatAttachment, ChatAttachmentType};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, LOCATION};

use super::download::download_channel_attachment_impl;
#[cfg(unix)]
use super::fs_safety::{check_staging_dir, create_private_staging_file};
use super::*;

const PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
];

type StagedRecord = (String, String, u64, String, Vec<u8>, Option<u32>);
struct RecordingSink(Mutex<Vec<StagedRecord>>);

#[async_trait]
impl AttachmentStageSink for RecordingSink {
    async fn stage_file(
        &self,
        s: &StagedChannelFile,
    ) -> Result<ChatAttachment, ChannelAttachmentError> {
        let data =
            std::fs::read(&s.temp_path).map_err(|e| ChannelAttachmentError::Sink(e.to_string()))?;
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&s.temp_path)
                .ok()
                .map(|m| m.permissions().mode() & 0o777)
        };
        #[cfg(not(unix))]
        let mode = None;
        self.0.lock().unwrap().push((
            s.filename.clone(),
            s.mime_type.clone(),
            s.size_bytes,
            s.sha256_hex.clone(),
            data,
            mode,
        ));
        Ok(ChatAttachment {
            kind: if s.mime_type.starts_with("image/") {
                ChatAttachmentType::Image
            } else {
                ChatAttachmentType::File
            },
            id: format!("att-{}", s.external_id),
            name: s.filename.clone(),
            mime_type: s.mime_type.clone(),
            size_bytes: s.size_bytes,
            blob: Some(BlobRef {
                path: format!("blobs/{}", s.external_id),
                size_bytes: s.size_bytes,
            }),
            duration_ms: None,
            width: None,
            height: None,
        })
    }
}

#[cfg(unix)]
#[test]
fn only_a_regular_file_at_the_path_itself_opens() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("file"), "content").unwrap();
    std::os::unix::fs::symlink(at("file"), at("link")).unwrap();
    std::os::unix::fs::symlink(at("missing"), at("dangling")).unwrap();
    // Opening a pipe nobody writes to would wait forever.
    let pipe = std::ffi::CString::new(at("pipe").to_str().unwrap()).unwrap();
    // SAFETY: a valid C string, and mkfifo keeps no reference to it.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    assert!(open_channel_file(&at("file")).is_ok());
    for name in ["link", "dangling", "pipe", ".", "missing"] {
        assert!(open_channel_file(&at(name)).is_err(), "{name}");
    }
    assert!(create_private_staging_file(&at("link")).is_err());
    assert!(create_private_staging_file(&at("dangling")).is_err());
    assert!(!at("missing").exists());
}

#[cfg(unix)]
#[test]
fn a_staging_folder_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(check_staging_dir(&real).is_ok());
    assert!(check_staging_dir(&link).is_err());
}

fn make_ref(kind: &str, id: &str, url: &str, name: Option<&str>) -> ChannelAttachmentRef {
    ChannelAttachmentRef {
        channel_kind: kind.into(),
        external_id: id.into(),
        download_url: url.into(),
        filename: name.map(str::to_owned),
        declared_mime_type: None,
        declared_size_bytes: None,
    }
}

async fn spawn_server(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn cross_origin_redirect_strips_authorization_and_stages_0600_png() {
    let seen_origin = Arc::new(Mutex::new(None::<String>));
    let seen_cdn = Arc::new(Mutex::new(None::<String>));
    let c1 = seen_cdn.clone();
    let cdn_base = spawn_server(Router::new().route(
        "/cdn/pic.png",
        get(move |headers: HeaderMap| {
            *c1.lock().unwrap() = headers
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            async {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(PNG_BYTES))
                    .unwrap()
            }
        }),
    ))
    .await;
    let c2 = seen_origin.clone();
    let origin_base = spawn_server(Router::new().route(
        "/files-pri/T1-F1/pic.png",
        get(move |headers: HeaderMap| {
            *c2.lock().unwrap() = headers
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            async {
                Response::builder()
                    .status(StatusCode::FOUND)
                    .header(LOCATION, "https://files-origin.slack.com/cdn/pic.png")
                    .body(Body::empty())
                    .unwrap()
            }
        }),
    ))
    .await;

    let routes = HashMap::from([
        ("files.slack.com".into(), origin_base),
        ("files-origin.slack.com".into(), cdn_base),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let sink = RecordingSink(Mutex::default());
    let att = make_ref(
        "slack",
        "F01",
        "https://files.slack.com/files-pri/T1-F1/pic.png",
        Some("../../my..pic.png"),
    );
    let opts = ChannelDownloadOptions {
        bearer_token: Some("xoxb-test-secret"),
        max_bytes: Some(1024),
        staging_dir: Some(dir.path()),
        hop_timeout: Some(Duration::from_secs(5)),
    };

    let result = download_channel_attachment_impl(&att, &opts, &sink, Some(&routes))
        .await
        .unwrap();
    assert_eq!(
        seen_origin.lock().unwrap().as_deref(),
        Some("Bearer xoxb-test-secret")
    );
    assert_eq!(
        seen_cdn.lock().unwrap().as_deref(),
        None,
        "Authorization must be stripped cross-origin"
    );
    assert_eq!(result.mime_type, "image/png");
    assert_eq!(result.name, "my_pic.png");
    let rec = sink.0.lock().unwrap();
    assert_eq!(rec[0].4, PNG_BYTES);
    #[cfg(unix)]
    assert_eq!(rec[0].5, Some(0o600));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn rejects_excess_redirects_and_disallowed_redirect_hosts() {
    let base = spawn_server(
        Router::new()
            .route(
                "/hop/{n}",
                get(
                    |axum::extract::Path(n): axum::extract::Path<u32>| async move {
                        Response::builder()
                            .status(StatusCode::FOUND)
                            .header(LOCATION, format!("https://files.slack.com/hop/{}", n + 1))
                            .body(Body::empty())
                            .unwrap()
                    },
                ),
            )
            .route(
                "/evil",
                get(|| async {
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(LOCATION, "https://evil.example.com/pwn.png")
                        .body(Body::empty())
                        .unwrap()
                }),
            ),
    )
    .await;
    let routes = HashMap::from([("files.slack.com".into(), base)]);
    let sink = RecordingSink(Mutex::default());
    let opts = ChannelDownloadOptions::default();

    let err = download_channel_attachment_impl(
        &make_ref("slack", "L", "https://files.slack.com/hop/0", Some("a.png")),
        &opts,
        &sink,
        Some(&routes),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ChannelAttachmentError::TooManyRedirects(3)));

    let err = download_channel_attachment_impl(
        &make_ref("slack", "E", "https://files.slack.com/evil", Some("a.png")),
        &opts,
        &sink,
        Some(&routes),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ChannelAttachmentError::DisallowedRedirect(_)));
}

#[tokio::test]
async fn aborts_declared_and_streaming_oversize_and_spoofed_executables() {
    let base = spawn_server(
        Router::new()
            .route(
                "/declared-big",
                get(|| async {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "text/plain")
                        .header(CONTENT_LENGTH, "200")
                        .body(Body::from(vec![b'x'; 200]))
                        .unwrap()
                }),
            )
            .route(
                "/stream-big",
                get(|| async {
                    let s = futures_util::stream::iter([
                        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'a'; 64])),
                        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'b'; 64])),
                    ]);
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "text/plain")
                        .body(Body::from_stream(s))
                        .unwrap()
                }),
            )
            .route(
                "/spoof-html",
                get(|| async {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "image/png")
                        .body(Body::from("<html><body>phish</body></html>"))
                        .unwrap()
                }),
            )
            .route(
                "/spoof-elf",
                get(|| async {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "image/png")
                        .body(Body::from(&b"\x7fELF\x02\x01\x01\x00"[..]))
                        .unwrap()
                }),
            ),
    )
    .await;
    let routes = HashMap::from([("cdn.discordapp.com".into(), base)]);
    let dir = tempfile::tempdir().unwrap();
    let sink = RecordingSink(Mutex::default());
    let opts = ChannelDownloadOptions {
        max_bytes: Some(100),
        staging_dir: Some(dir.path()),
        ..Default::default()
    };

    for path in ["/declared-big", "/stream-big"] {
        let err = download_channel_attachment_impl(
            &make_ref(
                "discord",
                "D1",
                &format!("https://cdn.discordapp.com{path}"),
                Some("n.txt"),
            ),
            &opts,
            &sink,
            Some(&routes),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, ChannelAttachmentError::SizeExceeded { limit: 100 }),
            "{path} -> {err:?}"
        );
    }
    for path in ["/spoof-html", "/spoof-elf"] {
        let err = download_channel_attachment_impl(
            &make_ref(
                "discord",
                "S1",
                &format!("https://cdn.discordapp.com{path}"),
                Some("a.png"),
            ),
            &opts,
            &sink,
            Some(&routes),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, ChannelAttachmentError::BlockedMediaType(_)),
            "{path} -> {err:?}"
        );
    }
    for (kind, url) in [
        ("slack", "http://files.slack.com/a.png"),
        ("slack", "https://evil.com/a.png"),
        ("discord", "https://127.0.0.1/a.png"),
        ("telegram", "https://api.telegram.org/bot123/getMe"),
    ] {
        let err = download_channel_attachment_direct(
            &make_ref(kind, "X", url, Some("a.png")),
            &opts,
            &sink,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, ChannelAttachmentError::DisallowedUrl(_)),
            "{kind} {url} -> {err:?}"
        );
    }
    assert!(sink.0.lock().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn magic_byte_sniffer_and_multipart_builder() {
    for (label, bytes) in [
        ("elf", b"\x7fELF\x02\x01\x01\x00".as_slice()),
        ("pe", b"MZ\x90\x00\x03\x00\x00\x00".as_slice()),
        (
            "macho",
            &[0xcf, 0xfa, 0xed, 0xfe, 0x07, 0x00, 0x00, 0x01][..],
        ),
        ("fat", &[0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x02][..]),
        ("html", b"  <!DOCTYPE html><html></html>".as_slice()),
        (
            "svg",
            b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".as_slice(),
        ),
        ("xml-svg", b"<?xml version='1.0'?><svg/>".as_slice()),
    ] {
        assert!(
            matches!(
                sniff_and_validate_mime(bytes, "image/png", "text/plain"),
                Err(ChannelAttachmentError::BlockedMediaType(_))
            ),
            "{label}"
        );
    }
    assert_eq!(
        sniff_and_validate_mime(PNG_BYTES, "application/octet-stream", "").unwrap(),
        "image/png"
    );
    assert_eq!(
        sniff_and_validate_mime(&[0xff, 0xd8, 0xff, 0xe0], "", "").unwrap(),
        "image/jpeg"
    );
    assert_eq!(
        sniff_and_validate_mime(b"GIF89a\x01\x00", "", "").unwrap(),
        "image/gif"
    );
    assert_eq!(
        sniff_and_validate_mime(b"RIFF\x10\x00\x00\x00WEBP", "", "").unwrap(),
        "image/webp"
    );
    assert_eq!(
        sniff_and_validate_mime(b"%PDF-1.7\n", "", "").unwrap(),
        "application/pdf"
    );
    assert_eq!(
        sniff_and_validate_mime(b"OggS\x00\x02", "", "").unwrap(),
        "audio/ogg"
    );
    assert_eq!(
        sniff_and_validate_mime(b"\x00\x00\x00\x18ftypisom", "", "").unwrap(),
        "video/mp4"
    );
    assert_eq!(
        sniff_and_validate_mime(b"MZ is my initials", "text/plain", "").unwrap(),
        "text/plain"
    );

    let mp = build_multipart_form_data(
        &[MultipartField {
            name: "payload_json",
            value: r#"{"content":"hi"}"#,
        }],
        &[MultipartFile {
            field_name: "files[0]",
            filename: "a\"\r\nX-Inj: 1.png",
            content_type: "image/png\r\nX-Bad: 2",
            bytes: PNG_BYTES,
        }],
    );
    let text = String::from_utf8_lossy(&mp.bytes);
    assert!(
        mp.content_type
            .starts_with("multipart/form-data; boundary=")
    );
    assert!(text.starts_with(&format!("--{}\r\n", mp.boundary)));
    assert!(text.ends_with(&format!("--{}--\r\n", mp.boundary)));
    assert!(text.contains("name=\"files[0]\"; filename=\"a\\\"X-Inj: 1.png\"\r\n"));
    assert!(!text.contains("\r\nX-Inj:"));
    assert!(!text.contains("\r\nX-Bad:"));
}

#[tokio::test]
async fn batch_enforces_max_files_per_message() {
    let sink = RecordingSink(Mutex::default());
    let items: Vec<_> = (0..12)
        .map(|i| {
            make_ref(
                "slack",
                &format!("F{i}"),
                "http://bad.invalid/a.png",
                Some(&format!("f{i}.png")),
            )
        })
        .collect();
    let batch =
        download_channel_attachments_batch(&items, &ChannelDownloadOptions::default(), &sink).await;
    assert!(batch.attachments.is_empty());
    assert_eq!(batch.failures.len(), 12);
    assert!(batch.failures[10].reason.contains("exceeds maximum 10"));
}
