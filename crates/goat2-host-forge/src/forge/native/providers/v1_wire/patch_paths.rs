//! Git patch paths: re-exported from [super::super::shared::patch_paths].

pub(in super::super) use super::super::shared::patch_paths::{
    DiffFilePaths, parse_diff_file_paths, quote_git_patch_path, unquote_git_patch_path,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_round_trips_git_escapes() {
        assert_eq!(quote_git_patch_path("a/plain.txt"), "a/plain.txt");
        assert_eq!(quote_git_patch_path("a/tab\there"), "\"a/tab\\there\"");
        assert_eq!(quote_git_patch_path("a/\u{1}x"), "\"a/\\001x\"");
        assert_eq!(unquote_git_patch_path("\"a/tab\\there\""), "a/tab\there");
        assert_eq!(unquote_git_patch_path("\"a/\\303\\251\""), "a/é");
        assert_eq!(unquote_git_patch_path("a/é"), "a/é");
    }

    #[test]
    fn diff_entries_name_their_files() {
        let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-diff --git a/q b/q\n+y\ndiff --git a/old b/new\nsimilarity index 100%\nrename from old\nrename to new\ndiff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n";
        let paths = parse_diff_file_paths(patch);
        assert_eq!(
            paths,
            vec![
                DiffFilePaths {
                    old_path: Some("x".into()),
                    new_path: Some("x".into())
                },
                DiffFilePaths {
                    old_path: Some("old".into()),
                    new_path: Some("new".into())
                },
                DiffFilePaths {
                    old_path: Some("gone".into()),
                    new_path: None
                },
            ]
        );
        assert_eq!(
            parse_diff_file_paths("diff --git \"a/t\\tx\" \"b/t\\tx\"\n"),
            vec![DiffFilePaths {
                old_path: Some("t\tx".into()),
                new_path: Some("t\tx".into())
            }]
        );
    }
}
