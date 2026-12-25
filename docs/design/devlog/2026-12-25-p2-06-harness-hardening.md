# Harness hardening: image size recovery, long project rules, sign-in probe, empty replies

## Goal

- A prompt with several large pictures that a provider refuses for size is sent again with smaller pictures, and only as much smaller as needed.
- A long `AGENTS.md` still guides generated commit messages and pull requests. Its opening rules are always kept.
- Checking whether Claude is signed in never signs Claude out.
- A Claude turn that ends with no text and no tool call gets at most two automatic follow-ups instead of a blank answer.
- An ACP agent can tell GOAT's session instructions from the message that follows them.

Class C4 (credentials and turn control). Base: goat2 at abccdd52f9. Roadmap item: P2-06.

## Baseline & Audit Evidence

Read at the base unless marked observed.

| Area | What the base does |
|---|---|
| Size recovery | `crates/goat2-engine-sdk/src/inline_image.rs` serves the Pi and Muse engines. Two fixed passes (1600 px, then 960 px) change the four largest pictures only. A limit named in the refusal is ignored. The second pass encodes the output of the first one again. |
| API engine | `goat2-engine-api` holds the engine traits. It sends no HTTP request, so there is no request path to change there. |
| Project rules | `crates/goat2-host-forge/src/forge/git_actions/text_context.rs` is the one production reader of `AGENTS.md` in the host. A file over 20,000 bytes is dropped without a word. The policy text is then cut at 20,000 units in `text_generation.rs`. The loader in `goat2-host-skills` has no production caller. |
| ACP instructions | An agent without a system prompt slot gets GOAT's instructions as the first text block of the first prompt, with nothing that marks where they end. |
| `embedding_fallback.rs` | An in-memory list of endpoints that refused embeddings. It holds no vectors, nothing calls it, and no crate has an HTTP embedding client. |
| Local vectors | `goat2-memory` keeps `bekko-vectors.{bin,meta.json}` with a format version, chunker version, model hash and checksum, written atomically. Unchanged chunks are copied, not embedded again. |
| Probe timeouts | Already shipped in #6186: status checks of one Claude home run one at a time, and a timeout does not kill a check that may be saving a login. |

Observed on 2026-12-25 with Claude Code 2.1.348 on Linux, in a scratch home with invented credentials:

| `claude auth status` run | Printed | Stored login after it | Time |
|---|---|---|---|
| Access token valid for a day | signed in | unchanged | 28 ms |
| Access token expired, refresh refused | signed in | tokens erased, next run prints signed out | 485 ms |
| Access token expires in 60 s, refresh refused | signed in | tokens erased, next run prints signed out | 425 ms |
| Expired, proxy variables point at a closed loopback port, `NO_PROXY` empty | signed in | unchanged | 36 ms |
| The same with `NO_PROXY=*` in the environment | signed in | tokens erased | 509 ms |
| The same with `NO_PROXY=*` in the `env` block of Claude's `settings.json` | signed in | tokens erased | 464 ms |
| As the row above, with the closed values also passed by `--settings` | signed in | unchanged | 32 ms |

Project settings files (`.claude/settings.json`, `.claude/settings.local.json`) with the same exemption had no effect on this command, in a trusted
folder too, so only the user settings file is looked at.

An API key, a key helper and Bedrock are reported the same with the network closed. The key helper is not run.

## Decisions

1. **Picture budget.** The refusal's stated limit, less 5% and the size of the rest of the request, is the budget. Without a stated limit the pictures
   get a quarter of their size. Every picture under one common level keeps its bytes and the larger ones are lowered to it.
2. **Sent form.** Every resend is a new form (an epoch) made from the original pictures. It has to be at least 5% smaller than the refused one. Two
   resends at most, as before. The second one also lowers every picture over 64 KiB to 960 px, so what the old second pass recovered is still recovered.
