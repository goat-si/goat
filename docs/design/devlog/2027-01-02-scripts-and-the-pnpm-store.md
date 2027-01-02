# Scripts start without asking pnpm for its store

## Goal

A setup or project script starts at once, whatever pnpm does. Scripts, agents and people who run pnpm in the same worktree use
the same store.

## Baseline & Audit Evidence

goat2 `5ec89ce5027`, 2027-01-02. Before a script started, GOAT ran `pnpm store path` and handed the folder to the script as
`npm_config_store_dir` and `PNPM_STORE_DIR`. `10d2eeeee0f` (2026-12-02) brought the variables with a fixed folder, and
`95518e4be98` of the same day added the question. The reason in the comments was one store for the whole machine.

- Without the Vault fence, `setup_script_env_off_runtime` ran the question on an async worker
  (`crates/goat2-host-worktree/src/worktree/setup_script.rs:428`) and waited for it without a limit (`:358`). The setup run listened
  for a stop only before it (`setup_script/run.rs:167`) and did not during it (`:172`). This was read in the code.
- On a Mac with macOS 27 whose pnpm launcher keeps its files in the home folder, the question took 0.05 to 0.18 s in a normal home.
  In an empty one it first downloaded 271 to 282 MB, and a script started after 8.7 to 11.0 s. The runtime did nothing else for
  8.6 s. A stop after 1 s ended the script after 10.66 s, once it had started. After a quit of the host, pnpm ran on. This was
  observed.
- This is how the macOS job of the merge trains failed in 4 of 13 runs. #8420 repaired the test kit and left the product as it was.
- GOAT 1 hands a script no store folder (`bd37d35b333`, `packages/shared/src/projectScripts.ts:99-107`).

Agents and people in a terminal do not get the two variables. The table shows what that meant, observed on the same Mac.

| The project uses | After GOAT's setup script |
|---|---|
| pnpm 11.29.2 or 12.31.0 | No effect. They ignore both variables and read `pnpm_config_store_dir`. |
| pnpm 9.15.9 or 10.34.11 on the volume of the home folder, and the machine's own pnpm has the same major version | No effect. It is the folder that pnpm picks anyway. |
| pnpm 9.15.9 or 10.34.11, and the machine's own pnpm has another major version | The store is `store/v11/v3` or `store/v11/v10` with pnpm 11 or 12 on the machine, and `store/v10/v3` with pnpm 10 there. `pnpm add` stops with `ERR_PNPM_UNEXPECTED_STORE`. pnpm 10 also stops at `pnpm install`, with `ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY`. |
| pnpm 9.15.9 or 10.34.11 on another volume | The same errors. With pnpm 10, three packages take 70 to 71 MB in each project, because pnpm copies them. With pnpm's own choice the first project takes 65 MB with the store, and each further one 1 to 2 MB. |

Behind the Vault fence on Linux, `worktrees` is a mount of its own below a read-only cover. Linux 7.0 answers a hard link into a
read-only mount with `EROFS` and one into another mount with `EXDEV`. pnpm 9.15.9 and 10.34.11 got these answers from a stand-in in
a GOAT worktree and picked the store in the home folder, as they do without a fence. Both halves were observed. A run behind the
real fence is still missing.

## Decisions

1. Remove the question and both variables. The other way, a question with a time limit, was built and measured as well. The
   coordinator of GOAT 2 chose the removal on 2027-01-02. The errors with another major version were found afterwards and speak for
   it too.
2. This gives up the one store for the whole machine. With pnpm 9 and 10, each volume now has its own, which is pnpm's default and
   what pnpm 11 and 12 did all along.
3. `pnpm_config_store_dir` is not set in their place. It would bring the same errors to pnpm 11 and 12.
4. GOAT does not repair folders from before, because that would mean to delete a person's `node_modules`.
5. A person's own `npm_config_store_dir` still reaches the scripts. `PNPM_STORE_DIR` has no effect any more, because pnpm 9 to 12 do
   not read it and GOAT no longer turns it into the other one.
