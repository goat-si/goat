//! Unit tests for the merge-proof scanner (forge/merge_proof.rs).

use super::*;
use goat2_contracts::{
    PullRequestMergeProofCategory as Category, PullRequestMergeProofSeverity as Severity,
    PullRequestMergeProofVerdict as Verdict,
};

fn file(path: &str, hunk: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n{hunk}"
    )
}

fn added(path: &str, lines: &[&str]) -> String {
    let mut hunk = format!("@@ -1,1 +1,{} @@\n context\n", lines.len() + 1);
    for line in lines {
        hunk.push('+');
        hunk.push_str(line);
        hunk.push('\n');
    }
    file(path, &hunk)
}

fn rules(report: &PullRequestMergeProof) -> Vec<&str> {
    report.findings.iter().map(|f| f.rule.as_str()).collect()
}

fn serialized(report: &PullRequestMergeProof) -> String {
    serde_json::to_string(report).unwrap()
}

#[test]
fn a_clean_change_is_clean_and_counts_what_it_scanned() {
    let patch = added("src/lib.rs", &["pub fn answer() -> u32 {", "    42", "}"]);
    let report = scan(&patch);
    assert_eq!(report.verdict, Verdict::Clean);
    assert!(report.findings.is_empty());
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.added_lines_scanned, 3);
    assert!(report.complete);
    assert!(!report.findings_truncated);
}

#[test]
fn added_conflict_markers_block_with_new_side_line_numbers() {
    let patch = added(
        "src/lib.rs",
        &[
            "<<<<<<< HEAD",
            "let a = 1;",
            "=======",
            "let a = 2;",
            ">>>>>>> topic",
        ],
    );
    let report = scan(&patch);
    assert_eq!(report.verdict, Verdict::Block);
    let markers: Vec<(Option<u32>, Severity, Category)> = report
        .findings
        .iter()
        .map(|f| (f.line, f.severity, f.category))
        .collect();
    assert_eq!(
        markers,
        vec![
            (Some(2), Severity::Block, Category::ConflictMarker),
            (Some(4), Severity::Block, Category::ConflictMarker),
            (Some(6), Severity::Block, Category::ConflictMarker),
        ]
    );
    let diff3 = added(
        "a.txt",
        &["<<<<<<< ours", "||||||| base", "=======", ">>>>>>> theirs"],
    );
    assert_eq!(scan(&diff3).findings.len(), 4);
}

#[test]
fn a_lone_separator_line_is_a_heading_underline_not_a_conflict() {
    let report = scan(&added("docs/guide.md", &["Title", "======="]));
    assert_eq!(report.verdict, Verdict::Clean, "{:?}", report.findings);
}

#[test]
fn removed_and_context_lines_are_never_flagged() {
    let hunk = "@@ -1,3 +1,1 @@\n <<<<<<< HEAD\n-console.log(\"x\");\n->>>>>>> topic\n";
    let report = scan(&file("src/app.ts", hunk));
    assert_eq!(report.verdict, Verdict::Clean, "{:?}", report.findings);
    assert_eq!(report.added_lines_scanned, 0);
}

