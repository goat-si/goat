# Native Cursor engine (`crates/goat2-engine-cursor`)

Status: in progress (branch `goat2_cursor_native`, base `origin/goat2` `bba00f340e`). Class C3: a new
engine crate plus an opt-in host switch; the engine-helper Cursor driver stays the default.

## Research (2026-12-11)

- `apps/engine-helper/src/engines/cursor/index.ts` runs `@cursor/sdk` 1.2.0. The SDK never spawns
  `cursor-agent`: it bundles Cursor's agent runtime (agent-core, local-exec, shell-exec) as JavaScript
  plus native `rg`, `cursorsandbox` and tree-sitter bindings (`@cursor/sdk-<platform>`), and talks to
  `https://api2.cursor.sh` over ConnectRPC: `agent.v1.AgentService/Run` (bidirectional streaming,
  private protobuf), `GetUsableModels`, and `aiserver.v1.DashboardService` (`GetCurrentPeriodUsage`,
  `GetPlanInfo`, `GetHardLimit`) for usage. Checked by unpacking the published tarball
  (`npm pack @cursor/sdk@1.2.0`) and searching its `dist/esm` for service names and spawn sites.
- A clean-room Rust port of `agent.v1` would mean reverse-engineering an undocumented protobuf
  protocol. Not done.
- The documented native transport is the CLI's print mode:
  `cursor-agent -p --output-format stream-json --stream-partial-output [--resume <chatId>] [--model <id>] [--force]`,
  plus `create-chat`, `--list-models`, `status`, `login` (`NO_OPEN_BROWSER=1` prints the URL),
  `logout`, `--version`. Record shapes: see `crates/goat2-engine-cursor/src/wire.rs` module docs.
- cursor.com's CLI pages now redirect to Grok Build's headless page (`grok -p --output-format
  streaming-json`, ACP via `grok agent stdio`); Grok is already driven by `goat2-engine-acp`. The
  worker reference still documents `cursor-agent` (installed as `cursor-agent` and `agent`).
- Aside's CLI is not installed on this host, so docs were read from cursor.com's `.md` endpoints.

## Design

- One `cursor-agent` process per turn (print mode ends after one prompt). The session's engine ref is
  the Cursor chat id: from `create-chat` for a new thread, the stored ref on resume; each turn passes
  `--resume <chatId>`.
- Honest capabilities (`src/capabilities.rs`, pinned against the v1 literal by a test): no live
  steering (the host steers by interrupt and restart), runtime mode may change per turn, tool output
  only with the completed call, no approvals (full access maps to `--force`; other modes run without
  it, so the CLI's own permission rules refuse what they do not allow), no snapshot reads.
- Interrupt and shutdown end the turn's process group (`goat2_engine_sdk::process::ChildProcess`).
- Host switch: `GOAT2_CURSOR_NATIVE=1` (`goat2_engine_cursor::native_enabled`) registers the native
  factory for driver kind `cursor` in `crates/goat2-host-engines/src/engine/sdk.rs`, with or without
  the engine helper; unset keeps `HelperFactory`.

## Slices and interfaces

| Slice | Files | Owner |
|---|---|---|
| Skeleton, wire parser, capabilities, switch, `args::base_launch` | `lib.rs`, `wire.rs`, `wire_tests.rs`, `capabilities.rs`, `args.rs` (base) | lead |
| A: projection | `items.rs`, `projection.rs`, `failure.rs` (+ tests) | Terra high |
| B: process, session, factory, probe, host wiring | `args.rs` (turn argv), `turn.rs`, `session.rs`, `factory.rs`, `probe.rs`, `src/bin/fake_cursor_agent.rs`, `tests/`, `goat2-host-engines` | Terra high |
| C: usage limits and sign-in | `usage.rs`, `auth.rs` (+ tests) | Terra high |

Slice A API (B calls it):

```rust
pub struct TurnContext { pub thread_id: ThreadId, pub instance_id: ProviderInstanceId, pub engine_ref: String, pub turn_id: String }
pub enum TurnEnd { Exited { exit_code: Option<i32>, stderr_tail: String }, Interrupted }
impl Projection {
    pub fn new(ctx: TurnContext) -> Self;
    pub fn apply(&mut self, event: WireEvent) -> Vec<EngineEvent>; // in order, never TurnFinished
    pub fn session_id(&self) -> Option<&str>;                        // chat id from init or result
    pub fn result(&self) -> Option<&ResultEvent>;
    pub fn finish(&mut self, end: TurnEnd) -> Vec<EngineEvent>;      // ends with exactly one TurnFinished
}
pub fn failure::classify(result: Option<&ResultEvent>, error_record: Option<&str>, exit_code: Option<i32>, stderr_tail: &str) -> Option<Failure>;
```

Slice C API (B's factory calls it):

```rust
pub async fn usage::read_usage_limits(target: &ProviderTarget, checked_at: &str, timeout: Duration) -> ProbeUsageUpdate;
impl auth::CursorAuth {
    pub fn new() -> Self;
    pub fn methods(&self, target: &ProviderTarget) -> Vec<ProviderAuthMethod>;
    pub async fn start(&self, target: &ProviderTarget, method_id: Option<String>, updates: mpsc::UnboundedSender<ProviderAuthState>) -> Result<ProviderAuthState, EngineError>;
    pub async fn cancel(&self, target: &ProviderTarget, flow_id: &str) -> Result<ProviderAuthState, EngineError>;
    pub async fn logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError>;
}
```

## Verification

Slice D partial work: projection ordinals now use a counter passed in `TurnContext`, shared by
turns of one session and independent between sessions. Session ownership and driver wiring are
still outstanding; the native engine is not ready to register.

- `scripts/disk-preflight.sh`: passed; 828 GB free, dev-machine check passed.
- `cargo fmt -p goat2-engine-cursor`: passed.
- `cargo fmt --check`: passed.
- `cargo test -p goat2-engine-cursor`: passed, 26 tests, 0 failed.
- `python3 scripts/check-layers.py --manifests`: passed, 50 crates, 0 violations.
- `cargo clippy -p goat2-engine-cursor -p goat2-host-engines --all-targets -- -D warnings`:
  interrupted, exit 130; no result.
- `cargo test -p goat2-host-engines engine::sdk`: interrupted, exit 130; no result.

NOT RUN: red-first ordinal test on the original implementation; no live `cursor-agent` run.
NOT RUN: integration, session, factory and host-switch tests until those components are built.

- `cargo fmt --check`
- `cargo clippy -p goat2-engine-cursor -p goat2-host-engines --all-targets -- -D warnings`
- `cargo test -p goat2-engine-cursor`, `cargo test -p goat2-host-engines engine::sdk`
- `pnpm check:ratchets`, `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD`
- Live run against a signed-in `cursor-agent`: NOT RUN (no `cursor-agent` on the build host); the
  switch stays opt-in until it is done.