6. The line in the test kit from #8420 goes as well, because nothing asks any more.
7. `vault_fence_commands` used pnpm to show that a program agents can change runs behind the fence. A planted `node` does that now.
   GOAT looks `node` up on the `PATH` and starts it behind the fence (`crates/goat2-host-mcp-dispatch/src/mcp/environment.rs:95`).

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/setup-scripts-leave-pnpm-alone` | all of it | code `32bb729450b` and the test list `0c14254460f`, on goat2 `17b3db99982`, 2027-01-02 |
| `fix/setup-script-waits-for-pnpm` | the other way, a question with a time limit, not used | `357c6c0ed27`, 2027-01-02 |

## Verification Proofs

All at `32bb729450b` unless another commit is named, observed on 2027-01-02.

- macOS 27.0 and Ubuntu 24.04. `cargo fmt --check` and `cargo clippy --locked --all-targets -- -D warnings` for goat2-host-worktree,
  goat2-host-projects, goat2-host-testkit and goat2-host gave 0 findings, and so did clippy with `--lib` for the first two.
- macOS 27.0. `cargo test --locked -p <crate> --lib` gave 418 passed for goat2-host-worktree, 434 passed and 16 ignored for
  goat2-host-projects, and 1 passed for goat2-host-testkit. `vault_fence_commands` with the real launcher gave 3 passed.
- Ubuntu 24.04. The same command gave 414 passed for goat2-host-worktree, and 444 passed and 12 ignored for goat2-host-projects.
- Windows target on Linux. `cargo check --locked --lib --target x86_64-pc-windows-gnu` for goat2-host-worktree and
  goat2-host-projects gave 0 warnings. Before the import of `Stdio` moved to the Unix part, it gave 1.
- A stand-in for pnpm that writes down every start came first on the `PATH` on macOS. All tests of goat2-host-worktree and
  goat2-host-projects started it 0 times. With the old question put back they started it 7 times, and three tests failed, which are
  `a_setup_script_runs_behind_the_fence_with_its_output_in_order`, `a_changed_repository_script_is_refused_before_the_launcher_starts`
  and `a_script_that_is_stopped_while_the_launcher_waits_never_runs_on`.
- The first script in an empty home folder started after 11.0 s and 272 MB before, and after 18 ms and 1 MB now.
- `cargo test --locked -p goat2-host --test vault_fence_starts` on macOS 27.0 passes at `0c14254460f`. This test lists every file that
  starts a program. `setup_script.rs` was still on the list, so the first merge train with this branch (#8433) failed. At
  `21f7abcdad5` the test fails with that one finding.
- Every row of the table was tried again without GOAT's folder. `pnpm add` and `pnpm install` worked in all of them.
- Review in three rounds by one independent reviewer, by reading. The second failed on the import above. The third passed.
- NOT RUN: `vault_fence_commands` on Linux, because the machine at hand does not let the launcher make a user namespace.
- NOT RUN: pnpm behind the real Vault fence on Linux.
- NOT RUN: any test on Windows.

## Open Gaps

- A folder where a GOAT script installed before this change with pnpm 9 or 10 keeps the error of the last two rows, and now GOAT's
  own scripts get it as well. `CI=true pnpm install` or deleting `node_modules` ends it. Both were tried with both versions. The
  same can happen where a project names its own `store-dir` in `.npmrc`. GOAT's variable overrode that, and now it counts again.
- The copies in `store/v11/v3`, `store/v11/v10` and `store/v10/v3` stay on disk. `pnpm store prune` of all four versions left the
  first two. They can be deleted once the old `node_modules` are repaired or gone.
- Behind the real fence on Linux, `~/.local` and `~/.local/share` are mounts of their own too. Inferred from the code of both sides,
  an agent's pnpm 9 or 10 then picks `~/.pnpm-store` for a project elsewhere in the home folder, and a terminal picks
  `~/.local/share/pnpm/store`. This change neither causes nor repairs that. The next step is to ask `pnpm store path` behind the real
  fence in the home folder, in such a project and in a GOAT worktree.
- On Windows with `GOAT2_SANDBOX_MODE=job_env`, the setup script of a restored worktree with `stopOnSettle`
  (`crates/goat2-host-worktree-runtime/src/worktree/restore/fresh.rs:46`) no longer gets a person's own store folder. That mode passes
  on a fixed list of variables, and only GOAT's own two got through. This was read in the code.
- No test notices a question that comes back without the fence.
