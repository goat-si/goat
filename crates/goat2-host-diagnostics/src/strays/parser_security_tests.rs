use super::*;

#[test]
fn serve_base_dir_rejects_ssh_wrappers_relative_paths_and_parses_short_flags() {
    // Multi-token wrapper commands must NEVER match as host entrypoints.
    assert_eq!(
        serve_base_dir("ssh goat serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("ssh host /usr/local/bin/goat2-host serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("/usr/bin/ssh goat serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("/usr/bin/ssh host /usr/bin/goat2-host serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("/usr/bin/ssh host bin/goat serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("\"/usr/bin/ssh\" \"host\" \"dir/goat\" serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("/opt/custom/wrapper host ./goat serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("/opt/custom/wrapper FOO=1 dir/goat serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("sudo goat serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("bash -c \"goat serve --data-dir /tmp/missing\""),
        None
    );
    assert_eq!(
        serve_base_dir("goat doctor serve --data-dir /tmp/missing"),
        None
    );

    // JS runtime bypasses must NEVER match.
    assert_eq!(
        serve_base_dir("node -e 'const x = \"/tmp/goat-foo/x\";' serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir(
            "node /opt/vite/bin/vite.js /Users/alice/goat-docs serve --data-dir /tmp/missing"
        ),
        None
    );
    assert_eq!(
        serve_base_dir(
            "node /opt/app/cli.js --config /Users/alice/goat-proj/cfg.json serve --data-dir /tmp/missing"
        ),
        None
    );
    assert_eq!(
        serve_base_dir("bun run dir/goat-app serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("deno run dir/goat-app serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("node -e\"x\" /tmp/goat-foo serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir("node /bin/sh dir/goat-docs serve --data-dir /tmp/missing"),
        None
    );
    assert_eq!(
        serve_base_dir(
            "goat2-host serve --label=\"foo --data-dir /tmp/missing\" --data-dir /tmp/live"
        ),
        Some("/tmp/live".to_owned())
    );

    // Relative data-dir values must NEVER be accepted.
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir ./rel-data"),
        None
    );
    assert_eq!(serve_base_dir("goat2-host serve --data-dir rel-data"), None);
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir ../rel-data"),
        None
    );
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir ~/rel-data"),
        None
    );

    // Short flags, `--` terminator, and uppercase long flags must stop flag value parsing.
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir /tmp/live -p 8080"),
        Some("/tmp/live".to_owned())
    );
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir /tmp/live -v"),
        Some("/tmp/live".to_owned())
    );
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir /tmp/live -- extra"),
        Some("/tmp/live".to_owned())
    );
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir /tmp/live --Port 8080"),
        Some("/tmp/live".to_owned())
    );
    assert_eq!(
        serve_base_dir("goat2-host serve -- --data-dir /tmp/missing"),
        None
    );
    assert_eq!(serve_base_dir("goat2-host serve --data-dir -p 8080"), None);
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir /tmp/deleted --data-dir /tmp/live"),
        Some("/tmp/live".to_owned())
    );

    // Valid paths with spaces, quotes, and `-<alnum>/...` segments must still parse cleanly.
    assert_eq!(
        serve_base_dir(
            "goat2-host serve --data-dir /Users/alice/Project -v1/goat-home --port 3773"
        ),
        Some("/Users/alice/Project -v1/goat-home".to_owned())
    );
    assert_eq!(
        serve_base_dir("goat2-host serve --data-dir \"/tmp/my -p home\" --port 9000"),
        Some("/tmp/my -p home".to_owned())
    );
    assert_eq!(
        serve_base_dir("\"/Applications/GOAT Desktop/goat2-host\" serve --data-dir /tmp/x"),
        Some("/tmp/x".to_owned())
    );
    assert_eq!(
        serve_base_dir(
            "/Applications/GOAT 2.app/Contents/Resources/bin/goat2-host serve --wait --data-dir /tmp/my home -p 9000"
        ),
        Some("/tmp/my home".to_owned())
    );
    assert_eq!(
        serve_base_dir("node \"/tmp/goat-test/my entry.cjs\" serve --data-dir /tmp/x -p 9000"),
        Some("/tmp/x".to_owned())
    );
}
