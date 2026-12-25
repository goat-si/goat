//! Program and script content behind a document name.

use super::*;
use serde_json::json;

/// Every refused signature, with the bytes a real file of that kind starts with.
const PROGRAMS: &[(&str, &[u8])] = &[
    ("shebang", b"#!/bin/sh\necho hi\n"),
    ("elf", b"\x7fELF\x02\x01\x01\x00"),
    ("pe", b"MZ\x90\x00\x03\x00"),
    ("mach-o 32", &[0xFE, 0xED, 0xFA, 0xCE, 0, 0]),
    ("mach-o 64", &[0xFE, 0xED, 0xFA, 0xCF, 0, 0]),
    ("mach-o 32 little endian", &[0xCE, 0xFA, 0xED, 0xFE, 7, 0]),
    ("mach-o 64 little endian", &[0xCF, 0xFA, 0xED, 0xFE, 7, 0]),
    ("mach-o fat", &[0xCA, 0xFE, 0xBA, 0xBE, 0, 0]),
    ("mach-o fat 64", &[0xCA, 0xFE, 0xBA, 0xBF, 0, 0]),
    ("mach-o fat swapped", &[0xBE, 0xBA, 0xFE, 0xCA, 0, 0]),
    ("mach-o fat 64 swapped", &[0xBF, 0xBA, 0xFE, 0xCA, 0, 0]),
];

fn home() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap();
    (dir, home)
}

fn guard(path: &Path, home: &Path) -> Result<PathBuf, OpenFileDeny> {
    guard_open_file(&OpenFileRequest {
        path: path.to_str().unwrap(),
        allowed_roots: &[home.to_path_buf()],
        handler: None,
        home,
    })
}

#[test]
fn a_program_under_a_document_name_is_refused_with_its_own_reason() {
    let (_dir, home) = home();
    let file = home.join("invoice.pdf");
    for (kind, bytes) in PROGRAMS {
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(guard(&file, &home), Err(OpenFileDeny::Executable), "{kind}");
        // The route launch_app takes for a path that is neither a program nor an app bundle.
        let error = refuse_launch_path_in(file.to_str().unwrap(), None, &home).unwrap_err();
        assert_eq!(error.code, "permission_denied", "{kind}");
        assert_eq!(
            error.detail.as_deref(),
            Some("open_file_executable"),
            "{kind}"
        );
    }
}

#[test]
fn the_open_file_admission_refuses_a_program_before_it_reaches_a_handler() {
    let (_dir, home) = home();
    let file = home.join("photo.png");
    std::fs::write(&file, PROGRAMS[1].1).unwrap();
    let args = json!({ "path": file.to_str().unwrap(), "handler": "com.apple.Preview" });
    let error = admission(args.as_object().unwrap(), None).unwrap();
    assert_eq!(error.code, "permission_denied");
    assert_eq!(error.detail.as_deref(), Some("open_file_executable"));
}

#[test]
fn documents_that_only_resemble_a_program_still_open() {
    let (_dir, home) = home();
    let file = home.join("notes.txt");
    for bytes in [
        &b""[..],
        b"#",
        b"M",
        b"# heading\n",
        b" #!/bin/sh",
        b"\x7fEL",
        b"CAFEBABE",
        &[0xCA, 0xFE, 0xBA],
        b"%PDF-1.7\n",
        b"PK\x03\x04",
    ] {
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(guard(&file, &home), Ok(file.clone()), "{bytes:?}");
    }
}

/// Two bytes are the whole DOS signature, so text that starts with them is refused too.
#[test]
fn text_that_starts_with_the_dos_signature_is_refused() {
    let (_dir, home) = home();
    let file = home.join("names.txt");
    std::fs::write(&file, b"MZ is short for Mark Zbikowski\n").unwrap();
    assert_eq!(guard(&file, &home), Err(OpenFileDeny::Executable));
}

#[test]
fn a_private_key_keeps_its_own_reason() {
    let (_dir, home) = home();
    let file = home.join("notes.txt");
    let dashes = "-".repeat(5);
    std::fs::write(
        &file,
        format!("#!\n{dashes}BEGIN RSA PRIVATE KEY{dashes}\n"),
    )
    .unwrap();
    assert_eq!(guard(&file, &home), Err(OpenFileDeny::PrivateKey));
}

#[cfg(unix)]
#[test]
fn a_link_to_a_program_is_refused_and_a_real_program_still_launches() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, home) = home();
    let target = home.join("payload");
    std::fs::write(&target, PROGRAMS[1].1).unwrap();
    let link = home.join("report.pdf");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert_eq!(guard(&link, &home), Err(OpenFileDeny::Executable));
    let path = target.to_str().unwrap();
    let error = refuse_launch_path_in(path, None, &home).unwrap_err();
    assert_eq!(error.detail.as_deref(), Some("open_file_executable"));

    // launch_app starts programs: the mode bit keeps that route open.
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refuse_launch_path_in(path, None, &home).is_ok());
    // Under a document name it is a disguise, whether the name is the file's or a link's.
    let error = refuse_launch_path_in(link.to_str().unwrap(), None, &home).unwrap_err();
    assert_eq!(error.detail.as_deref(), Some("open_file_executable"));
}

#[cfg(unix)]
#[test]
fn the_mode_bit_does_not_launch_a_program_named_like_a_document() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, home) = home();
    let launch = |name: &str, bytes: &[u8]| {
        let file = home.join(name);
        std::fs::write(&file, bytes).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        refuse_launch_path_in(file.to_str().unwrap(), None, &home)
            .map_err(|error| error.detail.clone().unwrap_or_default())
    };
    for name in [
        "invoice.pdf",
        "photo.JPG",
        "notes.txt",
        "movie.mp4.",
        "page.html",
        "backup.zip",
    ] {
        for (kind, bytes) in PROGRAMS {
            assert_eq!(
                launch(name, bytes),
                Err("open_file_executable".to_owned()),
                "{name} {kind}"
            );
        }
    }
    // Real programs and scripts carry other names, and shared folders set the bit on real documents.
    for name in ["editor", "Editor.AppImage", "run.sh", "tool-1.2"] {
        assert_eq!(launch(name, PROGRAMS[1].1), Ok(()), "{name}");
    }
    assert_eq!(launch("report.pdf", b"%PDF-1.7\n"), Ok(()));
}
