//! `parseDiffFilePaths` from source-control-core's `diffFileRevisions.ts` (GitLab fills missing
//! old/new sides from the present side).
pub(super) fn parse(patch: &str) -> Vec<(String, String)> {
    crate::forge::native::providers::shared::patch_paths::parse_diff_file_paths_filled(patch)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_quoted_renames_and_ignores_hunk_headers() {
        let patch = "diff --git \"a/a\\tb\" \"b/new\\nname\"\nrename from \"a\\tb\"\nrename to \"new\\nname\"\n--- \"a/a\\tb\"\n+++ \"b/new\\nname\"\n@@ -1 +1 @@\n--- a/fake\n+++ b/fake\n";
        assert_eq!(parse(patch), vec![("a\tb".into(), "new\nname".into())]);
        assert_eq!(
            parse("diff --git a/new b/new\n--- /dev/null\n+++ b/new\n"),
            vec![("new".into(), "new".into())]
        );
    }
}
