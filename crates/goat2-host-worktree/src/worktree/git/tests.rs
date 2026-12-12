use super::{Git, GitOptions, complete};
use std::path::Path;

#[tokio::test]
async fn stdout_bytes_preserve_invalid_utf8() {
    let cwd = Path::new(".");
    let out = Git::new("printf")
        .run(
            "test",
            cwd,
            &["valid\\377end"],
            GitOptions {
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    complete("test", cwd, &out).unwrap();
    assert_eq!(out.stdout_bytes, b"valid\xffend");
    assert!(out.stdout.is_empty());
    let decoded = Git::new("printf")
        .run("test", cwd, &["valid\\377end"], GitOptions::default())
        .await
        .unwrap();
    assert_eq!(decoded.stdout, "valid\u{fffd}end");
    assert!(decoded.stdout_bytes.is_empty());
}

#[tokio::test]
async fn normal_git_output_does_not_keep_a_second_byte_copy() {
    let cwd = Path::new(".");
    let out = Git::new("printf")
        .run("test", cwd, &["hello"], GitOptions::default())
        .await
        .unwrap();
    assert_eq!(out.stdout, "hello");
    assert!(out.stdout_bytes.is_empty());
}
