# Agents change every setting and run every control action

2026-12-31, `goat2-contracts` (control registry), `goat2-host-mcp-dispatch` (control plane), `goat2-host-control-runtime`
and `goat2-host-ports` (settings). Base `45c8cd3f6b5b3100994583ee0777d69e8aa8151d`. Decision: [DECISIONS](../../DECISIONS.md), 2026-12-31.

**Before.** A plan carried 72 of 78 settings and 8 of 36 actions. Everything above routine asked in every mode, and a person's
settings showed no value.

**Now.**

| Mode | Routine | Above routine | `vaultFenceEnabled`, `identity_set` |
|---|---|---|---|
| Full access | runs | runs | one click, each time |
| Any other | settings.write card | one click | one click, each time |

- An action decodes as the `ClientFrame` of its name and runs through the handler the app uses. An argument the frame does not
  know is refused.
- `tailscaleProxyRouting`, `cliProxyEnabled` and `cliProxyEndpoint` go through the routing update of the target machine,
  `mcpServers` through the server frames, and `modelFavorites` star by star.
- Secrets in a plan are written as marks in its JSON, debug text, card and receipts. The mark is keyed anew at each start, so the
  plan hash tells two secrets apart and a saved mark cannot be tested against guesses. A plan with marks does not run.
- A plan that does not decode gives a fixed text when it may hold a secret or when the error would quote it.
- `control.run` moved from the router's key store to its own receipts. The key store writes each answer to disk, and an answer can
  hold an invite. The host claims a run id before it sends, and sends in a task of its own.

- MCP server definitions also hide the value after a secret flag, in name=value and header arguments, and in an address. Receipts
  hold the hidden text. The raw values of an undoable text setting stay in memory for the person's Undo.
- A turn that was narrowed below full access asks like any other mode, and the mode is checked again right before the steps go
  out. environment.settings_update refuses what needs a person before any card opens.
- environment.settings_schema and environment.settings_read name control.run as the way to change a setting they called
  person-only.

- The token of a new remote MCP client passes the router's token filter once: in the step that made it, in the direct answer of
  control.run. Every other place hides it.

**Review.** gemini-4-hydrogen, three rounds.

| Commit | P0 | P1 | P2 | P3 |
|---|---|---|---|---|
| ad367f1ed3 | 0 | 2 | 2 | 4 |
| 6dea6cad6b | 0 | 1 | 2 | at least 2 (the report arrived cut off) |
| 29144054e0 (fixes only) | 0 | 1 | 1 | 1 |

Every P1 and P2 is fixed. Round two: a turn narrowed while a plan ran still got its remaining steps, and now each batch checks the
mode first. Round three: secrets deeper inside an argument were shown, and now one scan finds every secret name and address. Its
examples are test cases. That last fix had no further review.

Not taken: hiding values in the plan that control.plan returns, because an agent sends that plan back and would save the hidden text
as the value. Also not taken: keeping a new client token when a call to surface.call goes straight to Service::call, because the MCP
endpoint unwraps goat_call before that.

**Limits.**

- The tool call of an agent is part of its thread log, so a secret typed into a plan is there until W1-E PR 3a scrubs it. This
  change lands after that one.
- `vaultFenceEnabled` and `enforceWorkspaceTransferInFullAccess` take no host. The other machine refuses both from a peer.
- `machine.decommission` is no control action. Its own gate asks.
- A key passed as a bare argument, without a flag or name that says so, is shown as written.
- In a code cell the token of a new remote client stays hidden, because the cell keeps its answers. Make one with a direct call.
- After a restart the marks change, so repeating a run that carried a secret is refused instead of answered from its receipt.
- An account change sent as patch_provider_accounts cannot be taken back with Undo. set_default_account can.

**Verification.** Two tests of the dispatch crate open a real headless browser, which AppArmor blocks on the lane machine. They
fail there with browser_blocked_by_apparmor and are not part of this change.
