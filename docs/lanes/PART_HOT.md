# PART HOT · Split goat2-host into crates, and lane conventions

Owner decision 2026-12-03 (evening): split the goat2-host god crate as far as it pays, in one push across the fleet, then carry repo conventions for many concurrent lanes. UI lanes pause while this runs. Design: coordinator draft, measured and corrected by a Claude Fable 5.2 review (read-only, `origin/goat2` `a9bed88c6ae`), plus public best-practice research (sources at the end). Every lane reads `AGENTS.md`, `docs/lanes/PART1.md` and this file.

State: **done**. Wave 2 finished with W2-core `e152788a075`; backlog P0 'goat2-host is a god crate' closed by `c8dff9d56ef`. Each wave's landing SHAs are in the Landed column of §5; the Wave 2 lanes are in `docs/lanes/PART_HOT_W2.md`. The post-W3 stage (Wave 4: `Inner` domain sub-structs, the limits of a further host-core split, the forge-helper v1 copy and the web v1 seam) is designed in [PART_HOT_W4.md](PART_HOT_W4.md) (state: design).

## 1. Why

- `goat2-host` is about 610k lines (src 527k in 445 files, `tests/` 85k, about 4,000 tests), seven times the next crate. Any host change rebuilds and retests all of it; host merge gates took 10-20 minutes on 2026-12-03 and lanes collided in the same files.
- Last three days: 424 host commits, of which core 220, mcp 117, ws 110, api 69. Feature lanes should stop paying for that churn.

## 2. Measured shape (Fable review)

- One strongly connected component holds 42 modules. Leaves outside it: secrets, checkpoint, skills, cursor, settings, store, channels, speech, diagnostics, mcp_servers, stall, pressure, util, http_guard+auth, keep_awake.
- `api.rs` is not a bottom layer: it holds `WsHost` (70 methods, `api.rs:347`) and `McpHost` (140 methods, `api.rs:1741`), which name feature types (`api.rs:539`, `:576`, `:640`, `:650`, `:2307`, `:2566-2650`). Only the data types move down tonight.
- Feature-to-feature cycles: screen<->cua (`screen/app_port.rs` uses `cua::audit_log::AuditErrorCode`), worktree<->projects (goat_file loader), memory<->bot (notes), memory<->pen_links (`memory/dream.rs`), engine<->providers, assets<->files<->html_render, service<->config<->update.
- Few files call up into core/ws/mcp/server: cua only `desk.rs` (3,389 of 45k lines), worktree 5 files (restore, cleanup_run, wiring, remove_host, inventory; 6,829 of 19k). screen, forge, secrets, channels, assets, checkpoint, skills, engine, html_render, diagnostics, speech: none. Those "glue" files stay in the facade, so tonight needs no new traits.
- `Host` is `pub(crate) inner: Arc<Inner>` (`core/mod.rs:936`) with about 100 service handles; inherent `impl Host` blocks outside core (`grants.rs:314`, `search/wrapper.rs:355`, `control/gate.rs:635`, `projects/scripts.rs:933`, `thread_actions/mod.rs:1179`, `title.rs:56`, `:200`) cannot leave the crate.
- bot, control, thread_actions, pen_*, scheduled_tasks are part of core (bot: 9,227 of 10,498 lines use Host directly). They stay.

## 3. Target tree

Flat folders, folder name = crate name, `members = ["crates/*"]`, every internal path and external version in root `[workspace.dependencies]`. Existing 16 crates do not move. Host crates are always `goat2-host-<module>` (avoids clashes with `goat2-memory`, `goat2-control`, `goat2-sandbox`). Under 3k lines: join a neighbor, no new crate. Each crate declares its layer in `[package.metadata.goat2] layer = N`.

```text
L1 goat2-host-kit        util, stall, pressure, http_guard + auth, settings, keep_awake (about 5.2k)
L1 goat2-host-api        data types only: api/commands, envelope, memory_search, Args/enums from api.rs (about 2.5k)
L1 goat2-host-peer       ws/peer.rs protocol types and constants, OverflowTrigger, PeerRpc*, PeerDialer
L1 goat2-host-store      store/mod.rs (ThreadStore, LaneAStore)
L1 goat2-host-testkit    dev only: private_tempdir (server.rs:3467), test_self_exe
L2 goat2-host-secrets (11k), -checkpoint (8.5k), -skills (5.5k), -channels (10.8k), -speech (5.6k), -diagnostics (5.3k)
L2 goat2-host-screen     screen + cursor (26k)
L2 goat2-host-assets     assets + files + html_render (19k, one cycle)
L2 goat2-host-engines    engine + providers (19k, one cycle)
L2 goat2-host-worktree   worktree minus 5 glue files, plus projects/goat_file
L2 goat2-host-memory     memory + bot/notes (dream.rs stays in the facade)
L2 goat2-host-search, goat2-host-gateway (+ mcp_servers)
L3 goat2-host-cua (-> screen, 46k), -projects (-> worktree, assets), -forge (-> worktree, secrets, assets), -terminal (-> worktree, engines)
L6 goat2-host            facade: core, mcp, ws, cli, bot, control, thread_actions, scheduled_tasks, pen_*,
                         service, server, glue files, 3 bins, tests/ (paths goat2_host::* keep working)
Later (Wave 2, next session): L4 goat2-host-ports (WsHost, McpHost) -> L5 goat2-host-core / -ws / -mcp / -cli / -service -> L6 bin
```

