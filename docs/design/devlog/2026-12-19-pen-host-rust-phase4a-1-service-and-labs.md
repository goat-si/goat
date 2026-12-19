# Pen host Rust migration, Phase 4a-1: OS service install and the Labs switch

## Goal

Phase 4a of the [Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 4: dogfood, default,
removal") gives goat2-pen-rust `up` service installation behind the same choice that selects it, and a Labs setting in
Settings > System > Machines that writes the host's Pen implementation choice, with `GOAT_PEN_IMPL` still winning. This lane
(4a-1) covers both. Packaging (`GOAT2_PEN_RUST_BIN`, release workflows, installers) is lane 4a-2, after the Windows release
split lands. It is class C4 because it touches OS services, persisted host settings, wire contracts (`update_settings`, `host_status`)
and permissions.

## Baseline & Audit Evidence

Base `goat2` at `1c20312ba`.

- Before this lane `goat2-pen-rust up` without `--foreground` exited 2 (D6), and so did `--spawn-daemon` and `--supervise`
  (`crates/goat2-pen-cli/src/verbs/up.rs` at the base). `down` and `leave` took no service step.
- Go is the oracle, in `pen/internal/cli/up.go` (background start, `startDetached`, `spawnDetached`), `service.go` (modes, templates,
  launchd and systemd paths, `launchdStartError`, `startNote`), `service_task.go` (logon task, the task turn on `start.lock`,
  start request and refusal records, the supervisor and its backoff), `proc_unix.go`/`proc_windows.go` (detached child, ready pipe),
  `console_windows.go` (console and job object), `down.go`, `leave.go`, and the templates in `pen/install/`.
- The selection was `GOAT_PEN_IMPL` only, read once per process (`crates/goat2-mesh/src/pen/impl_select.rs`). The host never installs
  a Pen OS service itself, because a desktop install runs Pen as the supervisor's child and installers and people run
  `goat2-pen up`.
- The host's rust row 6 treated any installed service as Go's (`crates/goat2-host-mesh/src/pen_node_switch.rs` `rust_rule`), and the default
  path, after yielding a Rust daemon, waited for an installed service (`crates/goat2-host/src/pen_supervisor.rs` standby branch).
- The change is shaped by the ratchets `goat2-host-src-lines` (14336 of 14339 at the base), `host-core-src-lines`,
  `unlocked-spawns-and-pipes` (every spawn and pipe through `goat2_engine_api::spawn_guard`), `windows-visible-child`,
  `windows-split-paths`, `os-side-effect-apis` (OS-BACKGROUND), `react-effect-hooks` and `manual-memo-hooks`.

## Decisions

1. **One service per node home, under Go's names.** goat2-pen-rust installs the same launchd label, systemd unit and logon
   task name as Go (`si.goat.goat2.pen`, `goat2-pen.service`, `goat2-pen-<user>-<hash>`, and Dev names for Dev), from copies of
   Go's templates (`crates/goat2-pen-cli/install/`, pinned byte-equal to `pen/install/` by a test while Go's exist). Separate names
   would let a Go and a Rust service fight over `daemon.lock` on one home.
2. **Whose service it is comes from the program it starts.** A definition that starts this channel's `goat2-pen-rust` is Rust's.
   Anything else, including a program this build cannot read, is Go's (`os_service/templates.rs` `owner_of`, the host's
   `pen_node_owner.rs` `starts_rust`).
