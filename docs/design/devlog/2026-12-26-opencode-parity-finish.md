# OpenCode parity: mode switches, extra folders, settings files

## Goal

- An idle OpenCode 1.x session takes another runtime mode without a new turn.
- The extra folders of a thread are open in OpenCode 1.x and 2.x without a question.
- The Vault fence knows which files an OpenCode account reads, and no key from its settings gets into that list.

## Baseline & Audit Evidence

Baseline `2b747c0bf5` (observed). Reported gaps: the "Limits" of #7506.

## Decisions

- **Order.** Every change and every turn start gets a number, and a change that waited for its turn gives way to a newer
  one. The first review found that full access could otherwise come back after the person had taken it away.
- **Mode switch.** `set_config` uses the same path as a turn (`v1/session/policy.rs`, moved out of `turns.rs`). It runs in its own
  task, because the host stops waiting after 10 seconds and a half written policy would look like a whole one. No turn
  starts meanwhile. A running turn of this session gets the new rules, work that GOAT does not own does not.
  `opencode.json` now says `supportsRuntimeModeSwitchInSession: true`, else the host never asks.
- **Folders.** They are part of the recorded permission base. So a mode switch keeps them, a resume replaces them, and
  children get them. Rules after the base would have outlived a folder that the person took away.
- **Settings files.** Something at which nothing is yet can be a script or a key. After the name of a key, or at the end of
  an option, it is listed when its folder exists or it has the ending of a script. With the look of a key it is left out.
  Everything between counts as unknown, and then the account does not start while the fence is on.
- **Subagents.** A mode switch also reaches a subagent that runs. The second review wanted it refused then. It is this
  session's own work, and a person must be able to take access away from it.

## Open

- The host refuses extra folders for every driver but Codex and Claude (`goat2-host-core`). OpenCode is added there in
  another change. Until then no OpenCode thread has any.
- `vault_fence_support` stays `Unsupported` for OpenCode until `ChildProcess::spawn` knows the fence.
- A value of `{file:…}` or `{env:…}` with more than one line counts as a text for the model, also when a shell runs it.
- A key that nothing names, as an argument of its own that starts with `/`, is still taken for a path.

## Proofs

See the pull request for the commands and results on the final commit.
