# Native Cursor engine (`crates/goat2-engine-cursor`)

Status: in progress (branch `goat2_cursor_native`, base `origin/goat2` `bba00f340e`). Class C3: a new
engine crate plus an opt-in host switch; the engine-helper Cursor driver stays the default.

## Research (2026-12-11)

- `apps/engine-helper/src/engines/cursor/index.ts` runs `@cursor/sdk` 1.2.0. The SDK never spawns
  `cursor-agent`: it bundles Cursor's agent runtime (agent-core, local-exec, shell-exec) as JavaScript
  plus native `rg`, `cursorsandbox` and tree-sitter bindings (`@cursor/sdk-<platform>`), and talks to
  `https://api2.cursor.sh` over ConnectRPC: `agent.v1.AgentService/Run` (bidirectional streaming,
  private protobuf), `GetUsableModels`, and `aiserver.v1.DashboardService` (`GetCurrentPeriodUsage`,
  `GetPlanInfo`, `GetHardLimit`). Checked by unpacking the published tarball
  (`npm pack @cursor/sdk@1.2.0`) and searching its `dist/esm` for service names and spawn sites.
  A clean-room port of `agent.v1` would mean reverse-engineering a private protocol: not done.
- First design (superseded): `cursor-agent -p --output-format stream-json`, one process per turn. It
  cannot steer, ask for approvals, report the context window or list models machine-readably.
- `cursor-agent acp` (also `agent acp`) runs a public Agent Client Protocol server (JSON-RPC 2.0 over
  stdio) that editors embed. Public sources: Harness Notes (ACP in Cursor Agent), Cursor forum reports
  on `cursor/ask_question` and `cursor/create_plan`, the nested `outcome` reply envelope
  (tiann/hapi#1044), an unanswered `cursor/create_plan` stalling a turn (getpaseo/paseo#3645), and
  `CURSOR_CONFIG_DIR` for the CLI config folder. The coordinator's corpus adds
  `--disable-auto-update`, `_meta.steering`, `usage_update {used,size}`, `parameterizedModelPicker` /
  `cursor/list_available_models`; these are used only when the agent advertises them and are NOT
  verified against a live CLI here.
- cursor.com's CLI pages now redirect to Grok Build docs. The installer may point `cursor-agent` and
  `agent` at the unified `grok` binary (`cursor-agent update --channel grok`), whose ACP command is
  `grok agent stdio`; the flavor refuses an agent that identifies as Grok.

## Design

- `goat2-engine-cursor` is a Cursor flavor (`flavor::Cursor`, `goat2_engine_acp::AcpFlavor`) of
  GOAT's shared ACP driver, used only through `goat2-engine-acp`'s public exports (no edits there).
  The shared driver owns the process, JSON-RPC, prompts, interrupts, resume (`session/load`),
  permission requests, usage updates and items. The flavor adds launch (`cursor-agent acp`, per-instance
  `CURSOR_CONFIG_DIR`), the Grok guard, mode policy, `cursor/ask_question` (user input request),
  `cursor/create_plan` (proposed plan, always answered), `cursor/update_todos` (todo list).
- `factory::CursorFactory` wraps `AcpEngineFactory` and adds Cursor's CLI sign-in (`auth`:
  `cursor-agent login` / `logout`) and account usage limits (`usage`: dashboard API with
  `CURSOR_API_KEY` only; a CLI login's token store is never read).
- Host switch: `GOAT2_CURSOR_NATIVE=1` registers `CursorFactory` for driver kind `cursor` in
  `crates/goat2-host-engines/src/engine/sdk.rs` (`sdk_factories_with`; `sdk_factories` keeps its
  signature); unset keeps `HelperFactory`.

## Gaps against the helper

| Helper (`@cursor/sdk`) | Native (ACP) |
|---|---|
| Live steer (`run.steer`) | Only if Cursor's ACP advertises prompt steering; otherwise interrupt and restart |
| Checkpoint context fill | `usage_update.size` when sent |
| `GetUsableModels` catalog | Session config options; `cursor/list_available_models` unverified |
| Usage via API key, browser sign-in or Keychain | API key only |
| Browser sign-in in-process | `cursor-agent login` (URL read from its output) |

## Verification

Run on `goat2_cursor_native` (Linux, lidge), 2026-12-11:

- `cargo fmt --check`: exit 0.
- `cargo clippy -p goat2-engine-cursor -p goat2-host-engines --all-targets -- -D warnings`: finished, no
  warnings.
- `cargo test -p goat2-engine-cursor`: 17 unit tests and 15 integration tests (`tests/acp.rs`, against
  the offline fixture `src/bin/fake_cursor_acp.rs`) passed, 0 failed: streaming text, reasoning and
  tools; launch argv and per-instance `CURSOR_CONFIG_DIR`; approval-required permission round trip and
  full-access auto-allow; `cursor/ask_question` answered in Cursor's envelope; `cursor/create_plan`
  answered and shown; `cursor/update_todos` as a todo list; interrupt; crash; `session/load` resume;
  Grok refusal at start and in the probe; probe ready, signed out (usage cleared) and not installed.
- `cargo test -p goat2-host-engines engine::sdk`: 5 passed (the native switch on with and without the
  helper, off unchanged).
- `python3 scripts/check-layers.py --manifests`: 50 crates, 0 violations.

NOT RUN: a live run against a signed-in `cursor-agent acp` (no Cursor CLI on the build host); the switch
stays opt-in until that is done. NOT RUN: Windows and macOS builds (CI full lane only).
