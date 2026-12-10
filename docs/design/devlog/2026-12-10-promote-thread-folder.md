# 2026-12-10 artifact.promote: files in the calling thread's folder

## Problem (live, GOAT 2, 2026-12-10)

`artifact.promote` on a file copied into the calling thread's own folder
(`<data>/threads/<thread>/file.html`) answered `permission_denied` / `attachment_outside_boundary`:
"'file.html' is outside this thread's workspace, its thread folder and its scratch folder; copy it
there first". The refusal, the built-in artifacts guide (`goat2-host-skills` `builtin/guides.rs`) and
the MCP docs all name the thread folder as allowed.

## Root cause

`thread_root_candidates` (`crates/goat2-host-core/src/mcp/agent_attachments.rs`) gave
`agent_files::admit` (`crates/goat2-host-assets/src/assets/agent_files.rs`) only
`threads/<thread>/blobs` and `threads/<thread>/artifacts` as thread folder roots, never the thread
folder itself, so every file at its top (or in any other subfolder) fell outside every root. The same
roots serve `thread.send_attachments` and remote artifact pulls, which had the same gap.

## Fix

- New `RootKind::ThreadFolder { threads }`: held only when its real path is exactly
  `<real threads>/<its own name>`, so a thread folder that is a link (even to a sibling thread's folder)
  is dropped. This replaces the separate `blobs/` and `artifacts/` roots, whose parent check followed a
  linked thread folder; both are still reached through the thread folder with the same no-follow walk.
- The host's own state at the top of the thread folder is refused with a new
  `permission_denied` / `attachment_host_file`: `goat.jsonl` and `goat.*` segments, `card.json`,
  `assets.json`, `uploads.json`, `uploads/`, `checkpoints/`, `terminal-sessions.json`, `store.lock`
  and every dot name (temp files, markers). The names are compared lower-case with trailing dots and
  spaces dropped. On Windows the check runs again on the opened handle's real path, so a junction, short
  name or trailing dot cannot reach them by another spelling.
- Unchanged: symlink refusal, secret refusal (`.env` in the thread folder is still
  `attachment_secret_path`), sibling threads and the `threads/` folder itself stay
  `attachment_outside_boundary`.

## Verification

- RED first: `crates/goat2-host/tests/artifacts_mcp.rs`
  `promote_admits_a_file_copied_into_the_calling_threads_own_folder` failed on `97814a7b8c8` with the
  live refusal, and passes with the fix.
- Unit: `agent_files_tests.rs` `host_owned_entries_of_a_thread_folder`,
  `a_thread_folder_root_is_one_thread_and_never_its_host_state`. Its linked sibling case caught the
  first draft, which accepted any direct child of `threads/`.
- Gate (Linux, lidge, 2026-12-10, at the final head): `cargo test` goat2-host-assets `agent_files`,
  goat2-host-mcp-catalog, goat2-host-ports, goat2-host `artifacts_mcp` / `core_behaviour` (312) /
  `remote_dispatch_pen2` (120); `cargo clippy --tests -D warnings` on the touched crates;
  `cargo check --workspace --all-targets --locked`; `cargo fmt --all --check`; `pnpm check:ratchets`;
  `scripts/v1-lift.py --check`; `check-discipline.ts`; `mcp-catalog-codegen.ts` in sync.
- NOT RUN: Windows cross-lint and macOS locally (no Windows target on lidge; toolchains are owner-only).
  The PR's Fast Windows Rust check (`cargo xwin check`) compiles the touched crates.
- Review (Codex gpt-6.1-terra xhigh): C-Gate PASS (P2s fixed: catalog text, code assertion). A-Gate r1
  P1 case-folded thread folder name (fixed: exact bytes); P1 directory swap and hard links withdrawn in
  r2 (they need a process that can already write into `threads/` and could copy the file instead; no
  path-only peer can make them; uploads publish blobs by hard link). A-Gate r2 P1: the case-alias test
  panicked on case-insensitive macOS volumes (fixed: it runs only where the link can exist).