3. **Bounds.** One form decodes at most 128 million pixels, and 24 million per picture as before. A picture that cannot be decoded keeps its bytes.
4. **Muse refusals.** The limit in a 413 refusal is kept as a number. The provider's own text is still not passed on.
5. **Project rules.** Up to 24 KiB per file, notice included. A longer file keeps its beginning up to a line end. This differs from GOAT 1 on purpose: it
   dropped a file over 20,000 bytes. The text stands in a tagged section, because it comes from the repository. Prompts for commits and
   pull requests can grow by up to about 48 KiB when both files are long.
6. **Sign-in check.** Only `claude auth status` runs with its network closed. When Claude's `settings.json` names a proxy, the closed values are passed
   with `--settings` too. The lock from #6186 stays, because the usage check may still refresh a login.
7. **Empty replies.** The driver writes a short follow-up into the same turn, at most twice, then ends the turn with a notice. All of these must hold: the CLI
   reports command lifecycle, the model answered GOAT's own prompt, the turn had no text and no tool call, nobody steered it or asked it to
   stop, the prompt is not a slash command or skill call, no request is open, and the session is not a bot's. If Claude drops the follow-up or
   exits before it starts one, the turn ends with the empty result it had. A steer that is still unread runs first. An exit after the follow-up
   started ends the turn as failed.
8. **ACP boundary.** The instructions block stands between `<goat_session_instructions>` tags. The same tag in any other text is made inert. Agents with a
   system prompt slot get the instructions there, without tags.
9. **`embedding_fallback.rs` stays as it is.** Saving a list that nothing fills would be unused code. The lane's coordinator approved this on
   2026-12-25. A test now proves that a restart copies the saved vectors.
10. **One shared helper.** `goat2-engine-api::tagged_section` writes both tagged sections.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| goat2_p2_06_harness | this entry | see the pull request |

## Verification

Each new behavior test failed on the base behavior first, then passed. The restart test covers behavior that already existed. It fails when the saved
vectors are deleted before the restart.

| Check | Result |
|---|---|
| Tests of the six crates on the base | 3,477 passed |
| Tests of the same crates and goat2-engine-api, merged with goat2 at 039284051d | 3,725 passed, 0 failed, 9 ignored |
| `cargo check -p goat2-host --all-targets` | clean |
| Nine pictures, stated limit of 0.8 pictures (Muse over stdio) | base: declined, now: accepted after one resend |
| Empty reply (fake CLI over stdio) | base: blank turn, now: the answer, or a notice after two follow-ups |
| GOAT's probe with the real Claude Code 2.1.348, expired invented login, four runs, two with the `settings.json` bypass | signed in, login unchanged each time |
| clippy with warnings denied, fmt, layers, ratchets, parity, discipline | clean |

`the_watcher_ends_with_the_last_handle` in goat2-host-skills failed 19 of 40 runs on the base. #7339 fixed its cause on `goat2` meanwhile, and that
version is the one kept in the merge.

Reviews by independent Opus 5.6 (high) threads:

| Round | Verdict |
|---|---|
| Plan, round 1 | 0 P0, 2 P1 (a background wake could set off a follow-up, the second picture budget could be larger than today's). Both fixed in the plan. |
| Plan, round 2 | 0 P0, 0 P1 |
| Code, round 1 | 0 P0, 0 P1, 1 P2, 5 P3. The P2 (project settings could reopen the network) did not occur with the real CLI, see above. The P3 findings are fixed. |
| Code, round 2 (the fixes only) | 0 P0, 0 P1, 3 P3 about a steer next to a follow-up that Claude drops. One was reproduced with a test, and all three are fixed. The reviewer did not read this last fix. |

## Open Items

- Settings an administrator manages can still win over `--settings`, so a proxy exemption there reopens the network for the sign-in check.
- The usage check opens a full Claude session and keeps its network. A refresh refused there can still empty a login. That login no longer works, but
  the check is what removes it.
- A login whose refresh token is dead is shown as signed in until a session or the usage check uses it. The CLI printed the same before.
- NOT RUN: macOS and Windows runs of the sign-in check. The observations are from Linux.
- NOT RUN: an empty reply from the real Claude service. The conditions are tested against a fake CLI.
- NOT RUN: a size refusal from a real provider.