Rules: a crate depends only on lower layers; same-layer dependencies are listed in `same_layer_deps`; lower layers never take a higher crate as a dev-dependency (two copies would split types and statics). Feature crates expose non-generic interfaces (`&dyn`, `Arc<dyn>`).

## 4. Slot rules (so 10+ lanes do not conflict)

1. Nobody edits `crates/goat2-host/src/lib.rs`. The shim is the module's own file: `src/cua/mod.rs` becomes `pub use goat2_host_cua::*; pub mod desk;` and glue stays at the same path. `crate::cua::...` and `goat2_host::cua::...` keep resolving.
2. Moved files keep their content. The new crate's `lib.rs` adds aliases: `pub(crate) use goat2_host_api as api; pub(crate) use goat2_host_kit::{util, stall}; pub(crate) use crate as cua;` (three-crate probe passed on rustc 1.95, edition 2024). The diff is renames plus `pub(crate)` -> `pub`, so open lanes' edits follow the rename.
3. Wave 0a pre-fills the root `Cargo.toml` and `goat2-host/Cargo.toml` with every new crate. A lane edits only its own crate's `Cargo.toml`. `Cargo.lock` conflicts: the desk takes goat2's side and runs `cargo update --workspace --offline`.
4. Unit tests that use only the moved module move with it. Tests that build a `Host` or use core/ws/mcp/server stay in the facade at the same path (the only hand work; measured: cua 10, worktree 13, projects 10, terminal 7, gateway 4, diagnostics 4 test references).
5. Claim a module in the coordinator ledger before starting. cua (53 commits in 3 days), worktree (51) and screen (39) are assigned only after checking open lanes.

## 5. Waves (one merge desk, trains of 3-5 lanes)

| Time | Wave | Lanes | Work | Gate | Landed |
| --- | --- | --- | --- | --- | --- |
| T+0-1h | 0a | 1 (Mac) | Root workspace table and lints, empty crates with layers, goat2-host deps pre-filled, kit + testkit moved, layer check, ratchet paths (`scripts/ratchets.ts` lines 617-633, 681, 785), lane-merge rule "touching goat2-host-* also tests goat2-host and parity", goat2-memory default features emptied (fixes CI ort-sys) | fmt, clippy --workspace, cargo test --workspace (Mac), Linux check, layer check | done: `1cfc19032f8` |
| T+1-3.5h | 0b + 1a | 3 + 6 | 0b: api, peer, store (independent review for api and peer). 1a on Linux cc: secrets, checkpoint, skills, channels, speech, diagnostics (need only kit, may start right after 0a) | 2 trains | done: api `d70b631b4fc`, peer `c36d2fcacdd`, store `5b43a4bb28c`; secrets `b9f6d8bd22a`, checkpoint `513b52078b8`, skills `d0e04217424`, channels `f3edaeec3c8`, speech `744bd3c00cf`, diagnostics `2eb4e04a5be` |
| T+3.5-6.5h | 1b | 8 | screen, assets (Mac), engines, worktree, memory, search, gateway (cc, lidge) | 2 trains | done: engines `82ec6da6158`, worktree `5c1e337eef4`, gateway `45c35aa65fb`; screen `85a43493ae1`, assets `8a105da82e6`, memory `43762cd2ba1` and search `33063c90ad7` landed under the 1c name |
| T+6.5-8.5h | 1c | 4 | cua (Mac), projects, forge, terminal | 1 train | done: cua `2db144b54c7`, projects `ae18972b82a`, forge `6801273f8ad`, terminal `bbbf40ac3de` |
| T+8.5-10h | close | 1 | Drop unused deps, crate READMEs, full gate (Mac + Linux + Windows check), parity, `build-dev-app.sh --with-tests` | full | no separate close lane landed; Wave 2 followed |
| next session | 2 | 13 | core, ws, mcp, cli and the ports between them (`docs/lanes/PART_HOT_W2.md`) | per lane | done: W2-core `e152788a075` was the last of 13 lanes |
| after W3 | 4 | 4 streams | `Inner` sub-structs (serial train), host-core dependency hygiene and Host-free leaves, forge-helper v1 copy, web v1 seam; ratchets first ([PART_HOT_W4.md](PART_HOT_W4.md)) | per lane | design |

