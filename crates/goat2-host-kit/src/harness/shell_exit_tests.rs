use super::*;

#[track_caller]
fn all(commands: &[&str], want: ExitProof) {
    for command in commands {
        assert_eq!(exit_proof(command), want, "{command}");
    }
}

#[test]
fn a_plain_check_and_a_list_that_stops_on_failure_are_direct() {
    all(
        &[
            "cargo test -p goat2-host-kit",
            "cd crates && cargo test && cargo clippy",
            "cd crates; cargo test",
            "export A=1\nCARGO_BUILD_JOBS=2 cargo test",
            "cargo test > out.log 2>&1",
            "cargo test &> out.log",
            "set -euo pipefail; cargo build; cargo test | tail -5",
            "set -o pipefail && cargo test 2>&1 | tee log",
            "bash -o pipefail -c 'cargo test | tail'",
            "bash --norc -o pipefail -c 'cargo test | tail'",
            "timeout 60 bash -lc 'cargo test'",
            "cargo test || exit 1",
            "cargo test || { echo failed; exit 1; }",
            "cargo test || (echo failed; false)",
            "cargo test || { tail log; exit 1; }",
            "(cd crates; cargo test)",
            "cargo test > log 2>&1 || { grep -n error log | head -20; exit 1; }",
            "cargo test > log 2>&1 || (grep -n error log | head -20; exit 1)",
            "cargo test || exit $?",
            "cargo test || exit 1; cargo clippy",
            "cargo test || { echo failed; exit 1; }; cargo clippy",
            "set -e; cargo test; cargo clippy",
            "set -e\ncargo test\necho done",
            "bash -ec 'cargo test; cargo clippy'",
            "eval 'cargo test'",
            "cargo test &&\n cargo clippy",
            "echo '{}' | jq -e .",
            "cat a.json | node check.js",
            "yes | cargo test",
            "yes n | ./gradlew connectedCheck",
            "yes | ./install.sh && cargo test",
            "cargo test # || true",
            "[[ -f a || -f b ]] && cargo test",
            "x=$(git status | head -1 || true) cargo test",
            "x=\x60git log | head\x60 cargo test",
            "diff <(sort a | uniq) <(sort b)",
            "(cd crates && cargo test)",
            "((1 + 1)) && cargo test",
            "cargo test \\\n  --all",
            "cat <<'EOF' > f && cargo test\na || true | b\nEOF\n",
        ],
        ExitProof::Direct,
    );
}

#[test]
fn text_in_quotes_is_never_an_operator() {
    all(
        &[
            r#"grep -q "a || true" file"#,
            "grep -q 'a | b' file",
            r"grep -q a\|b file",
            r#"git commit -m "fix; test | \"x\" || true""#,
            r#"echo "$(a "x | y")" && cargo test"#,
        ],
        ExitProof::Direct,
    );
}

#[test]
fn a_fallback_that_always_succeeds_hides_the_check() {
    all(
        &[
            "cargo test || true",
            "cargo test||true",
            "cargo test || :",
            "cargo test || exit 0",
            "cargo test || echo failed",
            "cargo test && cargo clippy || true",
            "cargo test || true && echo ok",
            "cargo test || true; echo done",
            "cargo test || { echo failed; true; }",
            "cargo test \\\n || true",
            "bash -c 'cargo test || true'",
            "env A=1 /bin/sh -ec \"cargo test || true\"",
            "cargo test || true # really",
            "cargo test || { echo failed; exit; }",
            "cargo test || { echo failed; exit $?; }",
            "eval \"cargo test || true\"",
            "set -e; cargo test || true; echo done",
            "(cargo test || exit 1; echo ok) || echo failed",
            "cargo test || true; exit ${PIPESTATUS[0]}",
            "cargo build; rc=$?; cargo test || exit 0; exit $rc",
        ],
        ExitProof::Masked(ExitMask::AlwaysTrue),
    );
}

#[test]
fn a_pipe_without_pipefail_hides_the_check() {
    all(
        &[
            "cargo test | tail -5",
            "cargo test 2>&1 | tee log",
            "cargo test |& tail",
            "cargo test | grep FAILED | wc -l",
            "echo a | cargo test | tail",
            "yes | cargo test | tail",
            "cargo test | xargs echo",
            "git ls-files | xargs cargo test | tail",
            "git diff --exit-code | cat",
            "(cargo test) | tail",
            "cargo test | { tail; }",
            "set -o pipefail; set +o pipefail; cargo test | tail",
            "bash -lc 'cargo test | tail'",
            "cargo build && cargo test | tail -5",
            "cargo test | tail; set -o pipefail",
        ],
        ExitProof::Masked(ExitMask::Pipe),
    );
}

