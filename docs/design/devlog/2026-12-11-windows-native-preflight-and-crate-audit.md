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
- The test failures are fixed per root cause by two gpt-6.1-terra (high) tasks: goat2-engine-claude, and
  goat2-engine-codex + goat2-host-speech.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/c7161c0b | Windows 11 lane | ops scripts + crate audit | 70046526bd (2026-12-11, scripts only) |

## Verification Proofs
- `bash scripts/test-dev-machine-check.sh` and `bash scripts/test-disk-preflight.sh` (Git Bash 5.2) on 70046526bd:
  all passed. The same harnesses against the bba00f340e scripts: 3 and 6 failures (the new Windows cases).
- MSYS 1.0 bash 3.1, and Git Bash with HOME unset, GOAT2_OPS_FRESH=1, on 70046526bd: `dev-machine-check: ok, kache 2.5.0`
  and `disk-preflight: ok`, exit 0.
- `cargo clippy -p goat2-host-terminal -p goat2-host-worktree -p goat2-host-skills -p goat2-host-speech -p goat2-host-ports
  -p goat2-engine-codex -p goat2-engine-claude -p goat2-host-cua --all-targets --no-deps -- -D warnings`: exit 0.

## Open Gaps
- The 8 failing test targets (in progress).
- `crates/goat2-host-screen/src/direct_cdp/process.rs:140` unused_mut on Windows (sibling lane).
