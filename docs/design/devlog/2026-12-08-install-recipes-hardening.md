# Provider install recipes: hardening (2026-12-08)

Status: built, checked and reviewed locally (Terra xhigh, one round, no P0/P1; its three P2s fixed). Base: origin/goat2 `3d7f270a1` (on top of
#4352, `2d0f6db8a`, `crates/goat2-host-engines/src/providers/install_recipes.rs`).

## Gaps closed

| Gap in #4352 | Change | Proof (red with the fix reverted, green with it) |
|---|---|---|
| An installer that exits by itself leaves anything it started running (its group was never signalled, to avoid signalling a reused group id). | The leader's exit is seen with `waitid(WNOWAIT)` (`install_recipes_group.rs`), which keeps it unreaped, so its group id stays its own: the group is KILLed on every end, then the leader is reaped. A dropped install KILLs its group too. | `a_normal_end_leaves_nothing_running`: red "the installer's leftover <pid> still runs after it succeeded". |
| Two npm installs (codex, grok, pi, omo) can write one global prefix at once. | npm recipes take turns on one semaphore per host; a waiting one says "Waiting for another install to finish." and can be cancelled before it starts. Vendor installers do not wait. | `npm_installs_take_turns_and_a_waiting_one_can_be_cancelled`: red when the semaphore has 8 permits (the second install skips the queue). |
| A repair installs into npm's default prefix or `~/.local`, so a broken npm-installed copy elsewhere stays first on PATH. | When the latest check found the CLI and its real path is `<prefix>/lib/node_modules/<package>/...` with that package's `package.json` (GOAT 1 `maintenanceResolver.ts` `resolveNpmGlobalPrefix`), npm installs with `--prefix <prefix>`. The prefix is the script's second argument, never part of its text. Anything unproven runs the usual install. | `a_repair_targets_only_a_proven_npm_global_install`; `npm_repairs_into_the_given_prefix_and_installs_as_before_without_one` (a prefix with a quote, `;` and `$(x)` arrives as one argument): red when the script ignores `$2`. |
| A cancel after the end falls through to the driver and errors. | The last 16 ended installs are kept; `install_cancel` answers with the end state. | `a_finished_install_answers_how_it_ended`. |
| Pi installed `@mariozechner/pi-coding-agent`. | `@earendil-works/pi-coding-agent`. Evidence: `npm view` on 2026-12-08 says `@mariozechner/pi-coding-agent` is deprecated ("please use @earendil-works/pi-coding-agent instead going forward", last 0.73.1); `@earendil-works/pi-coding-agent` is 1.8.0; GOAT 1 `packages/provider-pi/src/server/profile.ts:21` and GOAT 2's Pi extension use it. | `pi_installs_the_maintained_package`. The fleet updater (`runtime_install.rs`, `fleet_latest.rs`) follows; an install of the deprecated package is refused with the `npm uninstall -g` step, since both install a `pi` command: `pi_updates_in_its_maintained_package_and_names_the_deprecated_one`. |

## Checks (Linux, head before bundling)

`cargo test -p goat2-host-engines` (126), `-p goat2-host-core --lib remote_settings` (5), `-p goat2-host --test remote_provider_flows --test remote_settings` (5 + 13), `-p goat2-host-service --lib` (445); workspace clippy `-D warnings`, fmt, ratchets, discipline, check-layers `--manifests`: clean. Flake proof: the install_recipes tests 50 times under full CPU load (`RUST_TEST_THREADS=4`, a busy loop per core), 0 failures.

## Not changed here

- Windows, and the bun/pnpm/yarn/volta/Homebrew/native updaters of GOAT 1.

NOT RUN: macOS (`waitid` with `WNOWAIT` is POSIX and in macOS's libc, untested there); Windows; a real install from the npm registry.