#[test]
fn a_status_that_may_belong_to_something_else_is_only_unproven() {
    for (command, doubt) in [
        ("cargo test; cargo clippy", ExitDoubt::Dropped),
        ("git diff --stat; cargo test", ExitDoubt::Dropped),
        ("cargo test\necho done", ExitDoubt::Dropped),
        ("(cargo test; cargo clippy)", ExitDoubt::Dropped),
        ("{ cargo test || true; cargo clippy; }", ExitDoubt::Fallback),
        ("cargo test || cargo test --offline", ExitDoubt::Fallback),
        ("rm -f x || true && cargo test", ExitDoubt::Fallback),
        // `set -e` does not see a failure that a fallback or a pipe hides.
        (
            "set -euo pipefail\ncargo test || true\ncargo clippy",
            ExitDoubt::Fallback,
        ),
        (
            "set -e\ncargo test | tail -5\ncargo clippy",
            ExitDoubt::Dropped,
        ),
        (
            "set -e; cargo test && echo ok; cargo clippy",
            ExitDoubt::Dropped,
        ),
        (
            "set -e; (cargo test; cargo clippy) && echo ok",
            ExitDoubt::Dropped,
        ),
        ("git log | head -3 && cargo test", ExitDoubt::Dropped),
        ("cargo test && { rm tmp || true; }", ExitDoubt::Fallback),
        (
            "cargo fmt --check; rc=$?; cargo test; exit $rc",
            ExitDoubt::Dropped,
        ),
        ("cargo test || rc=$?; tail log", ExitDoubt::Dropped),
        ("`cargo test || true`", ExitDoubt::Unread),
        ("$(cargo test || true)", ExitDoubt::Unread),
        ("echo passed", ExitDoubt::Unread),
        (
            "set -e; { set +e; cargo test; }; cargo clippy",
            ExitDoubt::Dropped,
        ),
        (
            "{ set -e; cargo test; cargo clippy; } && ls",
            ExitDoubt::Dropped,
        ),
        ("cargo test; { echo ok; exit 0; }; :", ExitDoubt::Dropped),
        (
            "cargo test > log; rc=$?; grep -q \"0 failed\" log && exit 0; exit $rc",
            ExitDoubt::Dropped,
        ),
        ("grep -v old list | xargs cargo test", ExitDoubt::Dropped),
        ("find . -name '*.sh' | xargs shellcheck", ExitDoubt::Dropped),
        (
            "git ls-files | grep rs | xargs rustfmt --check",
            ExitDoubt::Dropped,
        ),
        ("exit &", ExitDoubt::Unread),
        ("{ exit; } &", ExitDoubt::Unread),
        ("exit 0; cargo test", ExitDoubt::Unread),
        (
            "fail=0; cargo test || fail=1; cargo clippy || fail=1; exit $fail",
            ExitDoubt::Dropped,
        ),
        ("cargo test; rc=$?; rc=0; exit $rc", ExitDoubt::Dropped),
        ("cd a || cargo test", ExitDoubt::Fallback),
        ("set -e | cat; cargo test; cargo clippy", ExitDoubt::Dropped),
        ("out=$(cargo test 2>&1); echo \"$out\"", ExitDoubt::Unread),
        ("(cargo test || exit 1); cargo clippy", ExitDoubt::Dropped),
        (
            "make list | cargo test; exit ${PIPESTATUS[0]}",
            ExitDoubt::Dropped,
        ),
        ("((cargo test) || true; cargo clippy)", ExitDoubt::Unread),
        (
            "set -eo pipefail; { cd a; cargo test | tail && echo ok; }; :",
            ExitDoubt::Dropped,
        ),
        ("cargo test &", ExitDoubt::Background),
        ("! grep -q TODO src", ExitDoubt::Negated),
        ("if cargo test; then echo ok; fi", ExitDoubt::Unread),
        ("cargo test 'unfinished", ExitDoubt::Unread),
        ("cat <<EOF\nno end", ExitDoubt::Unread),
        ("tests pass (all 12)", ExitDoubt::Unread),
        ("", ExitDoubt::Unread),
        ("sh -c 'sh -c \"sh -c \\\"sh -c x\\\"\"'", ExitDoubt::Unread),
    ] {
        assert_eq!(exit_proof(command), ExitProof::Unproven(doubt), "{command}");
    }
}

#[test]
fn a_kept_status_is_the_checks_own() {
    all(
        &[
            "cargo test > log; rc=$?; tail log; exit $rc",
            "cargo test > log 2>&1; rc=$?; grep error log | head -5; exit $rc",
            "cargo test > log; rc=$?; (tail log | cat) && rm log; exit $rc",
            "cargo test | tee log || rc=${PIPESTATUS[0]}; exit $rc",
            "cargo test > log; rc=$?; tail log; exit \"${rc}\"",
            "cargo test | tee log; exit ${PIPESTATUS[0]}",
            "cargo test | tee log; rc=${PIPESTATUS[0]}; echo $rc; exit $rc",
            "rc=0; cargo test > log || rc=$?; tail log; exit $rc",
        ],
        ExitProof::Direct,
    );
    all(
        &[
            "cargo test | tee log; rc=$?; exit $rc",
            "cargo test | tee log; exit ${PIPESTATUS[1]}",
        ],
        ExitProof::Masked(ExitMask::Pipe),
    );
}

#[test]
fn hostile_input_of_any_shape_is_read_once() {
    // Quadratic work on these would take minutes: each is close to the size limit.
    for unit in [
        "a||{ ", "a|", "(a);", "a||(b);", "a&&", "$((", "\"$(", "<<a ", "a;", "( ", "[[ ", "\x60\\",
    ] {
        let text = unit.repeat(MAX_COMMAND_BYTES / unit.len());
        assert_ne!(exit_proof(&text), ExitProof::Direct, "{unit}");
    }
    let long = "x".repeat(MAX_COMMAND_BYTES + 1);
    assert_eq!(exit_proof(&long), ExitProof::Unproven(ExitDoubt::Unread));
}
