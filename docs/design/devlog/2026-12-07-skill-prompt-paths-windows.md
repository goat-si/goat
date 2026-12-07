# Skill prompt paths use `/` on every OS (goat2-host-skills Windows tests)

## Goal

Skill guide paths in agent prompts read the same on every OS, and the two `goat2-host-skills` tests
that failed on Windows pass there.

## Baseline & Audit Evidence

- Reported by lane ART-B (2026-12-07, Windows desktop, base `a1986fd87a`):
  `compress_skill_paths_applies_home_tilde_and_shared_root_table` got `alpha\SKILL.md` where it
  expects `alpha/SKILL.md`; `materialize_capability_delta_handles_cua_browser_code_mode_and_noop_shrink`
  did not find the expected guide path. No commit touched `crates/goat2-host-skills` between that
  base and origin/goat2 `fb6fe139a9` (observed: `git log`).
- Inferred from code: `compress_path_with_home` kept native separators, while the shared-root
  table (`[r0]/{rel}`) and `read_in_full_notice` join with `/`. On Windows a path joined with
  `Path::join` therefore reached prompts as `[r0]/alpha\SKILL.md` or `...\screen-code/SKILL.md`,
  depending on how it was built, so the prompt text differed by OS and by call site.

## Decisions

- Product fix: `compress_path_with_home` (`crates/goat2-host-skills/src/skills/mod.rs`) gives `/`
  between components on Windows after dropping a verbatim `\\?\` prefix
  (`goat2_engine_api::verbatim::simplify_verbatim`). Other systems keep a backslash, which is a
  file-name character there. The tests stay as they are.
- fp preflight (`--runtime node --operation env-path`) and the landmine audit have no prompt-path
  case. The related case `explorer-forward-slash-switch` (Explorer and cmd read `/` as a switch)
  does not apply: these paths are read by agents' file tools, and they already start with `~`,
  which cmd does not expand.

## Proofs

- Linux: `cargo test -p goat2-host-skills` 53 passed; clippy `-D warnings` and fmt clean.
- The new `windows_prompt_paths_use_forward_slashes_on_every_os` drives the Windows branch on every OS.
- Windows (lane Windows desktop, review worktree, `cargo test -p goat2-host-skills`): base
  `fb6fe139a9` 46 passed, 2 failed (the two tests; the first got
  `alpha (~/.goat2/skills/alpha\\SKILL.md)`, the second missed its `Guide:` path); fix
  `e65a9da02c` 49 passed, 0 failed.

NOT RUN: `scripts/disk-preflight.sh` on the Windows desktop (it stops with `HOME: unbound variable`
in that agent's bash; free space was checked directly, 946 GB). That script crash needs its own fix.