#[test]
fn credentials_block_and_never_appear_in_the_report() {
    let secrets = [
        ("private-key", "-----BEGIN RSA PRIVATE KEY-----"),
        ("private-key", "-----BEGIN OPENSSH PRIVATE KEY-----"),
        ("cloud-access-key", "aws_key = AKIAIOSFODNN7EXAMPLQ"),
        (
            "forge-token",
            "token: ghp_0123456789abcdefghijklmnopqrstuvwxyzAB",
        ),
        ("forge-token", "GITLAB=glpat-0123456789abcdefghij"),
        (
            "forge-token",
            "pat = github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
        ),
        ("chat-token", "CHAT_BOT=xoxb-123456789012-abcdefghijkl"),
        (
            "api-secret-key",
            "client.key(\"sk-proj-0123456789abcdefghijklmnop\")",
        ),
        (
            "jwt",
            "auth = eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        ),
    ];
    for (rule, line) in secrets {
        let report = scan(&added("config/app.py", &[line]));
        assert_eq!(
            report.verdict,
            Verdict::Block,
            "{line}: {:?}",
            report.findings
        );
        assert!(
            rules(&report).contains(&rule),
            "{line}: {:?}",
            rules(&report)
        );
        let json = serialized(&report);
        let secret = line
            .split(['=', ' ', '"', '('])
            .rfind(|part| part.len() >= 16)
            .unwrap_or(line);
        if rule != "private-key" {
            assert!(!json.contains(secret), "{rule} leaked {secret} in {json}");
        }
    }
}

#[test]
fn generic_secret_assignments_warn_and_placeholders_do_not() {
    let report = scan(&added(
        "src/settings.ts",
        &["const apiKey = \"Zr8Qk2LmW9xT4vNp7Hs3\";"],
    ));
    assert!(
        rules(&report).contains(&"secret-assignment"),
        "{:?}",
        report.findings
    );
    assert!(!serialized(&report).contains("Zr8Qk2LmW9xT4vNp7Hs3"));
    for placeholder in [
        "const apiKey = \"your-api-key-goes-here\";",
        "password = \"xxxxxxxxxxxxxxxxxxxx\"",
        "token = \"${TOKEN_FROM_ENVIRONMENT}\"",
        "secret: \"<replace-with-your-secret>\"",
    ] {
        let report = scan(&added("src/settings.ts", &[placeholder]));
        assert!(
            !rules(&report).contains(&"secret-assignment"),
            "{placeholder}: {:?}",
            report.findings
        );
    }
}

#[test]
fn env_files_warn_and_their_secret_values_block() {
    let report = scan(&added(
        ".env",
        &["DEBUG=1", "DATABASE_PASSWORD=hunter2hunter2"],
    ));
    assert_eq!(report.verdict, Verdict::Block);
    assert!(rules(&report).contains(&"env-file"));
    assert!(rules(&report).contains(&"env-secret"));
    assert!(!serialized(&report).contains("hunter2hunter2"));
    let example = scan(&added(".env.example", &["DATABASE_PASSWORD="]));
    assert_eq!(example.verdict, Verdict::Clean, "{:?}", example.findings);
}

#[test]
fn debug_leftovers_warn_in_code_only() {
    let cases = [
        ("web/app.ts", "  console.log(state);", "debug-print"),
        ("web/app.ts", "  debugger;", "debugger-statement"),
        (
            "web/app.test.ts",
            "it.only(\"works\", () => {", // discipline-allow: test-unreasoned-skip scanner input for the focused-test rule
            "focused-test",
        ),
        (
            "web/app.test.ts",
            "describe.only(\"suite\", () => {", // discipline-allow: test-unreasoned-skip scanner input for the focused-test rule
            "focused-test",
        ),
        ("web/app.spec.js", "fit(\"works\", () => {", "focused-test"),
        ("src/lib.rs", "    dbg!(value);", "debug-macro"),
        (
            "src/lib.rs",
            "    eprintln!(\"DEBUG state {value:?}\");",
            "debug-print",
        ),
        ("tool/run.py", "    breakpoint()", "debugger-statement"),
        (
            "tool/run.py",
            "    import pdb; pdb.set_trace()",
            "debugger-statement",
        ),
        (
            "app/models/user.rb",
            "    binding.pry",
            "debugger-statement",
        ),
    ];
    for (path, line, rule) in cases {
        let report = scan(&added(path, &[line]));
        assert_eq!(
            report.verdict,
            Verdict::Warn,
            "{path}: {line}: {:?}",
            report.findings
        );
        assert_eq!(rules(&report), vec![rule], "{path}: {line}");
        assert_eq!(report.findings[0].category, Category::DebugArtifact);
    }
    for (path, line) in [
        ("README.md", "Call console.log(x) to see it."),
        ("docs/debugging.ts", "console.log(state);"),
        ("web/app.ts", "// console.log(state);"),
        ("web/app.ts", "logger.debug(state);"),
        ("src/lib.rs", "println!(\"ready\");"),
        ("web/split.ts", "const fit = (a, b) => a;"),
    ] {
        let report = scan(&added(path, &[line]));
        assert_eq!(
            report.verdict,
            Verdict::Clean,
            "{path}: {line}: {:?}",
            report.findings
        );
    }
}

#[test]
fn binary_and_generated_files_warn() {
    let binary = "diff --git a/assets/logo.png b/assets/logo.png\nnew file mode 100644\nindex 0000000..3333333\nBinary files /dev/null and b/assets/logo.png differ\n";
    let report = scan(binary);
    assert_eq!(rules(&report), vec!["binary-file"]);
    assert_eq!(report.findings[0].path, "assets/logo.png");
    assert_eq!(report.findings[0].line, None);

    let literal = "diff --git a/bin/tool b/bin/tool\nnew file mode 100755\nindex 0000000..4444444\nGIT binary patch\nliteral 12\nTcmZ?l\n\nliteral 0\nHcmV?d00001\n\n";
    assert_eq!(rules(&scan(literal)), vec!["binary-file"]);

    for path in [
        "target/debug/app",
        "web/node_modules/pkg/index.js",
        "web/dist/bundle.js",
        ".DS_Store",
        "assets/app.min.js",
        "out/app.js.map",
        "logs/server.log",
    ] {
        let report = scan(&added(path, &["x"]));
        assert!(
            rules(&report).contains(&"build-output"),
            "{path}: {:?}",
            report.findings
        );
        assert_eq!(report.verdict, Verdict::Warn);
    }
    let generated = scan(&added(
        "src/schema.rs",
        &[
            "// @generated by the schema tool. DO NOT EDIT.",
            "pub struct A;",
        ],
    ));
    assert_eq!(rules(&generated), vec!["generated-file"]);

    let long = "x".repeat(MAX_LINE_CHARS + 1);
    assert_eq!(
        rules(&scan(&added("web/vendor.js", &[long.as_str()]))),
        vec!["minified-line"]
    );

    let many: Vec<String> = (0..=LARGE_FILE_ADDED_LINES)
        .map(|i| format!("row {i}"))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let report = scan(&added("data/rows.csv", &many));
    assert_eq!(rules(&report), vec!["large-addition"]);
    assert_eq!(report.findings[0].line, None);
}

#[test]
fn deleting_junk_is_not_a_finding() {
    let deleted = "diff --git a/.DS_Store b/.DS_Store\ndeleted file mode 100644\nindex 5555555..0000000\nBinary files a/.DS_Store and /dev/null differ\n";
    assert_eq!(scan(deleted).verdict, Verdict::Clean);
    let deleted_text = "diff --git a/out.log b/out.log\ndeleted file mode 100644\n--- a/out.log\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n";
    assert_eq!(scan(deleted_text).verdict, Verdict::Clean);
}

#[test]
fn paths_with_spaces_renames_and_new_files_resolve_to_the_new_side() {
    let spaced = added("docs dir/my notes.ts", &["debugger;"]);
    assert_eq!(scan(&spaced).findings[0].path, "docs dir/my notes.ts");

    let renamed = "diff --git a/old.ts b/new.ts\nsimilarity index 90%\nrename from old.ts\nrename to new.ts\n--- a/old.ts\n+++ b/new.ts\n@@ -1 +1,2 @@\n keep\n+debugger;\n";
    let report = scan(renamed);
    assert_eq!(report.findings[0].path, "new.ts");
    assert_eq!(report.findings[0].line, Some(2));

    let created = "diff --git a/fresh.ts b/fresh.ts\nnew file mode 100644\nindex 0000000..6666666\n--- /dev/null\n+++ b/fresh.ts\n@@ -0,0 +1,2 @@\n+const a = 1;\n+debugger;\n";
    let report = scan(created);
    assert_eq!(report.findings[0].path, "fresh.ts");
    assert_eq!(report.findings[0].line, Some(2));
}

#[test]
fn an_added_line_that_looks_like_a_header_stays_an_added_line() {
    let hunk = "@@ -1 +1,3 @@\n keep\n+++ not a header\n+-- also content\n";
    let report = scan(&file("notes.txt", hunk));
    assert_eq!(report.added_lines_scanned, 2);
    assert_eq!(report.files_scanned, 1);
}

#[test]
fn crlf_patches_scan_like_lf_patches() {
    let lf = added("web/app.ts", &["debugger;", "<<<<<<< HEAD"]);
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(serialized(&scan(&lf)), serialized(&scan(&crlf)));
}

#[test]
fn reports_are_deterministic_and_sorted() {
    let patch = format!(
        "{}{}",
        added("z.ts", &["debugger;", "<<<<<<< HEAD"]),
        added("a.ts", &["console.log(1);", "dbg!(x);"])
    );
    let first = scan(&patch);
    assert_eq!(serialized(&first), serialized(&scan(&patch)));
    let keys: Vec<(String, Option<u32>, String)> = first
        .findings
        .iter()
        .map(|f| (f.path.clone(), f.line, f.rule.clone()))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert_eq!(first.files_scanned, 2);
}

#[test]
fn findings_are_bounded_and_marked_truncated() {
    let lines: Vec<&str> = std::iter::repeat_n("debugger;", MAX_FINDINGS + 25).collect();
    let report = scan(&added("web/app.ts", &lines));
    assert_eq!(report.findings.len(), MAX_FINDINGS);
    assert!(report.findings_truncated);
    assert_eq!(report.verdict, Verdict::Warn);
}

#[test]
fn a_patch_over_the_byte_bound_is_incomplete() {
    let line = "a".repeat(1000);
    let count = MAX_SCAN_BYTES / 1000 + 10;
    let lines: Vec<&str> = std::iter::repeat_n(line.as_str(), count).collect();
    let report = scan(&added("data/big.txt", &lines));
    assert!(!report.complete);
}

#[test]
fn excerpts_are_short_and_masked() {
    let line = format!(
        "console.log(\"{}\", \"ghp_0123456789abcdefghijklmnopqrstuvwxyzAB\");",
        "y".repeat(400)
    );
    let report = scan(&added("web/app.ts", &[line.as_str()]));
    for finding in &report.findings {
        assert!(
            finding.excerpt.chars().count() <= MAX_EXCERPT_CHARS + 1,
            "{}",
            finding.excerpt
        );
        assert!(
            !finding.excerpt.contains("ghp_0123456789"),
            "{}",
            finding.excerpt
        );
    }
}

#[test]
fn a_page_report_is_incomplete_when_the_page_is_cut_or_continues() {
    let page = |truncated: bool, next: Option<&str>| goat2_contracts::PullRequestDiffResult {
        patch: added("src/lib.rs", &["fn a() {}"]),
        truncated,
        next_cursor: next.map(str::to_owned),
        omitted_file_stats: None,
        revision: None,
        withheld_files_readable: None,
        merge_proof: None,
        patches_deferred: None,
        files: None,
        patches_cursor: None,
    };
    assert!(scan_page(&page(false, None)).complete);
    assert!(!scan_page(&page(true, None)).complete);
    assert!(!scan_page(&page(false, Some("next"))).complete);
}

#[test]
fn long_paths_are_bounded_in_every_finding_and_make_the_report_incomplete() {
    let path = format!("src/{}.ts", "p".repeat(200_000));
    let lines: Vec<&str> = std::iter::repeat_n("debugger;", 300).collect();
    let report = scan(&added(&path, &lines));
    let json = serialized(&report);
    assert!(
        json.len() < 2 * 1024 * 1024,
        "report of {} bytes",
        json.len()
    );
    assert!(!report.complete, "a cut path is not the whole change");
    assert_eq!(report.findings.len(), MAX_FINDINGS);
    for finding in &report.findings {
        assert!(finding.path.chars().count() <= MAX_PATH_CHARS + 1);
        assert!(finding.path.starts_with("src/ppp") && finding.path.ends_with("ppp.ts"));
    }
    let renamed = format!(
        "diff --git a/a.ts b/b.ts\nrename from a.ts\nrename to {path}\n--- a/a.ts\n+++ b/{path}\n@@ -1 +1,2 @@\n keep\n+debugger;\n"
    );
    let report = scan(&renamed);
    assert!(report.findings[0].path.chars().count() <= MAX_PATH_CHARS + 1);
    assert!(!report.complete);
}
