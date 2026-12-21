# Full CI: three deterministic test failures on goat2 eab5215f0c7b

## Goal

Full CI run 50906057151 on frozen `goat2` `eab5215f0c7b` failed three tests. Each one should pass again because the cause is fixed, without weakening what the test checks.

## Findings

1. `apps/web/src/sidebar/projectSettingsMenu.test.tsx` ("opens Settings › Projects in App ..."). Observed: picking "Project settings" sets `mode: settings`, `settingsPath: /settings/projects`, `settingsSearch.projectId: proj-beta`, but `[data-settings-page="projects-git"]` is not there when `vi.waitFor`'s 1 s default runs out. That page is two lazy chunks: `apps/web/src/app/workspacePrewarm.ts` loads `SettingsRouteContent.tsx`, which loads `ProjectsGitSettingsPage.tsx`. On an idle 4-core VM the file passed (2 of 2 warm, 1 of 1 cold). With cargo building alongside it failed 2 of 2 at the same line. #6975 did not touch the settings or App files (`git show --stat cd6dfdc9f0`), so this is not an app regression.
2. `crates/goat2-host/tests/remote_thread_view.rs` `workspace_controls_apply_and_replay_on_the_owner`. Inferred from code: A's background repository-identity sync (`crates/goat2-host-core/src/core/repository_keys.rs` `persist_and_republish`, from #6948) persists `checkout: {}` for A's colliding `/tmp` card whenever it probes it. The test captured `local_before` right after `store().create`, so a probe that lands later in the test changes the card. On the VM the probe never landed (debug print: `checkout` was `None` at the snapshot and at the end, and 10 of 10 runs passed idle and under load). A simulated probe write right after the snapshot reproduced the CI diff exactly (`checkout: Object {}` only).
3. `crates/goat2-host-worktree-runtime/src/worktree/host_tests.rs` `a_resend_restores_a_removed_worktree_from_its_branch_and_runs_there`. Observed at `host_tests.rs:3641`: `left: Some("engine start failed: spawn codex: ...")`, `right: None`. #6947 (`a7ef56574f`, `crates/goat2-host-core/src/core/actor/started.rs`) puts the start-failure reason into the Retry-or-drop context on purpose. The worktree restore itself works. The assertion comes before the removal, and the rest of the test passes.

## Decisions

- Web: `beforeAll` loads both settings chunks next to `preloadWorkspaceRoutes()`. The wait then covers only the render.
- Host: the final comparison leaves out `checkout`, `repositoryKey` and `rootCommitSha`, the fields only A's own folder probe writes. `workspace`, `engine.cwd` and the rest of the card are still compared. The contract stays as it is, because `{}` means "outside a git work tree" (`crates/goat2-contracts/src/card.rs` `ThreadCard.checkout`), so `skip_serializing_if` on an empty value would drop that meaning.
- Worktree: the first hold now expects `Some("engine start failed: {SPAWN_FAILED}")`.

## Verification

Observed on `fix/fullci-web-sidebar-checkout-and-worktree-restore` `bd55c856ce` (code commit):

- Web file 5 of 5 passed under load (load average 4.8 to 6 on 4 cores). `apps/web` `pnpm run typecheck` exit 0. oxlint on the file exit 0.
- `cargo test -p goat2-host-worktree-runtime --lib removal_tests`: 41 passed, 0 failed, 1 ignored (ignored upstream).
- `cargo test -p goat2-host --test remote_thread_view workspace_controls_apply_and_replay_on_the_owner`: 1 passed, with the simulated probe and without it.
- `cargo fmt --all -- --check` exit 0. `cargo clippy --locked -p goat2-host-worktree-runtime -p goat2-host --tests -- -D warnings` exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings. `node scripts/check-ratchets.ts` exit 0.

NOT RUN: the full CI suite and the opt-in CI jobs for this branch. Builds used a machine without kache, so the dev-machine readiness check in `scripts/disk-preflight.sh` failed (disk was fine). Linking needed `LIBRARY_PATH` pointed at the installed GCC 13 `libstdc++`, set per command only.
