# One control registry, typed plans and the five control paths (UCP PR-4)

## Goal

Agents change GOAT itself through one small set of tools, and one list decides what they may change and how risky it is. Before this, who may write a setting was kept by hand in three Rust arrays, two Rust text tables and one TypeScript object, and they had drifted.

## Baseline & Audit Evidence

Baseline `531bb3e7db` (2026-12-28).

- `AGENT_WRITABLE_KEYS`, `PERSON_ONLY_KEYS` and `ALL_KNOWN_KEYS` in `crates/goat2-host-ports/src/control/settings.rs`.
- `packages/contracts/src/agentSurface/settingsAccess.ts` said `agent` for `automaticServerUpdates` and `pullRequestWatchPolicy`. Rust said person only.
- `environment.settings_update` refuses a person's setting with an error, so an agent could not show the person what it wanted to change.

## Decisions

1. `crates/goat2-contracts/src/control_registry.rs` lists every `HostSettings` field and the main control actions (by `ClientFrame` type). The three arrays are deleted. The host's checks read the registry. The two text tables stay and a test compares them with it.
2. The JSON schema of `HostSettings` names every field, those left out at their defaults too, so a new field fails `every_host_setting_is_classified` until it is listed.
3. TypeScript is compared through `goat2SettingsAccess.json`, written from the registry by a Rust test and read by `settingsAccess.test.ts`. A setting owned by a dedicated path counts with the person's settings.
4. Risk is R0 routine, R1 person, R2 sensitive, R3 destructive, R4 trust. Settings agents already write are R0. `computerUseEnabled` is R2 when turned on (#4146). `finalConfirm` is the only person's setting with a routine direction: on is R0, off is R2.
5. A plan cannot be decoded with a wrong schema, 0 or more than 64 steps, more than 4 in parallel, an unknown field, or a value the setting does not take. R4 actions cannot be written in a plan at all.
6. `control.run` runs a plan only when every step is R0, behind the same `settings.write` approval as `environment.settings_update`, asked per machine. Any other plan is answered with `needs_human` before a key is reserved and none of its steps run. Where a call came from never lowers a risk, so an unknown origin counts as an agent.
7. The `needs_human` answer carries `controlPlan` with the plan, `planHash`, `highestRisk` and the difference of every step. It opens no approval card and says so. Signed approvals come with PR-5.
8. A person's value stays hidden from agents, in `control.find`, in differences, in receipts and in an undo. The undo of `finalConfirm` on is always off, and it needs a person.
9. `control.undo` builds the reverse plan and changes nothing. It leaves out settings that changed again since the run.
10. Receipts are in `control-runs.json` in the data folder (mode 0600, at most 128 runs), readable through the tools only by the thread that made them. A file that cannot be read stops a run before it changes anything.
11. The paths are found with `goat_describe` and add nothing to the resident prompt. No `ClientFrame` was added. `goat2-host-core/src` has the same number of lines as before.

## Known limits

- A person cannot approve a plan yet. They make R1 to R3 changes in GOAT's Settings until PR-5.
- The plan hash covers the plan and the machine ids, and no value that was read before it.
- Behind the Vault fence `control.run` is refused, as `environment.settings_update` is.
- Outside MCP clients cannot call the `control.*` paths.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/ucp-p1-control-registry-plan` | UCP PR-4 lane | everything above | see the pull request |

## Verification Proofs

PROOFS_HERE
