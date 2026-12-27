use super::*;
use goat2_contracts::codegen::{render_json_schemas, render_typescript};
use std::path::Path;

fn args(names: &[&str], format: SchemaFormat) -> SchemaArgs {
    SchemaArgs {
        list: false,
        names: names.iter().map(|n| (*n).to_owned()).collect(),
        format,
    }
}

fn committed(path: String) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    std::fs::read_to_string(root).unwrap()
}

/// The generator is linked into this test only, never into goat2.
#[test]
fn the_packed_files_are_what_the_generator_renders() {
    for (packed, rendered) in [
        (unpack(SCHEMAS).unwrap(), render_json_schemas()),
        (unpack(TYPES).unwrap(), render_typescript().unwrap()),
    ] {
        assert!(!rendered.is_empty());
        let paths = |files: &BTreeMap<String, String>| files.keys().cloned().collect::<Vec<_>>();
        assert_eq!(paths(&packed), paths(&rendered));
        for (path, text) in &rendered {
            assert!(packed[path] == *text, "{path} differs");
        }
    }
}

#[test]
fn a_schema_is_the_committed_one() {
    let shown = execute_output(&args(&["PullRequestDiffArgs"], SchemaFormat::Json), false);
    assert_eq!(shown.exit_code, EXIT_OK);
    assert_eq!(
        shown.stdout.trim(),
        committed(format!("{SCHEMA_DIR}/PullRequestDiffArgs.schema.json")).trim()
    );
}

#[test]
fn all_schemas_are_listed_and_printed() {
    let list = SchemaArgs {
        list: true,
        ..args(&[], SchemaFormat::Json)
    };
    let names: Vec<String> = execute_output(&list, false)
        .stdout
        .lines()
        .map(str::to_owned)
        .collect();
    let files = std::fs::read_dir(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(SCHEMA_DIR),
    )
    .unwrap()
    .count();
    assert_eq!(names.len(), files);
    let all: Value =
        serde_json::from_str(&execute_output(&args(&[], SchemaFormat::Json), true).stdout).unwrap();
    assert_eq!(all["status"], "ok");
    assert_eq!(all["schemas"].as_object().unwrap().len(), files);
    let text = committed(format!("{SCHEMA_DIR}/ClientFrame.schema.json"));
    assert_eq!(
        all["schemas"]["ClientFrame"],
        serde_json::from_str::<Value>(&text).unwrap()
    );
}

#[test]
fn typescript_brings_the_types_a_type_uses() {
    let text = execute_output(
        &args(&["PullRequestReadArgs"], SchemaFormat::TypeScript),
        false,
    )
    .stdout;
    assert!(
        text.contains("export type PullRequestReadArgs")
            && text.contains("export type PullRequestRef "),
        "{text}"
    );
    assert!(
        !text.contains("import ") && !text.contains("ClientFrame"),
        "{text}"
    );
}

#[test]
fn an_unknown_type_is_an_error() {
    let output = execute_output(&args(&["Nope"], SchemaFormat::Json), true);
    assert!(
        output.exit_code != EXIT_OK && output.stdout.contains("unknown_type"),
        "{output:?}"
    );
}

#[test]
fn a_type_without_its_own_schema_points_to_typescript() {
    let name = ["PullRequestArtifact"];
    let output = execute_output(&args(&name, SchemaFormat::Json), false);
    assert!(
        output.exit_code != EXIT_OK && output.stderr.contains("--format typescript"),
        "{output:?}"
    );
    let output = execute_output(&args(&name, SchemaFormat::TypeScript), false);
    assert!(
        output.stdout.contains("export type PullRequestArtifact ="),
        "{output:?}"
    );
}

#[tokio::test]
async fn the_command_needs_no_data_folder() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let folder = missing.to_str().unwrap();
    let argv = [
        "--data-dir",
        folder,
        "schema",
        "PullRequestRef",
        "--format=ts",
    ]
    .map(str::to_owned);
    let output = crate::cli::run_args(argv.to_vec()).await;
    assert!(
        output.exit_code == EXIT_OK && output.stdout.contains("export type PullRequestRef"),
        "{output:?}"
    );
    assert!(!missing.exists());
}
