use super::super::super::testkit;
use super::*;
use crate::forge::native::replay::{ContractFixture, Exchange};
use std::io::Write;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// The recorded core read of pull request 7, at commit [HEAD].
fn core() -> Exchange {
    ContractFixture::load("github/ci/workflow-runs.json")
        .exchanges
        .remove(0)
}

fn run(id: u64, head: &str, repository: &str) -> Value {
    json!({"id": id, "head_sha": head, "repository": {"full_name": repository}})
}

fn row(id: u64, run: u64) -> Value {
    json!({"id": id, "name": "logs", "size_in_bytes": 512, "expired": false, "created_at": "2026-12-01T00:00:00Z",
        "expires_at": null, "workflow_run": {"id": run}, "archive_download_url": "https://canary.invalid/zip"})
}

fn get(path: &str, answer: Value) -> Exchange {
    Exchange::new("GET", &format!("/repos/acme/web/actions/{path}"), 200).json(answer)
}

fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// The storage read: a signed address that must not get the token.
fn storage(body: &[u8]) -> [Exchange; 2] {
    use base64::Engine as _;
    let redirect = Exchange::new("GET", "/repos/acme/web/actions/artifacts/5/zip", 302)
        .header("location", "{{origin}}/storage/a.zip?sig=signature-canary");
    let mut file = Exchange::new("GET", "/storage/a.zip?sig=signature-canary", 200)
        .expect_absent("authorization");
    file.response.body_base64 = Some(base64::engine::general_purpose::STANDARD.encode(body));
    [redirect, file]
}

async fn read(
    query: Value,
    exchanges: Vec<Exchange>,
) -> Result<goat2_contracts::PullRequestWorkflowRuns, ForgeError> {
    let params = json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web", "number": 7, "query": query});
    let value = testkit::exchange("pr.build_artifacts", params, exchanges).await?;
    assert!(!value.to_string().contains("canary"), "{value}");
    Ok(serde_json::from_value(value).unwrap())
}

async fn open(entry: Option<&str>, archive: &[u8]) -> PullRequestArtifactView {
    let mut exchanges = vec![
        core(),
        get("artifacts/5", row(5, 12)),
        get("runs/12", run(12, HEAD, "acme/web")),
    ];
    exchanges.extend(storage(archive));
    let query = match entry {
        Some(entry) => json!({"artifactId": 5, "entry": entry}),
        None => json!({"artifactId": 5}),
    };
    *read(query, exchanges).await.unwrap().artifact.unwrap()
}

#[tokio::test]
async fn lists_the_artifacts_of_the_pull_requests_own_runs() {
    let runs = json!({"total_count": 3, "workflow_runs": [
        run(12, HEAD, "acme/web"), run(13, HEAD, "other/web"), run(14, &"b".repeat(40), "acme/web")]});
    let list = json!({"total_count": 2, "artifacts": [row(5, 12), row(6, 12)]});
    let answer = read(
        json!({}),
        vec![
            core(),
            get(&format!("runs?head_sha={HEAD}&per_page=30"), runs),
            get("runs/12/artifacts?per_page=50", list),
        ],
    )
    .await
    .unwrap();
    let artifacts = answer.artifacts.unwrap();
    assert_eq!(
        artifacts
            .iter()
            .map(|a| (a.id, a.run_id))
            .collect::<Vec<_>>(),
        [(5, 12), (6, 12)]
    );
    assert!(!answer.truncated && answer.artifact.is_none());
}

#[tokio::test]
async fn looks_into_an_archive_and_reads_one_text_file_masked() {
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    let log = format!("token {secret} here\n");
    let archive = zip(&[("logs/out.txt", &log), ("bin/data", "a\0b")]);
    let view = open(None, &archive).await;
    assert_eq!(
        view.entries
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        ["logs/out.txt", "bin/data"]
    );
    assert_eq!(
        (view.entry_count, view.truncated, view.detail),
        (2, false, None)
    );
    let text = open(Some("logs/out.txt"), &archive).await.text.unwrap();
    assert!(
        text.text.contains("here") && !text.text.contains(&secret),
        "{}",
        text.text
    );
    assert_eq!(
        open(Some("bin/data"), &archive).await.detail.as_deref(),
        Some(NOT_TEXT)
    );
    for missing in ["nope", "../logs/out.txt", "/etc/passwd"] {
        assert_eq!(
            open(Some(missing), &archive).await.detail.as_deref(),
            Some(NO_ENTRY),
            "{missing}"
        );
    }
}

