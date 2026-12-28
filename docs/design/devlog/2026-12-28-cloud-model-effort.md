# Model and effort of all five cloud drivers

## Goal

A person picks the model and the effort of a cloud session from what the chosen account may use, for Claude, Codex, Grok, Devin and Antigravity. Until now Claude and Codex offered no model at all, Codex refused every
effort, and Grok and Devin showed a fixed list without efforts although their starts already took them.

Work class C3. Branch `feat/cloud-agents-claude-and-codex-model-effort-selection`, base `9c315f11d927b223ae4fc35f5f9b5aac4787c683`. Follows
[Cloud-PR-2](./2026-12-24-cloud-pr2-devin-grok.md), [Cloud-PR-3](./2026-12-24-cloud-pr3-codex-claude-antigravity.md) and [the Grok sign-in](./2026-12-24-cloud-grok-oauth-accounts.md).

## Observed behaviour (Linux, 2026-12-28)

Every program ran signed out in an empty home, so no session was started and nothing was billed.

| Provider | What was run or read | Result |
|---|---|---|
| Codex 0.180.0 | `codex exec --cloud -c model_reasoning_effort=high -` | refused: "--cloud cannot enforce the local config override model_reasoning_effort" |
| Codex | `--effort=<level>` with none, minimal, low, medium, high, xhigh, max, ultra, persistent | the arguments are accepted, then it asks for a sign-in. The help says "Cloud saves it on the thread" |
| Codex | `--effort=HIGH` | refused: "Unsupported --effort level for --cloud. Try low, medium, or high." |
| Codex | `codex debug models --bundled` | the program's own catalog, with the levels of each model |
| agy 1.6.4, the version Google's update manifest names | `agy --remote-agent --print <text>`, also with `--output-format stream-json`, `--model`, `--effort`, `--conversation` and `--no-server` | exit code 2: "--remote-agent does not support --print yet" |
| agy | `agy --remote-agent --hub` | exit code 2: "--remote-agent cannot be used with --hub" |
| Gemini docs, page of `antigravity-preview-09-2026` | "Model selection" | six models, among them `gemini-4-neon`, which GOAT did not list |
| the same | "Limitations" | `thinking_level` is not supported and returns a 400 error |
| Interactions API reference, discovery document 20261223, google-genai 3.12.0 | `AntigravityAgentConfig` | `type`, `model` and `max_total_tokens`, nothing about effort |
| google-antigravity 0.1.24 | `models[].gemini_api_endpoint.options.thinking_level` | a message of the SDK's local harness (`antigravity.localharness.HarnessConfig`). It is no part of the Interactions API |
| Cloud Agents API docs of Grok | `GET /v1/models` | `id`, `displayName` and `parameters[]` with `values[].value`, the shape the start already read |

## Decisions

1. **Two sources, and the driver says which one is its cloud's.** `CloudAccounts::models` is the account's list in the model picker of a thread. `DriverCall::learn_models` takes what the provider's cloud named during a call.
   `CloudAgentDriver::models_of` picks. An empty answer leaves the driver's own list in place.

   | Driver | Models and efforts of an account | Before they are known |
   |---|---|---|
   | Claude | the program's list, levels of `--effort` only | the bundled Claude catalog |
   | Codex | the program's list, levels of `--effort` only | the eight current models of Codex 0.180.0 |
   | Grok with a key | `GET /v1/models`, read next to the repositories | Composer 2.5 |
   | Grok with a sign-in | the program's list without efforts, because `grok cloud send` takes none | Composer 2.5 |
   | Devin | `devin_version` of the pending session of a check or a start | the six documented models |
   | Antigravity | the documented models, no efforts | the same |

   The local lists of Devin and Antigravity name models of this machine, so they are never offered for the cloud.
2. **An overview still asks no provider.** The cloud's list is kept in memory with the account's repository answers and goes when the account signs in again. The web panel reads the overview again after a check, so the list shows as soon as the
   provider named it. What a call learned is kept only when no one signed in again since before its credential was read. Grok's list of models gets half a second after the repositories are there, so it cannot hold up or lose their answer.
3. **Codex takes `--effort=<level>`.** The brief named `-c model_reasoning_effort`, which this version turns down for a cloud session. An older Codex without the option refuses the start and is told to update.
4. **An effort is one of a closed list of levels** for Claude and Codex. Anything else is refused before a program runs. Claude's effort goes through the catalog's map for the model, as for a thread, so Opus 4.7 gets `max` for Extra High.
   Ultrathink and Ultracode are no levels of the option and are not offered.
5. **Variants of one Devin group are one model.** Its efforts are the labels `with_effort` reads. Its id is the variant the account uses now, or the first one, which is what a start without an effort gets.
6. **Antigravity stays on the API key and has no effort.** Decided with the requester after the checks above. A Google sign-in stays `credential_missing`: every start would fail, and `agy --remote-agent acp` runs the turn on this
   machine (devlog of the Grok sign-in). When a release of agy supports `--remote-agent --print`, this can be looked at again.
7. **A chosen model or effort that is gone stops the start.** The list can change between the choice and Send now, and a start on the provider's default would cost money on a model nobody chose. The composer says so and names what is left, so sending again is a
   choice. This is asked once more right before the request is made. The handoff dialog names the model it starts with, and another account picked there runs its provider's default. The same holds for a choice that a person changes while the repository is checked.
8. **`goat2-host-core` gets no line**, and the wire contract does not change.

## Clients

- Web read `capabilities.models` and `efforts` of the account already, and another model already dropped an effort it does not have. An effort needs a model there, which stays. The only gap was decision 2.
- `crates/goat2-client-core` reads an account's capabilities for the steps of a session only. iOS and Android have no choice of model or effort for a cloud session. That needs a mobile lane of its own.

## Code review

Round 1 (independent, `gpt-6.1-terra` at xhigh, on `52b5c266f2`): FAIL, no P0, three P1. All three are fixed, each with a test that failed on the reviewed code: a choice that was gone started on the default model (decision 7), a hung list of Grok models lost the repository
answer, and a check or start that ran while the account signed in again kept the earlier account's models (both decision 2).

Round 2 (last, on `30b2cea1e2`): FAIL, no P0, two P1, two P2. All four are fixed, again with tests that failed first: the accounts could be read again between the check of the choice and the start, a list of repositories that came just before the end of the request was
lost to the wait for the models, a slot that was pushed out and made anew could be taken for the earlier one, and the handoff dialog did not say that another account drops the model. No third round was run, because the lane allows two.

## Open Gaps

- NOT RUN: a start with a model or an effort on a real account of any provider, because it costs money.
- NOT RUN: `GET /v1/models` with a real key, and the options of a real Devin account. The shapes come from the documentation, the earlier devlogs and the code of the start.
- NOT RUN: whether `grok cloud send --model` takes every name that `grok models` lists. The program refuses an unknown one before a start.
- The Codex fallback is a copy of a program's catalog and ages. It is shown only until the account's list is known.
- An account that starts without a repository is not checked, so Grok and Devin go on showing the fallback for it until the first check or start.
