use super::*;

#[test]
fn lane_d_korean_preview_preserves_versions_boundaries_and_read_only_status() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let bytes = b"// \xc7\xd1\xb1\xdb \x81\x41\n";
    fs::write(dir.path().join("ko.txt"), bytes).unwrap();
    let get = |range| read(cwd, "ko.txt", false, range, None, 4096);
    let file = get(None).unwrap();
    assert_eq!(file.contents, "// 한글 갂\n");
    assert_eq!(file.version, Some(version_of(bytes)));
    assert_eq!(
        file.text_format.unwrap().encoding,
        WorkspaceTextEncoding::Unsupported
    );
    let page = |offset, length| get(Some(WorkspaceFileRange { offset, length }));
    let first = page(0, 6).unwrap();
    assert_eq!(first.contents, "// 한");
    assert_eq!(first.next_offset, Some(5));
    assert_eq!(page(5, 8).unwrap().contents, "글 갂\n");
    assert!(page(4, 4).is_err());
    // The trail byte of 0x8141 looks like ASCII if read in isolation.
    assert!(page(9, 2).is_err());
    let capped = read(cwd, "ko.txt", false, None, None, 6).unwrap();
    assert_eq!(capped.contents, "// 한");
    assert_eq!(capped.next_offset, Some(5));
    assert_eq!(capped.version, None);
    fs::write(dir.path().join("ko.txt"), "한국어").unwrap();
    assert_eq!(get(None).unwrap().contents, "한국어");
}

#[test]
fn lane_d_non_text_details_do_not_expose_bytes() {
    let err = FileFailure::BinaryFile.to_command_error();
    assert_eq!(err.reason, "binary_file");
    assert_eq!(
        err.details,
        Some(serde_json::json!({"non_text_reason":"binary_file"}))
    );
    assert_eq!(
        FileFailure::PermissionDenied.to_command_error().details,
        None
    );
}

#[test]
fn preview_refuses_unknown_encodings_and_binary_controls_but_keeps_text_whitespace() {
    let dir = tempfile::tempdir().unwrap();
    let get = |bytes: &[u8]| {
        fs::write(dir.path().join("fixture"), bytes).unwrap();
        read(
            dir.path().to_str().unwrap(),
            "fixture",
            false,
            None,
            None,
            4096,
        )
        .and_then(checked_preview)
    };
    assert_eq!(get(b"a\tb\r\n").unwrap().contents, "a\tb\r\n");
    assert_eq!(get(b"a\x02b").unwrap_err(), FileFailure::BinaryFile);
    assert_eq!(
        get(b"\xff\xfe").unwrap_err(),
        FileFailure::UnsupportedTextFormat
    );
    assert_eq!(get(b"\xc7\xd1\xb1\xdb").unwrap().contents, "한글");
    assert_eq!(get(b"\x81\x41").unwrap().contents, "갂");
}