#[tokio::test]
async fn an_artifact_of_another_pull_request_is_not_found() {
    for other in [
        run(12, &"b".repeat(40), "acme/web"),
        run(12, HEAD, "other/web"),
    ] {
        let answer = read(
            json!({"artifactId": 5}),
            vec![
                core(),
                get("artifacts/5", row(5, 12)),
                get("runs/12", other),
            ],
        )
        .await;
        assert_eq!(answer.unwrap_err(), ForgeError::NotFound);
    }
}

#[tokio::test]
async fn expired_and_oversized_artifacts_are_not_downloaded() {
    for (key, value, detail) in [
        ("expired", json!(true), EXPIRED),
        ("size_in_bytes", json!(ARCHIVE_BYTES + 1), TOO_LARGE),
    ] {
        let mut artifact = row(5, 12);
        artifact[key] = value;
        let exchanges = vec![
            core(),
            get("artifacts/5", artifact),
            get("runs/12", run(12, HEAD, "acme/web")),
        ];
        let view = read(json!({"artifactId": 5}), exchanges)
            .await
            .unwrap()
            .artifact
            .unwrap();
        assert_eq!(view.detail.as_deref(), Some(detail));
    }
}

#[tokio::test]
async fn a_foreign_storage_address_is_not_read() {
    let redirect = Exchange::new("GET", "/repos/acme/web/actions/artifacts/5/zip", 302)
        .header("location", "https://storage.example.invalid/canary.zip");
    let exchanges = vec![
        core(),
        get("artifacts/5", row(5, 12)),
        get("runs/12", run(12, HEAD, "acme/web")),
        redirect,
    ];
    let view = read(json!({"artifactId": 5}), exchanges)
        .await
        .unwrap()
        .artifact
        .unwrap();
    assert_eq!(view.detail.as_deref(), Some(REFUSED_HOST));
}

#[tokio::test]
async fn unsafe_and_damaged_archives_are_refused_without_their_names() {
    let good = zip(&[("a.txt", "text")]);
    let end = good.len() - 22;
    let mut many = good.clone();
    many[end + 8..end + 12].copy_from_slice(&[0xff; 4]);
    // The end record of an archive with the longest comment, and a ZIP64 locator before it.
    let mut far = zip(&[("canary.txt", "text")]);
    let far_end = far.len() - 22;
    far[far_end + 20..].copy_from_slice(&[0xff; 2]);
    far.splice(
        far_end..far_end,
        [b"PK\x06\x07".as_slice(), &[0; 16]].concat(),
    );
    far.extend([b' '; 0xffff]);
    let mut zip64 = good.clone();
    zip64.splice(end..end, [b"PK\x06\x07".as_slice(), &[0; 16]].concat());
    let bomb = zip(&[("bomb", &"0".repeat(8 * 1024 * 1024))]);
    for (archive, detail) in [
        (zip(&[("../canary.txt", "x")]), UNSAFE),
        (many, TOO_MUCH_INSIDE),
        (zip64, UNSAFE),
        (far, UNSAFE),
        (bomb, TOO_MUCH_INSIDE),
        (good[..end].to_vec(), UNSAFE),
        (Vec::new(), UNSAFE),
        (b"text".to_vec(), UNSAFE),
    ] {
        let view = open(None, &archive).await;
        assert_eq!(view.detail.as_deref(), Some(detail));
        assert!(view.entries.is_empty());
    }
}

#[tokio::test]
async fn a_long_listing_is_cut_and_says_so() {
    let names: Vec<String> = (0..600).map(|n| format!("f{n}")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "x")).collect();
    let view = open(None, &zip(&files)).await;
    assert_eq!(
        (view.entries.len(), view.entry_count, view.truncated),
        (ENTRIES, 600, true)
    );
}

#[tokio::test]
async fn a_secret_cut_by_the_text_limit_is_not_shown_in_part() {
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    // Lines of many different numbers, so the archive does not look like a bomb.
    let mut log = String::new();
    for n in 0u64.. {
        let line = format!("{:x}\n", n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        if log.len() + line.len() + 16 > TEXT_BYTES as usize {
            break;
        }
        log.push_str(&line);
    }
    log.push_str(&"-".repeat(TEXT_BYTES as usize - log.len() - 12));
    log.push(' ');
    log.push_str(&secret);
    let archive = zip(&[("out.txt", &log)]);
    let text = open(Some("out.txt"), &archive).await.text.unwrap();
    assert!(text.truncated && text.text.len() > 200 * 1024);
    assert!(!text.text.contains("ghp_"));
    assert_eq!(without_cut_end("one two thr"), "one two");
    assert_eq!(without_cut_end("onetwothr"), "");
    let one_word = "\u{e9}".repeat(CUT_TAIL);
    assert_eq!(without_cut_end(&one_word).len(), CUT_TAIL);
}