- Lane gate: fmt, `cargo check --workspace --all-targets --locked`, clippy `-D warnings` on the new crate and goat2-host, the new crate's tests plus the facade tests left for that module, layer check, `git diff -M90%` rename summary, test count unchanged (`-- --list` totals equal before and after). Light review once (same reviewer for follow-ups).
- Train gate: `lane-merge --full-tests` on Mac (`RUST_TEST_THREADS=4`), Linux `cargo build -p goat2-screen-cell && cargo test -p 'goat2-host*'` (goat2-host and every goat2-host-* crate), parity.
- Behavior changes are out of scope. A lane that needs one stops and reports.
- If late, drop in this order: terminal, search, gateway, projects, forge, memory. Must land: 0a, 0b, secrets, screen, cua, engines, worktree, assets (about 170k lines).
- Not tonight: core/ws/mcp/cli/service split and host-ports (next session, design review), moving the existing 16 crates, extracting bot/control/thread_actions/pen/scheduled_tasks, single integration-test binary, AGENTS.md rewrite (separate docs lane).

## 6. Risks

- `semantic-onnx`: goat2-memory defaults it on with ort `download-binaries` (`crates/goat2-memory/Cargo.toml:15`, `:30`); Linux CI fails linking `onnxruntime`. Empty the default, let only goat2-host enable it, prefer ort `load-dynamic`. Feature crates allow only `test-support` and this pass-through feature.
- `cfg(test)` helpers used across modules (about 15: `server::test_support`, `store::open_unsynced`, `ws::test_ping`, worktree `test_hooks`, checkpoint and screen test hooks, `phones::*_for_test`, `assets::with_app_icons`): switch to `cfg(any(test, feature = "test-support"))` enabled from dev-dependencies, or move pure helpers to testkit.
- Visibility: 1,044 `pub(crate)` items; workspace lints in 0a allow `result_unit_err`, `new_without_default`, `len_without_is_empty`.
- Orphan rule: if a type and trait both end up foreign to an impl, move the impl to the type's crate.
- Paths: 17 `include_str!` with `../` (e.g. `cua/pin.rs:64`, `phones.rs:180`, `ssh/host_prepare.rs:37`) break at compile time; runtime paths (`core/instructions.rs:1061`, cua golden files) break in tests.
- Version stamps (`option_env!(GOAT2_BUILD_VERSION/COMMIT)`, `CARGO_PKG_VERSION` in `server.rs:411-417`, `cli/update_cmd.rs:324`, `mcp/environment.rs:151`) stay in the facade so low crates do not rebuild every commit.
- Bins: `main.rs` declares `mod shell_environment;`; the mock agent bin borrows `../goat2-engine-acp`. Both stay in goat2-host.
- cfg(windows) code (projects 32, files 26, screen 21, server 17, cua 14, worktree 13) is not type-checked on Mac: run `cargo check --workspace` on a Windows host each wave. macOS-heavy crates (cua, screen, assets) go to Mac lanes.

## 7. Layer check (no new tools)

`cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`: fail when a crate lacks `[package.metadata.goat2] layer`, or depends (normal, build or dev) on a higher layer, or on the same layer without listing it in `same_layer_deps`. Wire it into `pnpm check:ratchets` with two more ratchets: `crates/goat2-host/src` line count only goes down, and no crate without a layer.

## 8. Conventions to carry into the repo (docs lane, after Wave 1)

- Root `AGENTS.md` stays short; each crate gets its own `AGENTS.md` (what it owns, its test command, who calls it). Closest file wins.
- "Resist adding code to goat2-host": new behavior goes into a feature crate; the facade only wires (codex keeps the same rule for codex-core).
- `.github/CODEOWNERS`: one line per crate folder mapped to its owning lane.
- From T3 Code's AGENTS.md: product principles, a glossary, "ways to hurt yourself" (writing to the live `~/.goat2`, killing processes by name pattern, printing environments, test nodes joining the owner's mesh) and a "hit every surface" checklist (desktop, web, mobile, Pen remote, headless host, agent MCP, scheduled tasks, reverse states).
- Fleet development: worker machines (cc-01..10, Mac Studio, macbookpro2, lidge), the Dev-channel scratch mesh for multi-machine tests, the coordinator inbox for lane reports, one merge desk with trains, live/test layer separation on workers (decision D-2026-12-03-G).
- Later tooling: cargo-nextest with `rdeps()` filters for affected tests, cargo-hakari for feature unification, one integration-test binary per crate.

## Sources

- matklad, Fast Rust Builds: https://matklad.github.io/2021/09/04/fast-rust-builds.html ; Delete Cargo integration tests: https://matklad.github.io/2021/02/27/delete-cargo-integration-tests.html
- Unit of rebuild measurements: https://www.mehdi.cz/blog/the-unit-of-rebuild-when-you-split-a-rust-workspace
- uv ports crate: https://raw.githubusercontent.com/astral-sh/uv/main/crates/uv-types/src/traits.rs ; rust-analyzer architecture: https://github.com/rust-lang/rust-analyzer/blob/master/docs/book/src/contributing/architecture.md
- ort linking: https://ort.pyke.io/setup/linking ; nextest filtersets: https://nexte.st/docs/filtersets/reference ; cargo-hakari: https://docs.rs/cargo-hakari
- AGENTS.md spec: https://agents.md/ ; openai/codex AGENTS.md: https://github.com/openai/codex/blob/main/AGENTS.md

