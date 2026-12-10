# Native Windows 11: ops preflight and crate audit

## Goal
`scripts/disk-preflight.sh` and `scripts/dev-machine-check.sh` run on a Windows lane machine (Git Bash and MSYS bash),
and the Windows-sensitive crates pass native Windows `cargo clippy --all-targets -D warnings` and `cargo test`.

## Baseline & Audit Evidence
Baseline `origin/goat2` bba00f340e (2026-12-11), Windows 11 lane machine, rustc 1.95.0, kache 2.5.0.

- Observed: `bash scripts/disk-preflight.sh` with HOME unset (Git Bash 5.2) -> `line 30: HOME: unbound variable`, exit 1.
- Observed: from PowerShell, `bash` resolves to MSYS 1.0 bash 3.1, which has no process substitution
  (`cannot make pipe for process substitution: Function not implemented`). Both unpatched scripts stop at
  `HOME: unbound variable` there first (dev-machine-check.sh line 94, disk-preflight.sh line 32).
- Observed: with HOME set, the `< <(cargo_config_files)` loops (dev-machine-check.sh lines 133 and 238-239 at bba00f340e)
  read no cargo config under bash 3.1, so the check reported "rustc-wrapper is 'unset'" although the user cargo
  config sets `rustc-wrapper = "kache"`. That is the reported Windows kache wrapper failure; kache itself is
  installed and healthy.
- Inferred from cargo's `home` crate: on Windows cargo's home is `%USERPROFILE%\.cargo` when CARGO_HOME is unset,
  whatever the bash HOME says (MSYS 1.0 sets its own).
- Observed: native `cargo clippy -p <8 crates> --all-targets -- -D warnings` stops in a dependency:
  `crates/goat2-host-screen/src/direct_cdp/process.rs:140` unused_mut on Windows (owned by the sibling Windows lane;
  reported to it, not changed here). With `--no-deps` the 8 crates are clean.
- Observed: native `cargo test --no-fail-fast` on the 8 crates: 8 failing targets (goat2-engine-claude host_token,
  project_mcp_trust, skill_discovery, skill_dispatch, stdin_failure; goat2-engine-codex engine, probe;
  goat2-host-speech lib). goat2-host-terminal, -worktree, -skills, -ports and -cua pass.

## Decisions
- HOME falls back to USERPROFILE (cygpath -u, else forward slashes); with neither, disk-preflight skips its marker
  steps and still checks free space.
- dev-machine-check reads cargo's home the way cargo does: CARGO_HOME, else USERPROFILE/.cargo on MINGW/MSYS/CYGWIN.
- Here-strings replace process substitution (bash 3.1 supports them).
- The test failures were fixed per root cause, by two gpt-6.1-terra (high) tasks (goat2-engine-claude; goat2-engine-codex)
  and by the lane (speech, the codex goal-control race). Each fix says whether the product or only the test was wrong:

| Failure | Product or test | Fix |
|---|---|---|
| claude skill_discovery (10) | both | fixtures assumed HOME and put unescaped Windows paths into JSON; product: `plugin_discovery` compared the canonical workspace (`\\?\C:\...` on Windows) with a lexical project path, so project-scoped plugins never matched on Windows. The project path is canonicalized on Windows (`crates/goat2-engine-claude/src/skills.rs` plugin_discovery). |
| claude project_mcp_trust glob folder | test | `*` is not a valid Windows file name character; the fixture uses `[...]`, which still exercises glob escaping. |
| claude skill_dispatch path / redaction | test | expected path mixed separators; a replay fixture held an unescaped Windows path (invalid JSON). |
| claude stdin_failure | test | the fake CLI closed stdin only on Unix. |
| claude host_token | test | the probe was a Unix shell script; Windows uses the native fake CLI. |
| codex engine structured_compact, probe workspace skills | test | the tests unwrapped HOME; they fall back to USERPROFILE. |
| codex engine direct_goal_control_pause_and_clear | test | the test never waited for its own `marker(2)` usage report, which can arrive after `GoalUpdated { goal: None }`; `finish` then saw ProviderUsage. Failed 15/15 runs alone on Windows before, 15/15 passed after. |
| speech helper round trips (4) | test | `python3` and `python` are Microsoft Store stubs (exit 9009) on Windows; the tests resolve the first of python3, `py -3`, python that runs Python 3 to its `sys.executable`. The product parser already accepts CRLF frames (serde_json treats \r as whitespace). |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/c7161c0b | Windows 11 lane | ops scripts + crate audit + test fixes | see the PR head (2026-12-11) |

## Verification Proofs
- `bash scripts/test-dev-machine-check.sh` and `bash scripts/test-disk-preflight.sh` (Git Bash 5.2) on 70046526bd:
  all passed. The same harnesses against the bba00f340e scripts: 3 and 6 failures (the new Windows cases).
- MSYS 1.0 bash 3.1, and Git Bash with HOME unset, GOAT2_OPS_FRESH=1, on 70046526bd: `dev-machine-check: ok, kache 2.5.0`
  and `disk-preflight: ok`, exit 0.
- `cargo clippy -p goat2-host-terminal -p goat2-host-worktree -p goat2-host-skills -p goat2-host-speech -p goat2-host-ports
  -p goat2-engine-codex -p goat2-engine-claude -p goat2-host-cua --all-targets --no-deps -- -D warnings`: exit 0.
- Native Windows `cargo test` on the same 8 crates with `--no-fail-fast`: before, 8 failing targets; after the fixes,
  every target passes (the goal-control race fixed last, proven with its own 15-run loop). `cargo fmt -p <8 crates> --check`: exit 0.
  Workspace-wide `cargo fmt --check` fails on Windows with OS error 206 (command line too long), so it runs per crate.
- NOT RUN: the ignored real-Claude tests (need a signed-in CLI and a paid call); a load proof for the goal-control fix
  (it removes the race instead of widening a deadline); macOS/Linux runs of the changed tests (CI covers them).

## Open Gaps
- Review round 1 (gpt-6.1-terra, high): no P0/P1. P2, fix forward: on Windows `plugin_repo_root`
  (`crates/goat2-engine-claude/src/skills.rs`) can return a verbatim root for a main checkout and a plain root for a linked
  worktree whose `.git` file holds an absolute gitdir, so the same repository compares unequal and its project plugins
  stay hidden across the two. It predates this branch (the workspace was already canonical, project paths lexical). Fix:
  canonicalize the returned roots on Windows, with a Windows test on a Git-created linked worktree and its main checkout.
- `crates/goat2-host-screen/src/direct_cdp/process.rs:140` unused_mut on Windows (sibling lane).
- `bash` from PowerShell resolves to MSYS 1.0 bash 3.1 on this machine; any other ops script using bash 4+ features
  (`<(...)`, `mapfile`, `declare -A`) fails there the same way.
