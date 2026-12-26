# OmO engine protocol

## Goal

An OmO thread behaves like every other GOAT 2 thread: switching a model in one thread leaves the
person's default model alone, no question or approval leaves the agent waiting on something GOAT does
not show, the permission mode is enforced once per action, and a session starts without a hidden turn.

## Baseline & Audit Evidence

Baseline `8eca56c8b61` (`goat2`, 2026-12-26). Observed on omo 5.1.164 in `--mode rpc` with a scripted
local model and a throwaway home:

- `set_model` without a scope writes `defaultProvider`/`defaultModel` to the global settings file. With
  `scope: "session"` it does not.
- `get_protocol_info` lists `session_model_scope` and `set_permission_preset_v1`. A classic host does not
  list the `permission_preset_*` names, so a preset is tried and its refusal is read.
- The engine's permission prompt comes first, then GOAT's extension gate, both with the same
  `toolCallId`, also for calls made inside `eval`. Turning the engine's preset on alone asked twice.
- An `eval` prompt names only the tool in its title. The code is in `permissionRequest.preview`.
- One `Deny` refuses every open permission prompt of the session. A cancel refuses only its own.
- An empty `question` answer is refused and the question stays open.
- A failed extension load is only a warning, and an unknown launch flag ends the process.

## Decisions

- **Handshake.** OmO sessions send `get_protocol_info`, `set_client_info` and `set_permission_preset`
  before `get_state`. A refusal is an older host and is skipped. A lost transport fails the start.
- **Scopes.** OmO always sends `scope`, text generation included. Pi and mhc requests are unchanged.
- **One question per action.** GOAT's extension keeps deciding, so the person's own OmO allow rules
  cannot widen a GOAT mode. Its confirm names the tool call, and the driver answers it only when the
  person already approved that call's own prompt. GOAT's MCP tools are asked about by the extension,
  which shows their full arguments, while its status `goat-approval-gate` is on. In Auto the engine's
  policy decides for the engine's tools.
- **Session approvals** cover file scopes the card shows and exact shell commands, nothing else.
- **Fail closed.** Secret inputs and permanent grants are cancelled with a notice. `secret_input_v1` and
  `grant_select` are not declared. A request of an unknown kind is cancelled.
- **Presets** (lane brief): approval-required is `ask`, which also asks before file reads.
- **Fast mode** first for the priority tier, GOAT's command for every other tier or when it is refused.
- **Terminal.** `omo --session <file>` on full access only, as for Pi.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/omo-p0-engine-protocol` | lane OMO-WAVE1-A | `crates/goat2-engine-sdk` (`src/pi`, `src/capabilities*`, `tests`) | see the pull request |

## Verification Proofs

- `tests/omo_rpc.rs`, `tests/omo_dialogs.rs`, `tests/omo_extension.rs`: 28 tests, all failing on the
  baseline source and passing on the branch.
- Live, GOAT's driver with omo 5.1.164 in all four runtime modes: one card per action, the question set
  answered, no computer tool, no global settings file written.
- Live, the extension in Pi 1.12.0: tools listed and called, approvals unchanged.
- The plan audit failed once. Its findings on allow rules, session approvals, the denial race and the
  secret reply shape changed the design above.
- NOT RUN: a real provider turn, fast mode on a subscription model, a secret or grant prompt raised by a
  real extension, Linux and Windows, the workspace-wide suites.

## Open Gaps

1. An OmO version without `--omo-senpi-computer-use-disabled` refuses to start. The oldest version that has
   it was not determined.
2. Fast mode is remembered per model by the engine, so the priority tier chosen in one thread also applies
   to later OmO sessions on that model.
3. On a host without permission presets, a failed extension load leaves the session without a gate, as
   before this change.
4. Some session errors still say "Pi" for OmO ("Pi exited; the session is over"). The lane covered the
   failure and event text.
