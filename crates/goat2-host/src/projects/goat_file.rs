//! `goat.json`: v1 `GoatProjectFileLoader.load` (`apps/server/src/project/GoatProjectFileLoader.ts:55-99`
//! @ 916b5ccc1b2) with v1's lenient JSON (`packages/shared/src/schemaJson.ts:159-178`: comments and trailing
//! commas allowed). Read when a thread of the project starts (PRD part5/projects.md section 2), never at
//! startup.

use std::io;
use std::path::Path;
use std::sync::LazyLock;

use goat2_contracts::{GOAT_PROJECT_FILE_NAME, GoatProjectFile};
use regex::Regex;

/// v1 LEGACY_PROJECT_FILE_NAME (`packages/contracts/src/legacyT3Names.ts:10`).
pub const LEGACY_PROJECT_FILE_NAME: &str = "t3.json";

// Match comments together with strings so URLs stay inside strings; a space keeps adjacent tokens apart.
static COMMENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"("(?:[^"\\]|\\.)*")|//[^\r\n]*|/\*[\s\S]*?\*/"#).expect("valid pattern")
});
static TRAILING_COMMAS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"("(?:[^"\\]|\\.)*")|,(\s*[}\]])"#).expect("valid pattern"));

/// v1 parseLenientJsonGetter: strip `//` and `/* */` comments and trailing commas outside strings.
pub fn strip_lenient_json(input: &str) -> String {
    let stripped = COMMENTS.replace_all(input, |c: &regex::Captures| match c.get(1) {
        Some(s) => s.as_str().to_owned(),
        None => " ".to_owned(),
    });
    TRAILING_COMMAS
        .replace_all(&stripped, |c: &regex::Captures| {
            match (c.get(1), c.get(2)) {
                (Some(s), _) => s.as_str().to_owned(),
                (None, Some(bracket)) => bracket.as_str().to_owned(),
                (None, None) => String::new(),
            }
        })
        .into_owned()
}

/// v1 parseGoatProjectFile (`packages/shared/src/goatProjectFile.ts:12-15`), with the error kept.
pub fn parse_goat_project_file(contents: &str) -> Result<GoatProjectFile, serde_json::Error> {
    serde_json::from_str(&strip_lenient_json(contents))
}

/// Read `goat.json` at the workspace root, else the legacy `t3.json`. Never fails: a missing file is
/// `None`; an unreadable or invalid one is `None` with a warning that names the file, the operation and
/// where the JSON broke, never its values (v1 schemaJson.ts:20). An invalid `goat.json` does not fall
/// back to `t3.json` (v1 GoatProjectFileLoader.test.ts "reports invalid goat.json without falling back").
pub fn load_goat_project_file(workspace_root: &Path) -> Option<GoatProjectFile> {
    let mut file_path = workspace_root.join(GOAT_PROJECT_FILE_NAME);
    let raw = match std::fs::read_to_string(&file_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            file_path = workspace_root.join(LEGACY_PROJECT_FILE_NAME);
            std::fs::read_to_string(&file_path)
        }
        other => other,
    };
    let raw = match raw {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!(
                operation = "read",
                file_path = %file_path.display(),
                error_kind = ?e.kind(),
                "failed to read the project file"
            );
            return None;
        }
    };
    match parse_goat_project_file(&raw) {
        Ok(file) => Some(file),
        Err(e) => {
            tracing::warn!(
                operation = "decode",
                file_path = %file_path.display(),
                category = ?e.classify(),
                line = e.line(),
                column = e.column(),
                "failed to decode the project file"
            );
            None
        }
    }
}
