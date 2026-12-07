## Summary

Follows #4352 (provider flows), which landed as 2d0f6db8ae.

Before this PR, Settings > Skills & MCP showed two notices when scoped to another machine: "External MCP servers and their secrets are configured directly on {host}." and "Global skills folder management runs directly on {host}." The page now manages that machine's own MCP servers and global skills from the home window.

- **Wire**
  - `upsert_mcp_server`, `remove_mcp_server` and `remove_global_skill` take an optional `machine`.
  - `rescan_global_skills` with `machine` and no `threadId` now means that machine's own skills. With a `threadId` it still uses the remote panels.
  - New `host_status.remoteSkillsMcp` and mesh capability `ui_remote_settings.skills_mcp/1`.
- **Host**
  - The four frames join the closed `PeerRpcBody::UiSettings` allowlist, gated by `ManageSettings` like provider settings.
  - The deserializer refuses a rescan that names a thread or folder. Its error messages never quote the frame, because MCP env values and headers carry secrets.
  - The owning machine ties write request keys to the sending machine (salted SHA-256, as in #4352) and redacts its replies.
  - An owner without the capability gets `remote_outdated` before anything is sent. Phones keep the machine-level rescan `LocalUiOnly`.
- **Web**
  - `skillsMcpHost.ts` sends MCP writes with the selected machine.
  - `remoteGlobalSkills.ts` reads that machine's skills apart from this machine's composer skills feed. A generation counter makes sure only the newest answer is shown.
  - The two notices and their i18n keys are removed. The settings scope test fixtures moved to `settingsScope.test-utils.ts` to stay within the 1000-line limit.

Screenshot (Skills & MCP scoped to Mac B, listing Mac B's MCP server and skill):

![Skills & MCP on Mac B](https://raw.githubusercontent.com/goat-si/goat/b259ebb7d858d7f22be3a14aeb74d3e5d429c8db/remote-skills-mcp/5-skills-mcp-on-mac-b.png)

## Verification

- `cargo test -p goat2-host --test remote_provider_flows`: 7/7.
  - `remote_skills_and_mcp_change_the_owner_only`:
    - The MCP server lands only in Mac B's settings. Its secret is never echoed or written on Mac A.
    - Mac B's own skills folder is listed, and a skill is removed on Mac B.
    - A rescan that names a folder is refused, and the server is then removed on Mac B.
  - `an_owner_without_skills_and_mcp_is_refused_before_anything_is_sent`.
- Rust suites: 1401 passed, 0 failed.
  - `cargo test -p goat2-host-peer --features test-support`, `-p goat2-host-core --lib ws::remote_settings`, `-p goat2-host-core --lib control`, `-p goat2-host-ws`, `-p goat2-contracts`.
  - `-p goat2-host --test remote_provider_flows --test remote_settings --test remote_settings_mcp --test mcp_control_extended --test core_behaviour --test admission --test phone_ws`.
- Lint and format: `cargo clippy --no-deps` on the touched crates (`--all-targets -D warnings`) and `cargo fmt --all --check` are clean.
- Web:
  - `SettingsScope.pages.test.tsx` passes 11/11. Its Skills & MCP test fails on the base web code and passes after.
  - `remoteGlobalSkills.test.tsx` passes 2/2 (A → B → A, and overlapping answers).
  - `pnpm run typecheck` (apps/web): clean. `pnpm check:ratchets`: pass.
  - The wider `vitest run src/settings src/v1/seam/goat2 src/host` run, made while cargo builds were loading the machine, had timeouts in the memory, project-settings and notification perf tests. All of them except the perf test pass when rerun alone (the perf test was not rerun alone). `fakeHost.pullRequest.test.ts` also fails on origin/goat2 without this change.
- Review: Codex gpt-6.1-terra xhigh, local. APPROVE with no P0 or P1. One P2: a stale remote skills answer could overwrite a newer one. Fixed forward with a generation counter and tests.

NOT RUN: a live two-machine run against a real second Mac; Windows; the full workspace `cargo test`.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed.
- [x] Security-sensitive changes (auth, secrets, sandbox/permissions, Pen 2, workflows, release) were explicitly reviewed and preserve GOAT 2's `full-access` default unless an owner decision states otherwise.
- [x] Contributor attribution (`Co-authored-by:` with GitHub-linked email) is preserved if carrying another author's work. (n/a)