3. **The CLI's opt-in is `GOAT_PEN_IMPL=rust` (D1's switch, exact value).** `up` takes the task turn (`start.lock`, shared with
   Go) first, then, before it writes anything: a Go daemon, or a socket that does not pass the implementation check, is
   refused (exit 1). Without the opt-in it refuses to install a service (exit 2) and to replace or run beside a Go service
   (exit 1). With the opt-in it replaces a Go service, never runs beside one with `--no-service`, and starts only when
   nothing listens. A Rust service, a scratch home and `--no-service` with no service need no opt-in. `down` refuses a node
   whose installed service is Go's without writing the `down` marker, stops a Rust service, and otherwise behaves as
   before. `leave` removes only a Rust service. Whether a node has a service is decided by its folder (the channel's
   default folder under this user's home), so a `GOAT2_PEN_HOME` that names the default folder still finds the Go
   service there. The CLI cannot read the host's settings (D10), so the Labs setting is the host's switch and the variable
   is the CLI's.
4. **Detached start without new `unsafe`.** The ready pipe goes to `up --spawn-daemon` and then to `up --foreground` as their stdin, with
   `<PREFIX>READY_FD=0`, and the daemon takes its own copy of stdin to write `ready` (`up.rs` `ready_file`). Go's fd 3 or handle value
   still works through the existing path. A detached Unix child gets a process group of its own (std `process_group(0)`) instead
   of Go's new session, because std has no safe setsid and `pre_exec` is ratcheted. The group keeps a terminal's Ctrl-C and hangup away.
   The only new `unsafe` is Windows FFI in `os_service/win.rs` (FreeConsole and the kill-on-close job object, as Go).
5. **The Labs setting is `HostSettings.penImpl`** (`go` or `rust`, default `go`, not written when `go`, so an older build
   reading the file is unaffected). It is person-only, listed in `PERSON_ONLY_KEYS` with a reason, `agent_writable: false`, and
   refused from phones (`phone_policy.rs`). The host fixes its selection once at start from `GOAT_PEN_IMPL` and the setting
   (`goat2_host_mesh::pen_node::init_from_settings` once the store lock is won, before `Host::open`, so a
   `serve --wait` process that loses the lock fixes no selection). The precedence puts a set, non-empty variable first (an
   unknown value too, Go with its warning), then the setting, then Go. A changed setting applies at the next start, which the UI says.
   Processes that pass no setting (the host CLI) keep the variable-only rule.
6. **`host_status.penImpl`** (`{active, source}`, local UI only) tells the UI what runs and why (`env`, `setting`, `default`).
7. **Row 6 now asks whose service is installed.** With `rust` selected, a Go service is still the mismatch, and a Rust service is
   waited for (standby with a note), never spawned beside. On the default path, when nothing answers or a Rust daemon has
   yielded, and no `down` or `left` marker is present, a Rust launchd job or systemd unit is pointed back at the bundled
   goat2-pen through the existing `refresh_service` (the rollback), once per service and process (a failed refresh puts
   the Rust program back). The host does not rewrite a Rust Windows logon task. Diagnostics say to run `goat2-pen up`,
   which re-registers it with Go. The default path does not query Task Scheduler on every idle probe.
8. **Line budgets.** `goat2-host/src` shrinks by 10 lines (the Windows task lookup and `default_home` moved to
   `goat2-host-mesh`), and `goat2-host-core/src` shrinks by 7 (the LAN status helpers moved to `goat2-host-mesh::pen_lan`, which pays for
   the two `penImpl` lines in `update_settings`).
9. **Web.** One row in Settings > Machines > On this machine ("Labs: Rust Pen"), built from the page's `Row` and `MachineSwitch`,
   its file under `apps/web/src/settings/machines/` (none under `apps/web/src/components/`). It shows only exceptions, namely the
   variable overriding the switch, a pending restart, or Rust running. It reads the host through `useSyncExternalStore` (no new effect or
   memo hook). Copy in all nine locales.

## Verification

Red first, with commit `1ea05f0f7` (tests only) on the base.

- `cargo test --locked -p goat2-pen-cli --test up_service`: 3 failed. `up --no-service` and `up` on a scratch home exited 2
  with `pen: goat2-pen-rust installs no OS service before Phase 4; use up --foreground`, and `up --spawn-daemon` exited 2
  instead of naming the missing ready pipe.
- `cargo test --locked -p goat2-contracts --test pen_impl_setting`: 2 failed. A settings file with `penImpl: rust` read
  back without it (`left: Null, right: String("rust")`), and `update_settings` dropped `penImpl`.

Green on the code head `bb60488cd` (macOS arm64, rustc 1.95.0). This devlog commit adds only this file and removes one
stray doc-comment line (review r3, cosmetic).

- `cargo fmt --all -- --check`: exit 0.
- `cargo test --locked --no-fail-fast -p goat2-pen-cli -p goat2-mesh -p goat2-host-mesh -p goat2-contracts`: 1661 passed,
  1 failed, 1 ignored (183 test binaries). The failure was
  `control_plane::hub_ops::tests::three_voter_cluster_enforces_switch_takeover_confirmation_and_step_down`
  (`not_current_home` instead of `hub_not_online`, a Raft leadership change while the machine was loaded), a file this
  lane does not touch. It passed 5 of 5 runs alone, and `cargo test --locked -p goat2-host-mesh --lib` then passed
  352 of 352 (1 ignored). The same four-crate run on `5bb01b595` passed 1661 with 0 failed. The ignored test needs a
  built Go binary (`GOAT2_PEN_E2E_BIN`).
- New or changed tests in that run: `os_service` 31 (templates byte-equal to `pen/install/`, escaping and refusals,
  owner, opt-in table, modes, installed service per OS, launchd/systemd/task start, stop, remove, the task turn,
  refusal records, supervisor backoff on an injected clock), `tests/up_service.rs` 5 (detached start and `down`
  through the real binary, a fake Go daemon refused before any node file is written, a Go service under a scratch
  `HOME` never stopped or run beside), `tests/control.rs` 3, `impl_select` 7, `pen_impl_setting` 2, `pen_node` 39.
- `cargo clippy --locked -p goat2-pen-cli -p goat2-mesh -p goat2-host-mesh -p goat2-host-core --all-targets -- -D warnings`:
  exit 0.
- `pnpm --filter @goat2/web typecheck`: exit 0. `vitest run src/settings/machines src/settings/MachinesSettingsPage.test.tsx`:
  9 files, 64 tests passed. `pnpm --filter @goat2/client test -- src/settings.test.ts`: 275 files, 2634 tests passed.
- `node scripts/check-web-i18n.ts`: 9 languages, 11771 keys, 0 missing, 0 problems, 0 new hard-coded text.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`:
  74 crates, 0 violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `git diff --check origin/goat2 HEAD`: clean.
  `node scripts/check-ratchets.ts`: exit 0 (`goat2-host-src-lines` 14326 of 14339, `os-side-effect-apis` 0 with the new
  allowlist entry, `unlocked-spawns-and-pipes`, `windows-visible-child`, `react-effect-hooks`, `manual-memo-hooks` unchanged).
- `git diff --shortstat $(git merge-base origin/goat2 HEAD) HEAD -- crates/goat2-host-core/src`: 5 insertions, 12 deletions.
- Windows (DESKTOP-7ITA50E, rustc 1.95.0) on `5bb01b595`: `cargo clippy --locked -p goat2-pen-cli -p goat2-host-mesh -p goat2-mesh
  --all-targets -- -D warnings` exited 0, and `os_service` 31, `pen_node` 25 and `impl_select` 6 passed. Earlier rounds there found a
  `collapsible_if` and two test-only path assumptions, fixed. The Windows code changed by `bb60488cd` (the task turn's
  folder check) was not rebuilt there.
- Other affected suites on `5bb01b595`: `goat2-host-ws --lib phone_policy`, `goat2-host-ports --lib settings` passed.
  `goat2-host-mcp-dispatch --lib` had 628 passed and, 9 failed under load in suites this lane does not touch (pool brain,
  switch blockers, context screen, thread groups), and all 9 passed when rerun alone. `cargo check --locked -p goat2-host
  --tests` exited 0.

## Review

Independent C4 review, `antigravity/gemini-4-neon` (thought level xhigh), three rounds in one conversation.

- Round 1 on `a8b5ad605`: REQUEST CHANGES, 6 P1, 4 P2, 1 P3. The P1 findings were that `down` wrote the `down` marker on a Go home,
  that `up` checked before taking the task turn and treated a Go daemon's refusal as nothing running, that the host fixed
  its selection before winning the store lock (so a waiting `serve --wait` kept a stale choice), that the rollback ignored
  `down` and `left`, that the MCP settings schema and dispatch tests missed `penImpl`, and that the client listed `penImpl`
  among serialized defaults. The P2 findings covered task XML quotes and UTF-16, a rollback that could loop, a
  `GOAT2_PEN_HOME` that names the default folder, and missing tests. The P3 finding was the `daemon.log` mode. All were
  fixed in `5bb01b595`.
- Round 2 on `5bb01b595`: APPROVE, 0 P0, 0 P1, 0 P2, 2 P3 (the task turn's folder check, re-reporting a failed rollback),
  both fixed in `bb60488cd`.
- Round 3 on `bb60488cd`: APPROVE, 0 P0, 0 P1, 0 P2, 1 cosmetic P3 (a stray doc-comment line), removed in this commit.

NOT RUN: real launchd, systemd `--user` or Task Scheduler install, start, stop and removal (no test touches a real
service manager, and the paths run against a fake system and scratch homes).
NOT RUN: an installed-service `up`/`down`/`leave`/`yield` round trip on each OS (the Phase 4b gate).
NOT RUN: Linux test runs (the `--user` unit path is unit-tested only).
NOT RUN: the full workspace test suite.
NOT RUN: the 50-run load proof for the new real-binary tests (`up` waits for the daemon's `ready` itself, and no test arms
its own deadline on a child).
NOT RUN: the packaged desktop app with the Labs switch (no `goat2-pen-rust` ships before lane 4a-2).

## Open Gaps

1. Lane 4a-2: ship `goat2-pen-rust` beside `goat2-pen` (`GOAT2_PEN_RUST_BIN`, release workflows, `build-dev-app.sh`,
   server archive, `install-rust.{sh,ps1}`). Until then the Labs switch selects an executable a packaged GOAT does not
   carry, and the host says `pen impl rust requested, goat2-pen-rust not found` (D5).
2. `login` still starts no daemon in the background (`crates/goat2-pen-cli/src/verbs/login.rs`), while Go's starts one through
   `up`. `join` likewise.
3. A Rust Windows logon task is not rewritten by the host on rollback. Diagnostics ask the person to run `goat2-pen up`.
4. A changed Labs setting applies when the host process starts again. An in-process host restart keeps the selection
   it read first, and the host logs that.
5. The host CLI (`goat2`) reads `GOAT_PEN_IMPL` only, not the Labs setting.
6. Coordinator item C-1 (`scripts/mobile-paired-e2e.ts` Rust mode) is still open.
